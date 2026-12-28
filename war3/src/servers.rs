//! The servers the Multiplayer screen remembers (the port's own): the player's favorites,
//! and those they have joined with when they last did, kept in `servers.json` in the
//! game's data folder; and the rows its table makes of them and of the games found.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// How many joined servers are remembered past the favorites, the latest first to stay.
const HISTORY: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    /// As typed or found: a host's name or address, with its port when that is not the
    /// game port.
    pub address: String,
    #[serde(default)]
    pub favorite: bool,
    /// When it was last joined, in seconds since 1970.
    #[serde(default)]
    pub connected: Option<u64>,
}

#[derive(Debug, Default)]
pub struct Servers {
    pub list: Vec<Server>,
    /// Where they are kept (nowhere, in tests).
    path: Option<PathBuf>,
}

impl Servers {
    pub fn load() -> Servers {
        crate::data::servers_file().map_or_else(Servers::default, |p| Servers::open(&p))
    }

    pub fn open(path: &Path) -> Servers {
        let list = match std::fs::read(path) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                // Set aside rather than written over.
                log::warn!("servers: {}: {e}", path.display());
                let _ = std::fs::rename(path, path.with_extension("json.bad"));
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        Servers { list, path: Some(path.to_path_buf()) }
    }

    fn store(&self) {
        let Some(path) = &self.path else { return };
        let write = || -> std::io::Result<()> {
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d)?;
            }
            // Whole or not at all.
            let new = path.with_extension("json.new");
            std::fs::write(&new, serde_json::to_vec_pretty(&self.list)?)?;
            std::fs::rename(&new, path)
        };
        if let Err(e) = write() {
            log::warn!("servers: {}: {e}", path.display());
        }
    }

    fn entry(&mut self, address: &str) -> &mut Server {
        let k = self.list.iter().position(|s| s.address.eq_ignore_ascii_case(address)).unwrap_or_else(|| {
            self.list.push(Server { address: address.to_string(), favorite: false, connected: None });
            self.list.len() - 1
        });
        &mut self.list[k]
    }

    pub fn add_favorite(&mut self, address: &str) {
        self.entry(address).favorite = true;
        self.store();
    }

    /// A server was joined, now.
    pub fn joined(&mut self, address: &str) {
        self.joined_at(address, now());
    }

    fn joined_at(&mut self, address: &str, at: u64) {
        self.entry(address).connected = Some(at);
        let mut times: Vec<u64> = self.list.iter().filter(|s| !s.favorite).filter_map(|s| s.connected).collect();
        times.sort_unstable_by(|a, b| b.cmp(a));
        if let Some(&last) = times.get(HISTORY - 1) {
            self.list.retain(|s| s.favorite || s.connected.is_some_and(|t| t >= last));
        }
        self.store();
    }

    /// Takes a server out of the favorites, or (on the History tab, or when it is no
    /// favorite) out of the history.
    pub fn remove(&mut self, address: &str, tab: Tab) {
        let s = self.entry(address);
        if s.favorite && tab != Tab::History {
            s.favorite = false;
        } else {
            s.connected = None;
        }
        self.list.retain(|s| s.favorite || s.connected.is_some());
        self.store();
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The table's tabs, each showing the servers it names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    All,
    Lan,
    History,
    Favorites,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Latency {
    /// Asked, and not yet given up on.
    Asking,
    Ping(Duration),
    Offline,
}

/// A row of the table: a server remembered, found, or both.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub address: String,
    /// Its game, by its place in the browser's list, while it offers one.
    pub game: Option<usize>,
    pub latency: Latency,
    pub connected: Option<u64>,
    pub lan: bool,
    pub favorite: bool,
}

impl Row {
    pub fn on(&self, tab: Tab) -> bool {
        match tab {
            Tab::All => true,
            Tab::Lan => self.lan,
            Tab::History => self.connected.is_some(),
            Tab::Favorites => self.favorite,
        }
    }

    /// Where the row comes from.  (That a favorite or a LAN game has also been joined,
    /// its Last Connected says.)
    pub fn source(&self) -> &'static str {
        match (self.lan, self.favorite) {
            (true, true) => "LAN, Favorite",
            (true, false) => "LAN",
            (false, true) => "Favorite",
            _ if self.connected.is_some() => "History",
            // Asked directly: --connect's, or Direct Connect's.
            _ => "Direct",
        }
    }

    pub fn latency_text(&self) -> String {
        match self.latency {
            Latency::Asking => "...".into(),
            Latency::Ping(t) => format!("{} ms", t.as_millis().max(1)),
            Latency::Offline => "Offline".into(),
        }
    }
}

