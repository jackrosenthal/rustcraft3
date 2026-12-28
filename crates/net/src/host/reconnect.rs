use std::time::{Duration, Instant};

use super::{Conn, Host, Phase, leave, reject};
use crate::Packet;
use crate::rejoin::{Message, Status, Token};

const STALL: Duration = Duration::from_secs(60);
const PACKETS_PER_POLL: usize = 128;

#[derive(Default)]
pub(super) enum Seat {
    #[default]
    Connected,
    Disconnected,
    Ghost,
    CatchingUp {
        since_progress: Instant,
        cursor: Option<usize>,
        played: u32,
        checksum: Option<u32>,
    },
}

#[derive(Default)]
pub(super) struct Reconnect {
    pub enabled: bool,
    pub history: Vec<Packet>,
    published: Status,
    checksum: (u32, u32),
}

impl Host {
    pub fn enable_rejoin(&mut self) {
        self.reconnect.enabled = true;
    }

    pub fn rejoin_status(&self) -> Status {
        if let Some(p) = self.players.iter().find(|p| matches!(p.seat, Seat::CatchingUp { .. }))
            && let Seat::CatchingUp { played, .. } = p.seat
        {
            return Status::CatchingUp {
                pid: p.pid,
                played,
                target: self.turns,
            };
        }
        self.players
            .iter()
            .find(|p| matches!(p.seat, Seat::Disconnected))
            .map_or(Status::Clear, |p| Status::Disconnected(p.pid))
    }

