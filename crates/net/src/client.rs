//! A player joined to a host, as 1.27b's `Net::NetClient` behaves on the wire: it asks
//! to join, answers pings, reports and downloads the map, sends chat and setup choices,
//! says when it has loaded, and once the game is under way plays the host's turns,
//! sending its actions and a checksum after each turn.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::time::Instant;

use crate::conn::{Conn, Discovery};
use crate::packet::{Chat, GameInfo, Packet, SockAddr, leave};
use crate::rejoin::{Message, Status, Token};
use crate::slot::SlotTable;

/// What the player heard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Seated, as player `pid`.
    Joined { pid: u8 },
    Rejected { reason: u32 },
    /// The slots changed (`Client::slots`).
    Slots,
    PlayerJoined { pid: u8, name: String },
    PlayerLeft { pid: u8, reason: u32 },
    Chat { from: u8, chat: Chat },
    /// The host's map: the program says whether it has it (`Client::map_status`).
    MapCheck { path: String, size: u32, crc32: u32, xoro: u32, sha1: [u8; 20] },
    /// The map came from the host, whole and checked.
    MapDownloaded(Vec<u8>),
    CountdownStart,
    /// The game loads.
    CountdownEnd,
    Loaded { pid: u8 },
    /// A turn: its length in milliseconds and each player's actions.
    Turn { interval: u16, actions: Vec<(u8, Vec<u8>)> },
    /// The game waits on players (each with the time it has waited on them before, in
    /// ms), or stops waiting on one.
    StartLag(Vec<(u8, u32)>),
    StopLag { pid: u8 },
    /// The host found the games out of step at keepalive `turn`: the players whose
    /// games agree with this one's (DESYNC, 0x0E).
    Desync { turn: u32, players: Vec<u8> },
    /// The host turned this player out (0x13, or 0x1C with its reason).
    Kicked { reason: u32 },
    RejoinAccepted { target: u32 },
    RejoinActive,
    RejoinStatus(Status),
    /// The connection to the host is gone.
    Closed,
}

/// The net client's id, as REQJOIN carries it (its +0xc, which `FUN_6f98a740` copies to
/// the request's +0x1a) and a leave record its last word: it counts the program's games,
/// 1 in a fresh process (measured: the original's REQJOIN from a fresh process, and 2
/// from one that had played; the port does not count them here yet).
pub const SESSION: u32 = 1;

/// How long a player leaving waits for the host's answer (`Net::NetClient::vf7_6f986990`
/// waits 5000 ms for it).
const LEAVE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

pub struct Client {
    conn: Conn,
    /// This player's id, once seated.
    pub pid: u8,
    pub slots: SlotTable,
    /// The other players' ids and names.
    pub players: Vec<(u8, String)>,
    map_size: u32,
    map_crc32: u32,
    download: Option<Vec<u8>>,
    received: u32,
    /// A turn's actions so far, while its parts come (0x48).
    partial: Vec<(u8, Vec<u8>)>,
    closed: bool,
    /// Keepalives sent.
    keepalives: u32,
    pub rejoin_token: Option<Token>,
    pub rejoin_target: Option<u32>,
    pub rejoin_status: Status,
    returning: bool,
    deferred: Vec<Event>,
    last_packet: Instant,
}

impl Client {
    /// Asks to join the game a GAMEINFO described, from `from` (the host's address).
    pub fn join(from: SocketAddr, game: &GameInfo, name: &str, listen_port: u16) -> std::io::Result<Client> {
        let mut conn = Conn::connect(SocketAddr::new(from.ip(), game.port))?;
        let internal = match conn.local_addr() {
            Some(SocketAddr::V4(a)) => SockAddr::new(a),
            _ => SockAddr::default(),
        };
        conn.send(&Packet::ReqJoin { host_counter: game.host_counter, entry_key: game.entry_key, listen_port, peer_key: SESSION, name: name.to_string(), internal });
        Ok(Self::new(conn))
    }

