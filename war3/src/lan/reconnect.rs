use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use w3_game::{LobbySlot, persist::Persist, replay::NetRecord};
use w3_net::client::{Client, Event as ClientEvent};
use w3_net::rejoin::Token;

use super::{CONNECT_WAIT, Event, Fingerprint, Lan, net};

/// The exact startup inputs used by this client, including the completed lobby draft.
#[derive(Serialize, Deserialize)]
struct Ticket {
    addr: SocketAddr,
    token: Token,
    pid: u8,
    map: PathBuf,
    map_crc: u32,
    lobby: Vec<LobbySlot>,
    players: Vec<(u8, u8)>,
    seed: u32,
    game: String,
    record: NetRecord,
    speed: u8,
    flags: u32,
    save: Option<(Vec<u8>, u8)>,
    fingerprint: Fingerprint,
    profile: Persist,
}

pub(super) struct Attempt {
    ticket: Ticket,
    client: Box<Client>,
    since: Instant,
}

fn ticket_path() -> Option<PathBuf> {
    Some(crate::data::save_dir()?.join("lan-rejoin-v1"))
}

fn read_ticket(path: &Path) -> anyhow::Result<Ticket> {
    Ok(postcard::from_bytes(&fs::read(path)?)?)
}

fn write_ticket(ticket: &Ticket) -> anyhow::Result<()> {
    let path = ticket_path().context("no profile folder")?;
    fs::create_dir_all(path.parent().unwrap())?;
    let temp = path.with_extension(format!("{:016x}.tmp", rand::random::<u64>()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| {
        file.write_all(&postcard::to_stdvec(ticket)?)?;
        drop(file);
        fs::rename(&temp, &path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

/// An intentional leave invalidates the ticket for this match.
pub(crate) fn forget(client: &Client) {
    if client.alive()
        && client.rejoin_target.is_none()
        && let Some(token) = client.rejoin_token
        && let Some(path) = ticket_path()
        && read_ticket(&path).is_ok_and(|ticket| ticket.token == token)
    {
        let _ = fs::remove_file(path);
    }
}

impl Lan {
    pub(crate) fn remember_game(&self, map: &Path, lobby: &[LobbySlot], role: &net::Role, save: Option<(&[u8], u8)>, profile: &Persist) {
        let net::Link::Client(c) = &role.link else { return };
        if role.rejoining() {
            return;
        }
        let (Some(token), Some(addr)) = (c.rejoin_token, c.host_addr()) else {
            return;
        };
        let result = (|| {
            let ticket = Ticket {
                addr,
                token,
                pid: c.pid,
                map: map.to_owned(),
                map_crc: crc32fast::hash(&fs::read(map)?),
                lobby: lobby.to_vec(),
                players: role.players.clone(),
                seed: role.seed,
                game: role.game.clone(),
                record: role.record.clone(),
                speed: self.setup.speed,
                flags: self.setup.flags,
                save: save.map(|(bytes, me)| (bytes.to_vec(), me)),
                fingerprint: self.fingerprint.clone(),
                profile: profile.clone(),
            };
            write_ticket(&ticket)
        })();
        if let Err(e) = result {
            log::warn!("net: saving the reconnect ticket: {e:#}");
        }
    }

    pub(crate) fn has_rejoin(&self) -> bool {
        ticket_path().is_some_and(|path| path.is_file())
    }

    pub(crate) fn rejoin_pending(&self) -> bool {
        self.attempt.is_some()
    }

    pub(crate) fn rejoin(&mut self) -> anyhow::Result<()> {
        let path = ticket_path().context("No saved match to rejoin.")?;
        let ticket = read_ticket(&path).context("Could not read the last match.")?;
        ensure!(
            self.fingerprint.differences(&ticket.fingerprint).is_empty(),
            "Rejoin with the same game build and data used to start the match."
        );
        let map = fs::read(&ticket.map).context("Could not open the match's map.")?;
        ensure!(crc32fast::hash(&map) == ticket.map_crc, "The match's map has changed on disk.");
        let client = Client::rejoin(ticket.addr, ticket.token).context("The host could not be reached.")?;
        self.attempt = Some(Attempt {
            ticket,
            client: Box::new(client),
            since: Instant::now(),
        });
        Ok(())
    }

    pub(super) fn poll_rejoin(&mut self) -> Option<Event> {
        let attempt = self.attempt.as_mut()?;
        let mut events = attempt.client.poll().into_iter();
        while let Some(event) = events.next() {
            match event {
                ClientEvent::RejoinAccepted { .. } if attempt.ticket.pid == attempt.client.pid => {
                    let Attempt { ticket, mut client, .. } = self.attempt.take().unwrap();
                    client.defer_events(events);
                    let role = net::Role {
                        link: net::Link::Client(client),
                        players: ticket.players,
                        seed: ticket.seed,
                        game: ticket.game,
                        record: ticket.record,
                        rejoin_profile: Some(ticket.profile),
                    };
                    return Some(match ticket.save {
                        Some((save, me)) => Event::StartSaved(ticket.map, save, ticket.lobby, role, ticket.speed, ticket.flags, me),
                        None => Event::Start(ticket.map, ticket.lobby, role, ticket.speed, ticket.flags),
                    });
                }
                ClientEvent::Rejected { .. } | ClientEvent::RejoinAccepted { .. } => {
                    self.attempt = None;
                    return Some(Event::Notice(
                        "This seat is unavailable. Ask the host to choose Ghost, then try again.".into(),
                    ));
                }
                ClientEvent::Closed => break,
                _ => continue,
            }
        }
        if !attempt.client.alive() || attempt.since.elapsed() >= CONNECT_WAIT {
            self.attempt = None;
            return Some(Event::Notice("The host did not answer the reconnect request.".into()));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use w3_game::persist::SavedCache;

    #[test]
    fn the_ticket_keeps_the_profile_inputs_from_the_start_of_the_match() {
        let mut profile = Persist::default();
        profile.caches.insert("map".into(), SavedCache { ints: vec![("round".into(), "score".into(), 13)], ..Default::default() });
        let ticket = Ticket {
            addr: "127.0.0.1:6112".parse().unwrap(),
            token: [7; 16],
            pid: 2,
            map: PathBuf::from("Maps/Example.w3x"),
            map_crc: 42,
            lobby: Vec::new(),
            players: vec![(1, 3), (2, 6)],
            seed: 235,
            game: "Example".into(),
            record: NetRecord::default(),
            speed: 2,
            flags: w3_game::communism::COMMUNISM,
            save: None,
            fingerprint: Fingerprint::default(),
            profile: profile.clone(),
        };
        let bytes = postcard::to_stdvec(&ticket).unwrap();
        profile.caches.get_mut("map").unwrap().ints[0].2 = 27;
        let loaded: Ticket = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(loaded.profile.caches["map"].ints[0].2, 13);
        assert_eq!(loaded.players, [(1, 3), (2, 6)]);
        assert_eq!(loaded.flags, w3_game::communism::COMMUNISM);
    }
}