    pub fn ghost_pids(&self) -> impl Iterator<Item = u8> + '_ {
        self.players.iter().filter(|p| matches!(p.seat, Seat::Ghost)).map(|p| p.pid)
    }

    /// Returns a permanent leave, if the host chose to kick this seat.
    pub fn resolve_disconnect(&mut self, pid: u8, ghost: bool) -> Option<u32> {
        if self.rejoin_status() != Status::Disconnected(pid) {
            return None;
        }
        if ghost {
            let p = self.players.iter_mut().find(|p| p.pid == pid).unwrap();
            p.seat = Seat::Ghost;
            p.loaded = true;
            None
        } else {
            self.drop_player(pid, leave::DISCONNECT);
            Some(leave::DISCONNECT)
        }
    }

    pub fn remember_checksum(&mut self, turn: u32, checksum: u32) {
        self.reconnect.checksum = (turn, checksum);
    }

    pub(super) fn issue_tickets(&mut self) {
        if !self.reconnect.enabled {
            return;
        }
        for p in self.players.iter_mut().filter(|p| p.supports_rejoin) {
            p.last_packet = Instant::now();
            let mut token = Token::default();
            match getrandom::fill(&mut token) {
                Ok(()) => {
                    p.token = Some(token);
                    p.conn.send(&Message::Offer(token).packet());
                }
                Err(e) => log::warn!("net: could not create a reconnect ticket: {e}"),
            }
        }
    }

    pub(super) fn accept_rejoin(&mut self, mut conn: Conn, token: Token) {
        if self.phase != Phase::Lobby
            && self.rejoin_status() == Status::Clear
            && let Some(p) = self
                .players
                .iter_mut()
                .find(|p| matches!(p.seat, Seat::Ghost) && p.token == Some(token))
            && conn.set_write_timeout(Duration::from_millis(250)).is_ok()
        {
            conn.send(
                &Message::Begin {
                    pid: p.pid,
                    target: self.turns,
                }
                .packet(),
            );
            p.conn = conn;
            p.seat = Seat::CatchingUp {
                since_progress: Instant::now(),
                cursor: None,
                played: 0,
                checksum: None,
            };
        } else {
            conn.send(&Packet::RejectJoin { reason: reject::STARTED });
        }
    }

    pub(super) fn catchup_packet(&mut self, k: usize, packet: &Packet) {
        let Seat::CatchingUp {
            since_progress,
            cursor,
            played,
            checksum,
        } = &mut self.players[k].seat
        else {
            return;
        };
        match Message::read(packet) {
            Some(Message::Progress { played: n, checksum: sum }) if cursor.is_some() && n >= *played && n <= self.turns => {
                if n > *played || checksum.is_none() {
                    *since_progress = Instant::now();
                    *played = n;
                    *checksum = Some(sum);
                }
            }
            _ if matches!(packet, Packet::GameLoadedSelf) && cursor.is_none() => {
                *cursor = Some(0);
                *since_progress = Instant::now();
            }
            _ => {}
        }
    }

    pub(super) fn stream_rejoin(&mut self, events: &mut Vec<super::Event>) {
        let Some(p) = self.players.iter_mut().find(|p| matches!(p.seat, Seat::CatchingUp { .. })) else {
            return;
        };
        let Seat::CatchingUp {
            since_progress,
            cursor,
            played,
            checksum,
        } = &mut p.seat
        else {
            return;
        };
        if since_progress.elapsed() >= STALL {
            p.conn.close();
            return;
        }
        let Some(cursor) = cursor else { return };
        let end = (*cursor + PACKETS_PER_POLL).min(self.reconnect.history.len());
        for packet in &self.reconnect.history[*cursor..end] {
            p.conn.send(packet);
        }
        *cursor = end;
        if end != self.reconnect.history.len() || *played != self.turns || !p.conn.alive {
            return;
        }
        let Some(sum) = *checksum else { return };
        if self.reconnect.checksum.0 != self.turns {
            return;
        }
        if sum != self.reconnect.checksum.1 {
            log::warn!(
                "net: reconnect for player {} differs at turn {} ({sum:08x}, expected {:08x})",
                p.pid,
                self.turns,
                self.reconnect.checksum.1
            );
            p.conn.send(&Packet::Kick { reason: leave::DISCONNECT });
            p.conn.close();
            return;
        }
        p.conn.send(&Message::Active.packet());
        if p.conn.alive {
            p.seat = Seat::Connected;
            p.played = self.turns;
            p.heard = Instant::now();
            p.last_packet = p.heard;
            events.push(super::Event::Rejoined {
                pid: p.pid,
                turn: self.turns,
            });
        }
    }

    pub(super) fn publish_rejoin_status(&mut self) {
        let status = self.rejoin_status();
        if status == self.reconnect.published {
            return;
        }
        self.reconnect.published = status;
        let packet = Message::Status(status).packet();
        for p in self.players.iter_mut().filter(|p| p.supports_rejoin) {
            p.conn.send(&packet);
        }
    }

    pub(super) fn broadcast_history(&mut self, packet: Packet) {
        self.broadcast(&packet);
        if self.reconnect.enabled && self.players.iter().any(|p| p.token.is_some()) {
            self.reconnect.history.push(packet);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Client, Event as ClientEvent};
    use crate::host::{Event, HOST_PID, HostMap, TFT, VERSION};
    use crate::slot::{Slot, SlotTable, status};
    use crate::{GameInfo, GameStat, SockAddr};

    fn wait(mut condition: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(3);
        while !condition() {
            assert!(Instant::now() < until, "timed out waiting for loopback");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn ghost_replays_turns_and_leaves_before_it_can_play_again() {
        let stat = GameStat {
            settings: 0,
            map_width: 0,
            map_height: 0,
            map_xoro: 0,
            map_path: "Maps\\Test.w3x".into(),
            host: "Host".into(),
            map_sha1: [0; 20],
        };
        let info = GameInfo {
            product: TFT,
            version: VERSION,
            host_counter: 0,
            entry_key: 0,
            name: "Test".into(),
            stat,
            slots_total: 3,
            game_type: 1,
            players: 1,
            player_slots: 3,
            uptime: 0,
            port: 0,
        };
        let open = Slot {
            pid: 0,
            download: 100,
            status: status::OPEN,
            computer: false,
            team: 0,
            color: 0,
            race: 0,
            ai: 1,
            handicap: 100,
        };
        let slots = SlotTable {
            slots: vec![
                Slot {
                    pid: HOST_PID,
                    status: status::OCCUPIED,
                    ..open.clone()
                },
                open.clone(),
                open,
            ],
            seed: 7,
            layout: 0,
            player_slots: 3,
        };
        let map = HostMap {
            path: "Maps\\Test.w3x".into(),
            bytes: Vec::new(),
            checksums: Default::default(),
        };
        let mut host = Host::new(0, info, map, slots, "Host".into()).unwrap();
        let addr = ([127, 0, 0, 1], host.port()).into();
        let mut raw = Conn::connect(addr).unwrap();
        raw.send(&Packet::ReqJoin {
            host_counter: host.info.host_counter,
            entry_key: host.info.entry_key,
            listen_port: 0,
            peer_key: 1,
            name: "Returning".into(),
            internal: SockAddr::default(),
        });
        let mut other = Client::join(addr, &host.info, "Other", 0).unwrap();
        let mut pid = 0;
        wait(|| {
            host.poll();
            for packet in raw.poll() {
                if let Packet::SlotInfoJoin { pid: seated, .. } = packet {
                    pid = seated;
                    raw.send(&Message::Supported.packet());
                }
            }
            if other.poll().iter().any(|e| matches!(e, ClientEvent::Joined { .. })) {
                other.support_rejoin();
            }
            pid != 0 && other.pid != 0 && host.players.iter().all(|p| p.supports_rejoin)
        });
        host.enable_rejoin();
        host.end_countdown();
        let mut token = None;
        wait(|| {
            token = raw.poll().iter().find_map(|p| match Message::read(p) {
                Some(Message::Offer(token)) => Some(token),
                _ => None,
            });
            token.is_some()
        });
        host.send_turn(100, vec![(pid, vec![1, 2, 3])]);
        host.remember_checksum(1, 42);
        raw.close();
        wait(|| host.poll().contains(&Event::Disconnected { pid }));
        assert_eq!(host.rejoin_status(), Status::Disconnected(pid));
        wait(|| other.poll().contains(&ClientEvent::RejoinStatus(Status::Disconnected(pid))));
        assert!(host.resolve_disconnect(pid, true).is_none());
        assert_eq!(host.ghost_pids().collect::<Vec<_>>(), [pid]);

        host.drop_player(other.pid, leave::LOST);
        host.send_turn(100, vec![(HOST_PID, vec![4])]);
        host.remember_checksum(2, 43);
        let token = token.unwrap();
        let mut returned = Client::rejoin(addr, token).unwrap();
        wait(|| {
            host.poll();
            returned.poll().contains(&ClientEvent::RejoinAccepted { target: 2 })
        });
        assert_eq!(returned.pid, pid);
        assert_eq!(host.rejoin_status(), Status::CatchingUp { pid, played: 0, target: 2 });
        returned.loaded();
        let mut history = Vec::new();
        wait(|| {
            host.poll();
            history.extend(
                returned
                    .poll()
                    .into_iter()
                    .filter(|event| matches!(event, ClientEvent::Turn { .. } | ClientEvent::PlayerLeft { .. })),
            );
            history.len() >= 3
        });
        assert_eq!(
            history,
            [
                ClientEvent::Turn {
                    interval: 100,
                    actions: vec![(pid, vec![1, 2, 3])]
                },
                ClientEvent::PlayerLeft {
                    pid: other.pid,
                    reason: leave::LOST
                },
                ClientEvent::Turn {
                    interval: 100,
                    actions: vec![(HOST_PID, vec![4])]
                },
            ]
        );
        returned.rejoin_progress(1, 42);
        wait(|| {
            host.poll();
            host.rejoin_status() == Status::CatchingUp { pid, played: 1, target: 2 }
        });
        returned.rejoin_progress(2, 43);
        wait(|| {
            host.poll();
            returned.poll().contains(&ClientEvent::RejoinActive)
        });
        assert_eq!(host.rejoin_status(), Status::Clear);
        returned.send_actions(vec![5]);
        wait(|| host.poll().contains(&Event::Actions { pid, data: vec![5] }));

        // An open socket that exceeds the lag deadline still gets the host's Kick/Ghost decision.
        host.send_turn(100, Vec::new());
        host.lag = Some(super::super::Lag {
            since: Instant::now() - super::super::LAG_FORCED,
            players: vec![pid],
            votes: Vec::new(),
        });
        assert!(host.poll().contains(&Event::Disconnected { pid }));
        assert_eq!(host.rejoin_status(), Status::Disconnected(pid));
        // Dropping the same seat permanently invalidates its ticket.
        assert_eq!(host.resolve_disconnect(pid, false), Some(leave::DISCONNECT));
        let mut rejected = Client::rejoin(addr, token).unwrap();
        wait(|| {
            host.poll();
            rejected
                .poll()
                .into_iter()
                .any(|event| matches!(event, ClientEvent::Rejected { .. }))
        });
    }
}