    fn new(conn: Conn) -> Self {
        Self { conn, pid: 0, slots: SlotTable { slots: Vec::new(), seed: 0, layout: 0, player_slots: 0 }, players: Vec::new(), map_size: 0, map_crc32: 0, download: None, received: 0, partial: Vec::new(), closed: false, keepalives: 0, rejoin_token: None, rejoin_target: None, rejoin_status: Status::Clear, returning: false, deferred: Vec::new(), last_packet: Instant::now() }
    }

    /// Advertises the extension to a host known to be running rustcraft3.
    pub fn support_rejoin(&mut self) {
        self.conn.send(&Message::Supported.packet());
    }

    pub fn rejoin(addr: SocketAddr, token: Token) -> std::io::Result<Self> {
        let mut client = Self::new(Conn::connect(addr)?);
        client.returning = true;
        client.rejoin_token = Some(token);
        client.conn.send(&Message::Request(token).packet());
        Ok(client)
    }

    pub fn host_addr(&self) -> Option<SocketAddr> {
        self.conn.peer
    }

    pub fn rejoin_progress(&mut self, played: u32, checksum: u32) {
        self.conn.send(&Message::Progress { played, checksum }.packet());
    }

    fn rejoin_message(&mut self, msg: Message, events: &mut Vec<Event>) {
        match msg {
            Message::Offer(token) if !self.returning => self.rejoin_token = Some(token),
            Message::Begin { pid, target } if self.returning && self.rejoin_target.is_none() => {
                self.pid = pid;
                self.rejoin_target = Some(target);
                self.rejoin_status = Status::CatchingUp { pid, played: 0, target };
                self.keepalives = target;
                events.push(Event::RejoinAccepted { target });
            }
            Message::Active if self.rejoin_target.take().is_some() => events.push(Event::RejoinActive),
            Message::Status(status) => {
                self.rejoin_status = status;
                events.push(Event::RejoinStatus(status));
            }
            _ => {}
        }
    }

    /// Hands the rest of a lobby's last packet batch to its new game session.
    pub fn defer_events(&mut self, events: impl Iterator<Item = Event>) {
        self.deferred.extend(events);
    }

    /// In a game, including during a pause, a silent host eventually ends the session.
    pub fn expire_silent_host(&mut self) {
        if self.alive() && self.last_packet.elapsed() >= crate::PEER_SILENCE {
            self.conn.close();
            self.closed = true;
        }
    }