/// The table's order: the network's games, the favorites, then the rest, the last joined
/// first.
pub fn sort(rows: &mut [Row]) {
    rows.sort_by_key(|r| (!r.lan, !r.favorite, std::cmp::Reverse(r.connected)));
}

/// How long ago a server was joined, roughly.
pub fn ago(connected: Option<u64>, now: u64) -> String {
    let Some(at) = connected else { return "Never".into() };
    let count = |n: u64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match now.saturating_sub(at) {
        s if s < 60 => "Just now".into(),
        s if s < 3600 => format!("{} min ago", s / 60),
        s if s < 86400 => count(s / 3600, "hour"),
        s if s < 365 * 86400 => count(s / 86400, "day"),
        s => count(s / (365 * 86400), "year"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(address: &str, lan: bool, favorite: bool, connected: Option<u64>) -> Row {
        Row { address: address.into(), game: None, latency: Latency::Offline, connected, lan, favorite }
    }

    #[test]
    fn favorites_and_history_are_kept_between_sessions() {
        let dir = std::env::temp_dir().join(format!("rustcraft3-servers-{}", std::process::id()));
        let file = dir.join("servers.json");
        let mut s = Servers::open(&file);
        s.add_favorite("example.org:6113");
        s.joined_at("10.0.0.2", 5);
        // One server however its name is typed.
        s.joined_at("EXAMPLE.org:6113", 9);
        let again = Servers::open(&file);
        assert_eq!(again.list, s.list);
        assert_eq!(again.list, [
            Server { address: "example.org:6113".into(), favorite: true, connected: Some(9) },
            Server { address: "10.0.0.2".into(), favorite: false, connected: Some(5) },
        ]);
        // A file that cannot be read is set aside.
        std::fs::write(&file, "{").unwrap();
        assert!(Servers::open(&file).list.is_empty());
        assert!(dir.join("servers.json.bad").is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn removing_takes_a_server_off_the_tab_it_is_removed_on() {
        let mut s = Servers::default();
        s.add_favorite("a");
        s.joined_at("a", 1);
        s.remove("a", Tab::Favorites);
        assert_eq!(s.list, [Server { address: "a".into(), favorite: false, connected: Some(1) }]);
        s.add_favorite("a");
        s.remove("a", Tab::History);
        assert_eq!(s.list, [Server { address: "a".into(), favorite: true, connected: None }]);
        s.remove("a", Tab::All);
        assert!(s.list.is_empty());
    }

    #[test]
    fn the_history_forgets_its_oldest_but_never_a_favorite() {
        let mut s = Servers::default();
        s.add_favorite("kept");
        for k in 0..HISTORY as u64 + 3 {
            s.joined_at(&format!("h{k}"), k + 1);
        }
        assert_eq!(s.list.len(), HISTORY + 1);
        assert!(s.list.iter().any(|s| s.address == "kept"));
        assert!(!s.list.iter().any(|s| s.address == "h2") && s.list.iter().any(|s| s.address == "h3"));
    }

    #[test]
    fn each_tab_shows_its_own_servers() {
        let mut rows = vec![row("old", false, false, Some(1)), row("new", false, false, Some(2)), row("fav", false, true, None), row("lan", true, false, None), row("both", true, true, Some(3))];
        sort(&mut rows);
        let on = |tab| rows.iter().filter(|r| r.on(tab)).map(|r| r.address.as_str()).collect::<Vec<_>>();
        assert_eq!(on(Tab::All), ["both", "lan", "fav", "new", "old"]);
        assert_eq!(on(Tab::Lan), ["both", "lan"]);
        assert_eq!(on(Tab::History), ["both", "new", "old"]);
        assert_eq!(on(Tab::Favorites), ["both", "fav"]);
        assert_eq!(rows.iter().map(Row::source).collect::<Vec<_>>(), ["LAN, Favorite", "LAN", "Favorite", "History", "History"]);
    }

    #[test]
    fn the_last_connection_reads_as_how_long_ago() {
        let t = 1_000_000_000;
        assert_eq!(ago(None, t), "Never");
        for (s, text) in [(0, "Just now"), (61, "1 min ago"), (3600, "1 hour ago"), (7300, "2 hours ago"), (86400 * 3, "3 days ago"), (86400 * 800, "2 years ago")] {
            assert_eq!(ago(Some(t - s), t), text);
        }
        // A clock set back.
        assert_eq!(ago(Some(t + 100), t), "Just now");
    }
}