    pub fn poll(&mut self) -> Vec<Event> {
        let mut events = std::mem::take(&mut self.deferred);
        for p in self.conn.poll() {
            self.last_packet = Instant::now();
            if let Some(msg) = Message::read(&p) {
                self.rejoin_message(msg, &mut events);
                continue;
            }
            match p {
                Packet::PingFromHost(t) => self.conn.send(&Packet::PongToHost(t)),
                Packet::SlotInfoJoin { slots, pid, .. } => {
                    self.slots = slots;
                    self.pid = pid;
                    events.push(Event::Joined { pid });
                    events.push(Event::Slots);
                }
                Packet::RejectJoin { reason } => {
                    self.closed = true;
                    events.push(Event::Rejected { reason });
                }
                Packet::PlayerInfo { pid, name, .. } => {
                    self.players.retain(|p| p.0 != pid);
                    self.players.push((pid, name.clone()));
                    events.push(Event::PlayerJoined { pid, name });
                }
                Packet::PlayerLeft { pid, reason } => {
                    self.players.retain(|p| p.0 != pid);
                    events.push(Event::PlayerLeft { pid, reason });
                }
                Packet::PlayerLoaded { pid } => events.push(Event::Loaded { pid }),
                Packet::SlotInfo(slots) => {
                    self.slots = slots;
                    events.push(Event::Slots);
                }
                Packet::CountdownStart => events.push(Event::CountdownStart),
                Packet::CountdownEnd => events.push(Event::CountdownEnd),
                Packet::IncomingAction { interval, actions, more } => {
                    self.partial.extend(actions);
                    if !more {
                        events.push(Event::Turn { interval, actions: std::mem::take(&mut self.partial) });
                    }
                }
                Packet::Desync { turn, players, .. } => events.push(Event::Desync { turn, players }),
                // Turned out: the connection closes (`FUN_6f989820` with reason 0x0E,
                // `FUN_6f9897b0` with the packet's).
                Packet::Disconnect(_) | Packet::Kick { .. } => {
                    let reason = match p {
                        Packet::Kick { reason } => reason,
                        _ => 0x0E,
                    };
                    events.push(Event::Kicked { reason });
                    self.conn.close();
                }
                // The host's answer to this player's LEAVEGAME (`leave` waits for it).
                Packet::LeftGame => self.conn.close(),
                Packet::ChatFromHost { from, chat, .. } => events.push(Event::Chat { from, chat }),
                Packet::StartLag(l) => events.push(Event::StartLag(l)),
                Packet::StopLag { pid, .. } => events.push(Event::StopLag { pid }),
                Packet::MapCheck { path, size, crc32, xoro, sha1 } => {
                    self.map_size = size;
                    self.map_crc32 = crc32;
                    events.push(Event::MapCheck { path, size, crc32, xoro, sha1 });
                }
                Packet::StartDownload { .. } => {
                    self.download = Some(vec![0; self.map_size as usize]);
                    self.received = 0;
                }
                Packet::MapPart { from, offset, data, .. } => self.map_part(from, offset, &data, &mut events),
                // Not taken (as read: provisional): 0x14 and 0x16 to 0x1A (the net
                // client's states 9 and 10, its host's handoff, as its strings name it),
                // 0x3E, 0x40, 0x44, and 0x45 (a map from another player), and 0x47, 0x50,
                // and 0x51 (only under the client's flag 0x100000, Battle.net's).
                other => log::debug!("w3gs: client: unexpected {other:?}"),
            }
        }
        if !self.conn.alive && !self.closed {
            self.closed = true;
            events.push(Event::Closed);
        }
        events
    }

    fn map_part(&mut self, from: u8, offset: u32, data: &[u8], events: &mut Vec<Event>) {
        let Some(buf) = self.download.as_mut() else { return };
        let (start, end) = (offset as usize, offset as usize + data.len());
        if offset != self.received || end > buf.len() {
            return;
        }
        buf[start..end].copy_from_slice(data);
        self.received = end as u32;
        self.conn.send(&Packet::MapPartOk { from, to: self.pid, received: self.received });
        if self.received == self.map_size {
            let map = self.download.take().unwrap_or_default();
            if crc32fast::hash(&map) == self.map_crc32 {
                self.conn.send(&Packet::MapSize { flag: 1, size: self.map_size });
                events.push(Event::MapDownloaded(map));
            } else {
                log::warn!("w3gs: the downloaded map's checksum differs");
            }
        }
    }

    /// Whether this computer has the host's map (as MAPCHECK described it); without it,
    /// the host sends it.
    pub fn map_status(&mut self, have: bool) {
        self.conn.send(&Packet::MapSize { flag: 1, size: if have { self.map_size } else { 0 } });
    }

    /// A line in the setup's chat to everyone else, or a setup choice to the host, which
    /// the original addresses to 0xFF (measured: its team choice in the port's lobby).
    pub fn chat(&mut self, chat: Chat) {
        let to: Vec<u8> = match chat {
            Chat::Lobby(_) | Chat::Game { .. } => self.players.iter().map(|p| p.0).collect(),
            _ => vec![0xFF],
        };
        self.conn.send(&Packet::ChatToHost { to, from: self.pid, chat });
    }

    /// A chat line to the players `to` only (the host passes it on to each of them).
    pub fn chat_to(&mut self, to: Vec<u8>, chat: Chat) {
        self.conn.send(&Packet::ChatToHost { to, from: self.pid, chat });
    }

    /// The lag screen's vote to drop the players waited on.
    pub fn drop_vote(&mut self) {
        self.conn.send(&Packet::DropReq);
    }

    pub fn loaded(&mut self) {
        self.conn.send(&Packet::GameLoadedSelf);
    }

    pub fn send_actions(&mut self, data: Vec<u8>) {
        self.conn.send(&Packet::OutgoingAction(data));
    }

    /// A turn played, and the game's checksum after it (its byte before as the
    /// original's stack leaves it: 0 in the first, 4 after).
    pub fn keepalive(&mut self, checksum: u32) {
        let leftover = if self.keepalives == 0 { 0 } else { 4 };
        self.keepalives += 1;
        self.conn.send(&Packet::OutgoingKeepalive { leftover, checksum });
    }

    /// Leaves the game with `reason`: LEAVEGAME, then (as `Net::NetClient::vf7_6f986990`)
    /// up to 5 s for the host's answer (LEFTGAME) before the connection closes.
    pub fn leave(&mut self, reason: u32) {
        if self.returning && (self.pid == 0 || self.rejoin_target.is_some()) {
            self.conn.close();
            self.closed = true;
            return;
        }
        self.conn.send(&Packet::LeaveGame { reason });
        let since = std::time::Instant::now();
        while self.conn.alive && since.elapsed() < LEAVE_WAIT {
            if self.conn.poll_wait(LEAVE_WAIT - since.elapsed()).iter().any(|p| matches!(p, Packet::LeftGame)) {
                break;
            }
        }
        self.conn.close();
        self.closed = true;
    }

    pub fn alive(&self) -> bool {
        !self.closed && self.conn.alive
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if !self.closed {
            self.leave(leave::DISCONNECT);
        }
    }
}

/// How often the network, and each host asked directly, is searched.
const SEARCH_EVERY: std::time::Duration = std::time::Duration::from_secs(3);

/// Games found on the network: SEARCHGAME every few seconds, the GAMEINFOs that come
/// back, and those heard offered.  A game no longer heard of for ten seconds is gone.
pub struct Browser {
    discovery: Discovery,
    product: [u8; 4],
    version: u32,
    last_search: Option<std::time::Instant>,
    pub games: Vec<(SocketAddr, GameInfo, std::time::Instant)>,
    /// Hosts asked directly as well, past the network's broadcast (the port's own: a
    /// host on another network, which answers a search from anywhere).
    pub direct: Vec<SocketAddr>,
    /// When each host was last asked alone, past the searches everyone is asked in.
    asked: HashMap<SocketAddr, std::time::Instant>,
    /// How long each host last took to answer a search, and when that search went out:
    /// its first answer to one is the one timed.
    answers: HashMap<SocketAddr, (std::time::Duration, std::time::Instant)>,
    /// Hosts heard on this network: found without being asked directly, or heard telling
    /// everyone on it of their game.
    local: HashSet<SocketAddr>,
}

impl Browser {
    pub fn new(port: u16, product: [u8; 4], version: u32) -> std::io::Result<Browser> {
        // On the game port when it is free, as the original browses (measured: its UDP
        // socket bound to 0.0.0.0:6112), hearing games created, refreshed, and gone.
        Ok(Browser { discovery: Discovery::new(port)?, product, version, last_search: None, games: Vec::new(), direct: Vec::new(), asked: HashMap::new(), answers: HashMap::new(), local: HashSet::new() })
    }

    /// Asks a host directly from now on, the first time at once.
    pub fn add_direct(&mut self, to: SocketAddr) {
        if !self.direct.contains(&to) {
            self.direct.push(to);
        }
        self.ask(to, 0);
    }

    /// Asks one host for its game (`game` its host counter, or 0 for any).
    fn ask(&mut self, to: SocketAddr, game: u32) {
        self.asked.insert(to, std::time::Instant::now());
        self.discovery.send_to(&Packet::SearchGame { product: self.product, version: self.version, game }, to);
    }

    /// How long the host at `at` took to answer the last search it answered (with the
    /// time each side takes to look at its socket, a frame or so), while its game is
    /// listed.
    pub fn latency(&self, at: SocketAddr) -> Option<std::time::Duration> {
        self.answers.get(&at).map(|a| a.0)
    }

    /// Whether the host at `at` is on this computer's own network.
    pub fn is_local(&self, at: SocketAddr) -> bool {
        self.local.contains(&at)
    }

    /// A GAMEINFO came from `from`: it answers the search last sent there.
    fn answered(&mut self, from: SocketAddr, now: std::time::Instant) {
        let Some(sent) = self.asked.get(&from).copied().max(self.last_search) else { return };
        if self.answers.get(&from).is_none_or(|a| a.1 != sent) {
            self.answers.insert(from, (now - sent, sent));
        }
        if !self.direct.contains(&from) {
            self.local.insert(from);
        }
    }

    /// Returns whether the list changed.
    pub fn poll(&mut self) -> bool {
        let before = self.games.len();
        let mut changed = false;
        // What has come is heard before the next search goes out, which it does not answer.
        for (from, p) in self.discovery.poll() {
            let now = std::time::Instant::now();
            // (A host with its port named may share its address with another's.)
            let known = |e: &&mut (SocketAddr, GameInfo, std::time::Instant), counter: u32| e.0 == from && e.1.host_counter == counter;
            match p {
                Packet::GameInfo(g) if g.product == self.product && g.version == self.version => {
                    self.answered(from, now);
                    match self.games.iter_mut().find(|e| known(e, g.host_counter)) {
                        Some(e) => {
                            changed |= e.1 != g;
                            *e = (from, g, now);
                        }
                        None => {
                            self.games.push((from, g, now));
                            changed = true;
                        }
                    }
                }
                // A game created, or one unknown refreshed, is asked after by its host
                // counter (`FUN_6f974e40`, `FUN_6f975020`); a known one's refresh gives
                // its count of players (`FUN_6f97b170`).
                Packet::CreateGame { product, version, host_counter } if product == self.product && version == self.version => {
                    self.local.insert(from);
                    self.ask(from, host_counter);
                }
                Packet::RefreshGame { host_counter, players, player_slots } => {
                    self.local.insert(from);
                    match self.games.iter_mut().find(|e| known(e, host_counter)) {
                        Some(e) => {
                            changed |= (e.1.players, e.1.player_slots) != (players, player_slots);
                            (e.1.players, e.1.player_slots, e.2) = (players, player_slots, now);
                        }
                        None => self.ask(from, host_counter),
                    }
                }
                Packet::DecreateGame { host_counter } => self.games.retain(|e| !(e.0 == from && e.1.host_counter == host_counter)),
                _ => {}
            }
        }
        let now = std::time::Instant::now();
        if self.last_search.is_none_or(|t| now - t >= SEARCH_EVERY) {
            self.last_search = Some(now);
            let search = Packet::SearchGame { product: self.product, version: self.version, game: 0 };
            self.discovery.broadcast(&search);
            for &to in &self.direct {
                self.discovery.send_to(&search, to);
            }
        }
        self.games.retain(|e| now - e.2 < std::time::Duration::from_secs(10));
        // A host gone starts anew: another may take its address, or it may come back by
        // another way.
        self.answers.retain(|at, _| self.games.iter().any(|e| e.0 == *at));
        self.local.retain(|at| self.games.iter().any(|e| e.0 == *at) || self.asked.get(at).is_some_and(|t| now - *t < SEARCH_EVERY));
        changed || self.games.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{Host, HostMap};
    use crate::slot::{DOWNLOAD_UNKNOWN, Slot, layout, race, status};
    use crate::{GameStat, packet};
    use std::time::{Duration, Instant};

    /// A free port, UDP and TCP alike (as far as can be told).
    fn free_port() -> u16 {
        let u = std::net::UdpSocket::bind(("0.0.0.0", 0)).unwrap();
        let port = u.local_addr().unwrap().port();
        std::net::TcpListener::bind(("0.0.0.0", port)).map(|_| port).unwrap_or_else(|_| free_port())
    }

    fn host(port: u16) -> Host {
        let stat = GameStat { settings: 0x0006_4802, map_width: 64, map_height: 64, map_xoro: 0, map_path: "Maps\\Test.w3m".into(), host: "Host".into(), map_sha1: [0; 20] };
        let info = GameInfo { product: packet::TFT, version: packet::VERSION, host_counter: 1, entry_key: 0, name: "direct".into(), stat, slots_total: 2, game_type: 1, players: 1, player_slots: 2, uptime: 0, port: 0 };
        let slot = |pid, st| Slot { pid, download: if pid == 1 { 100 } else { DOWNLOAD_UNKNOWN }, status: st, computer: false, team: pid, color: pid, race: race::RANDOM | race::SELECTABLE, ai: 1, handicap: 100 };
        let slots = SlotTable { slots: vec![slot(1, status::OCCUPIED), slot(0, status::OPEN)], seed: 0, layout: layout::MELEE, player_slots: 2 };
        let map = HostMap { path: "Maps\\Test.w3m".into(), bytes: Vec::new(), checksums: crate::map::Checksums::compute(&[], &[], &[], |_| None) };
        Host::new(port, info, map, slots, "Host".into()).unwrap()
    }

    #[test]
    fn a_host_named_directly_is_found_and_joined_without_broadcast() {
        // The browser searches on another port than the host's, so its broadcasts do not
        // reach the host: only the direct search does.
        let port = free_port();
        let mut h = host(port);
        let mut b = Browser::new(free_port(), packet::TFT, packet::VERSION).unwrap();
        b.direct = vec![SocketAddr::from(([127, 0, 0, 1], port))];
        let since = Instant::now();
        while b.games.is_empty() && since.elapsed() < Duration::from_secs(5) {
            h.poll();
            b.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        let (from, game, _) = b.games.first().cloned().expect("the host's game is listed");
        assert_eq!((game.name.as_str(), game.port), ("direct", h.port()));
        // Its answer was timed, and it is not one the network's broadcasts found.
        assert!(b.latency(from).is_some_and(|t| t < Duration::from_secs(3)));
        assert!(!b.is_local(from));

        let mut c = Client::join(from, &game, "Joiner", 0).unwrap();
        let mut joined = None;
        while joined.is_none() && since.elapsed() < Duration::from_secs(10) {
            h.poll();
            joined = c.poll().into_iter().find_map(|e| match e {
                Event::Joined { pid } => Some(pid),
                _ => None,
            });
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(joined, Some(2));
        assert!(h.has_player(2));
        // The host goes first, so the player's leaving does not wait on its answer.
        drop(h);
    }

    #[test]
    fn silent_host_expires_without_tcp_eof() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = Client::new(Conn::connect(listener.local_addr().unwrap()).unwrap());
        let (socket, _) = listener.accept().unwrap();
        let _host = Conn::new(socket).unwrap();
        client.rejoin_status = Status::Disconnected(2);
        client.last_packet -= crate::PEER_SILENCE;
        assert!(client.alive());
        client.expire_silent_host();
        assert!(!client.alive());
    }

    #[test]
    fn a_host_heard_on_the_network_is_local_until_it_goes() {
        let port = free_port();
        let mut b = Browser::new(port, packet::TFT, packet::VERSION).unwrap();
        let stranger = std::net::UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let at = stranger.local_addr().unwrap();
        let g = GameInfo { product: packet::TFT, version: packet::VERSION, host_counter: 7, entry_key: 0, name: "lan".into(), stat: GameStat { settings: 0, map_width: 64, map_height: 64, map_xoro: 0, map_path: "Maps\\Test.w3m".into(), host: "Host".into(), map_sha1: [0; 20] }, slots_total: 2, game_type: 1, players: 1, player_slots: 2, uptime: 0, port };
        let hear = |b: &mut Browser, p: Packet, done: &dyn Fn(&Browser) -> bool| {
            let since = Instant::now();
            stranger.send_to(&p.to_bytes(), ("127.0.0.1", port)).unwrap();
            while !done(b) && since.elapsed() < Duration::from_secs(5) {
                b.poll();
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        b.poll();
        hear(&mut b, Packet::GameInfo(g), &|b| !b.games.is_empty());
        assert!(b.is_local(at) && b.latency(at).is_some());
        hear(&mut b, Packet::DecreateGame { host_counter: 7 }, &|b| b.games.is_empty());
        assert!(b.games.is_empty() && !b.is_local(at) && b.latency(at).is_none());
    }
}
