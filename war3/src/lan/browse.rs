//! The Multiplayer screen's servers: CLocalMultiplayerJoin's game list made one table (the
//! port's own, `multiplayer.fdf`) of the games on this network, the favorites, and the
//! servers joined before (`crate::servers`), each asked for its game and timed as it
//! answers, with tabs that show some of them.

use std::sync::mpsc::{Receiver, Sender, channel};

use super::*;
use crate::servers::{self, Latency, Row, Tab};

/// The table's margins at its ends and right side, as the profile list's.
const END: f32 = 0.008;
const SIDE: f32 = 0.0125;
const TEXT: f32 = 0.011;

/// Where the columns start, from the table's left: IP, Latency, Last Connected, Source.
const COLUMNS: [f32; 4] = [0.012, 0.124, 0.171, 0.262];

const TABS: [(&str, Tab); 4] = [("ServerTabAll", Tab::All), ("ServerTabLan", Tab::Lan), ("ServerTabHistory", Tab::History), ("ServerTabFavorites", Tab::Favorites)];

/// How long a server may take to answer before it reads Offline: past one search.
const ANSWER_WAIT: Duration = Duration::from_millis(3500);

/// The name typed is kept once the typing has stopped this long.
const NAME_WAIT: Duration = Duration::from_secs(1);

/// A server's address looked up: None until it is found (or not: Some(None)), and since
/// when it has been so.
struct Lookup {
    at: Option<Option<(SocketAddr, bool)>>,
    since: Instant,
}

/// The table and what it is made of.
pub struct Browse {
    pub servers: servers::Servers,
    tab: Tab,
    /// The chosen server, by its address.
    selected: Option<String>,
    /// The servers' addresses looked up (names on threads of their own, so a slow name
    /// server does not hold the screen), by address in lower case.
    looked: HashMap<String, Lookup>,
    found: (Sender<(String, Option<(SocketAddr, bool)>)>, Receiver<(String, Option<(SocketAddr, bool)>)>),
    rows: Vec<Row>,
    /// The rows' rectangle, the first shown, and wheel movement short of a notch.
    list: Option<Rect>,
    scroll: usize,
    wheel: f32,
    /// The row last clicked and when, for double clicks.
    last_click: Option<(String, Instant)>,
    /// The map the screen's pane shows.
    map: Option<PathBuf>,
    /// The chosen server's game, as last shown.
    shown: Option<GameInfo>,
    /// The name's box has the keyboard; and since when its text is yet to be kept.
    pub(super) name_focus: bool,
    pub(super) name_typed: Option<Instant>,
}

impl Default for Browse {
    fn default() -> Browse {
        Browse { servers: Default::default(), tab: Tab::All, selected: None, looked: HashMap::new(), found: channel(), rows: Vec::new(), list: None, scroll: 0, wheel: 0.0, last_click: None, map: None, shown: None, name_focus: true, name_typed: None }
    }
}

impl Browse {
    /// The name typed is due to be kept.
    pub fn name_due(&self) -> bool {
        self.name_typed.is_some_and(|t| t.elapsed() >= NAME_WAIT)
    }

    pub fn name_kept(&mut self) {
        self.name_typed = None;
    }
}

/// A server's address as the table and its file have it.
pub fn address(host: &str, port: Option<u16>) -> String {
    match port {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    }
}

impl Lan {
    /// The Multiplayer screen: searching starts.
    pub fn attach_join(&mut self, tree: &mut FrameTree, db: &FrameDb, port: u16) {
        let panel = tree.get("LocalMultiplayerJoin").and_then(|i| tree.create(db, "MultiplayerPanel", i));
        // Its panel goes in place of the original's.
        tree.set_visible("GameListPanel", panel.is_none());
        if let Some(i) = tree.get("ServerListContainer").and_then(|c| tree.create(db, "ListBoxWar3", c)) {
            tree.frames[i].all_points = true;
        }
        tree.bind_points();
        tree.set_point("ListScrollBar", P::TopRight, "ListBoxWar3", P::TopRight, -SIDE, -END);
        tree.set_point("ListScrollBar", P::BottomRight, "ListBoxWar3", P::BottomRight, -SIDE, END);
        for (k, x) in COLUMNS.iter().enumerate() {
            tree.set_point(&format!("ServerHeading{k}"), P::BottomLeft, "ServerListContainer", P::TopLeft, x + 0.004, 0.002);
        }
        // The chosen game's name goes over its creator, which goes down a line.
        for (like, name) in [("GameCreatorLabel", "GameNameLabel"), ("GameCreatorValue", "GameNameValue")] {
            if let Some(parent) = tree.get(like).and_then(|i| tree.frames[i].parent) {
                tree.create_like(db, like, parent, name, &["SetPoint"]);
            }
        }
        tree.set_text("GameNameLabel", &db.string("COLON_GAME_NAME"));
        tree.set_point("GameNameLabel", P::Top, "MapInfoPaneContainer", P::Bottom, 0.0, -0.005);
        tree.set_point("GameNameValue", P::TopLeft, "GameNameLabel", P::TopLeft, 0.0, 0.0);
        tree.set_point("GameCreatorLabel", P::Top, "GameNameLabel", P::Bottom, 0.0, -0.002);
        tree.set_text("CustomCreateTitle", "Host a Game");
        tree.set_text("CustomCreateInfo", "To host a game for others to join, start a server.");
        tree.set_text("CreateButtonText", "|cffffffffS|rtart Server");
        tree.set_shortcut("CreateButton", "S");
        self.connecting = None;
        self.browse.selected = None;
        self.browse.map = None;
        self.browse.scroll = 0;
        self.browse.name_focus = true;
        self.search(port);
        self.sync_join(tree, db);
    }

    /// Searching for games on the game port `port`, and at the hosts remembered and those
    /// named on the command line, starts or goes on.
    pub(super) fn search(&mut self, port: u16) {
        self.port = port;
        if self.browser.is_none() {
            self.direct.clear();
            self.browse.looked.clear();
            self.browser = Browser::new(port, TFT, VERSION).map_err(|e| log::warn!("lan: {e}")).ok();
        }
        // (A server may have been joined, and so remembered, since the search began.)
        let hosts: Vec<String> = DIRECT.get().into_iter().flatten().cloned().chain(self.browse.servers.list.iter().map(|s| s.address.clone())).collect();
        for h in hosts {
            self.look_up(&h);
        }
    }

    /// Looks a server's address up (again, if it was not found before), to be asked for
    /// its game from then on.
    fn look_up(&mut self, address: &str) {
        let key = address.to_ascii_lowercase();
        match self.browse.looked.get(&key).map(|l| l.at) {
            // Under way.
            Some(None) => return,
            Some(Some(Some(at))) => return self.found(key, Some(at)),
            _ => {}
        }
        self.browse.looked.insert(key.clone(), Lookup { at: None, since: Instant::now() });
        let port = self.port;
        // An address in numbers needs no name server.
        let numbers = address.split(':').next().is_some_and(|h| h.parse::<std::net::Ipv4Addr>().is_ok());
        if numbers {
            self.found(key, resolve(address, port));
        } else {
            let to = self.browse.found.0.clone();
            std::thread::spawn(move || {
                let at = resolve(&key, port);
                let _ = to.send((key, at));
            });
        }
    }

    fn found(&mut self, key: String, at: Option<(SocketAddr, bool)>) {
        match at {
            Some(d) => {
                if !self.direct.contains(&d) {
                    self.direct.push(d);
                }
                if let Some(b) = self.browser.as_mut() {
                    b.add_direct(d.0);
                }
            }
            None => log::warn!("lan: no address for {key}"),
        }
        self.browse.looked.insert(key, Lookup { at: Some(at), since: Instant::now() });
    }

    /// Asks the host at `host` (with `port`, if one is given) for its game, which is joined
    /// once it answers (`update`).  Err is a message to show (a string's key, or the text
    /// itself).
    pub fn connect(&mut self, host: &str, port: Option<u16>, game_port: u16) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("NETERROR_NOPLAYERNAMESPECIFIED".into());
        }
        self.search(game_port);
        if self.browser.is_none() {
            return Err("NETERROR_JOINGAMEFAILED".into());
        }
        let address = address(host, port);
        self.look_up(&address);
        self.connecting = Some((address, Instant::now()));
        Ok(())
    }

    /// The host is no longer waited on.
    pub fn cancel_connect(&mut self) {
        self.connecting = None;
    }

    /// The host asked for its game answers, and the game is joined, or it is given up on.
    pub(super) fn connect_update(&mut self) -> Option<Event> {
        let (address, since) = self.connecting.clone()?;
        let l = self.browse.looked.get(&address.to_ascii_lowercase())?;
        let message = match l.at {
            None => return None,
            Some(None) => format!("No address was found for {address}."),
            Some(Some((at, _))) => {
                if let Some(k) = self.game_at(at) {
                    self.connecting = None;
                    return Some(self.join_game(k, address).map_or_else(|key| Event::Notice(key.into()), |()| Event::Connected));
                }
                if since.max(l.since).elapsed() < CONNECT_WAIT {
                    return None;
                }
                format!("No game answered at {address}.")
            }
        };
        self.connecting = None;
        Some(Event::Notice(message))
    }

    /// The game offered at an address, the one last heard of.
    fn game_at(&self, at: SocketAddr) -> Option<usize> {
        self.games().iter().enumerate().filter(|(_, g)| g.0 == at).max_by_key(|(_, g)| g.2).map(|(k, _)| k)
    }

    /// The table's rows, of every tab: the servers remembered, and the games found besides.
    fn rows(&self) -> Vec<Row> {
        let mut seen: Vec<SocketAddr> = Vec::new();
        let ping = |at| self.browser.as_ref().and_then(|b| b.latency(at)).map_or(Latency::Asking, Latency::Ping);
        let local = |at| self.browser.as_ref().is_some_and(|b| b.is_local(at));
        let mut rows: Vec<Row> = self.browse.servers.list.iter().map(|s| {
            let l = self.browse.looked.get(&s.address.to_ascii_lowercase());
            let at = l.and_then(|l| l.at.flatten()).map(|a| a.0);
            let game = at.and_then(|at| self.game_at(at));
            let latency = match (l, at, game) {
                (_, Some(at), Some(_)) => ping(at),
                (Some(l), ..) if l.at.is_none() || (at.is_some() && l.since.elapsed() < ANSWER_WAIT) => Latency::Asking,
                _ => Latency::Offline,
            };
            seen.extend(at);
            Row { address: s.address.clone(), game, latency, connected: s.connected, lan: game.is_some() && at.is_some_and(local), favorite: s.favorite }
        }).collect();
        for (at, ..) in self.games() {
            if !seen.contains(at) {
                seen.push(*at);
                let address = address(&at.ip().to_string(), (at.port() != self.port).then_some(at.port()));
                rows.push(Row { address, game: self.game_at(*at), latency: ping(*at), connected: None, lan: local(*at), favorite: false });
            }
        }
        servers::sort(&mut rows);
        rows
    }

    fn selected_row(&self) -> Option<&Row> {
        let a = self.browse.selected.as_ref()?;
        self.browse.rows.iter().find(|r| r.address == *a)
    }

    /// The chosen server, when it offers no game: joining it waits for one.
    pub fn selected_offline(&self) -> Option<String> {
        self.selected_row().filter(|r| r.game.is_none()).map(|r| r.address.clone())
    }

    /// The chosen server, unless it is a favorite: Add Favorite offers it.
    pub fn selected_stranger(&self) -> Option<String> {
        self.selected_row().filter(|r| !r.favorite).map(|r| r.address.clone())
    }

    pub fn has_selection(&self) -> bool {
        self.selected_row().is_some()
    }

    /// Joins the chosen server's game.
    pub fn join(&mut self) -> Result<(), &'static str> {
        let Some((k, address)) = self.selected_row().and_then(|r| Some((r.game?, r.address.clone()))) else { return Err("NETERROR_NOGAMESPECIFIED") };
        self.join_game(k, address)
    }

    /// The host seated this computer: its server goes to the history.
    pub(super) fn keep_joined(&mut self) {
        if let Some(a) = self.joining.take() {
            self.browse.servers.joined(&a);
        }
    }

    /// A server typed goes to the favorites, and is chosen.
    pub fn add_favorite(&mut self, host: &str, port: Option<u16>, tree: &mut FrameTree, db: &FrameDb) {
        let address = address(host, port);
        self.browse.servers.add_favorite(&address);
        self.look_up(&address);
        self.browse.selected = Some(address);
        if self.browse.tab != Tab::All {
            self.browse.tab = Tab::Favorites;
        }
        self.sync_join(tree, db);
        self.show_selected(tree);
    }

    /// The tabs and Remove.  Returns whether the button was one of them.
    pub fn browse_button(&mut self, name: &str, tree: &mut FrameTree, db: &FrameDb) -> bool {
        if let Some((_, tab)) = TABS.iter().find(|t| t.0 == name) {
            self.browse.tab = *tab;
            self.browse.scroll = 0;
        } else if name == "RemoveServerButton" {
            let Some(a) = self.selected_row().map(|r| r.address.clone()) else { return true };
            self.browse.servers.remove(&a, self.browse.tab);
        } else {
            return false;
        }
        self.sync_join(tree, db);
        true
    }

    /// The rows made again, and the screen's frames for them and for the one chosen.
    pub(super) fn sync_join(&mut self, tree: &mut FrameTree, db: &FrameDb) {
        let tab = self.browse.tab;
        self.browse.rows = self.rows().into_iter().filter(|r| r.on(tab)).collect();
        // What is chosen stays so only while it shows.
        if self.selected_row().is_none() {
            self.browse.selected = None;
        }
        for (name, t) in TABS {
            press_tab(tree, name, t == tab);
        }
        let row = self.selected_row();
        let removable = row.is_some_and(|r| r.favorite || r.connected.is_some());
        let g = row.and_then(|r| r.game).and_then(|k| self.games().get(k)).map(|g| &g.1);
        let (flags, speed) = g.map_or((crate::advanced::DEFAULT_FLAGS, 0), |g| net::from_settings(g.stat.settings));
        // The name, then how many of the slots are taken (as 1.27b counts them: the slots
        // less those open to people).
        tree.set_text("GameNameValue", &g.map_or(String::new(), |g| format!("{} ({}/{})", g.name, (g.slots_total + g.players).saturating_sub(g.player_slots), g.slots_total)));
        tree.set_text("GameCreatorValue", g.map_or("", |g| g.stat.host.as_str()));
        tree.set_text("GameSpeedValue", &g.map_or(String::new(), |_| db.string(speed_key(speed))));
        let map = g.map(|g| self.map_path(&g.stat.map_path));
        if map != self.browse.map {
            self.browse.map = map.clone();
            self.summary_due = Some(map);
        }
        tree.set_enabled("RemoveServerButton", removable);
        // The other buttons stay enabled: without a name or a game they say what is needed.
        self.set_bar(tree);
        crate::advanced::display(tree, db, flags);
    }

    /// Names looked up, answers, and time passing change the rows.
    pub(super) fn browse_update(&mut self, tree: &mut FrameTree, db: &FrameDb) {
        while let Ok((key, at)) = self.browse.found.1.try_recv() {
            self.found(key, at);
        }
        if let Some(b) = self.browser.as_mut() {
            b.poll();
            // In a lobby it is only kept up with.
            if tree.get(NAME_BOX).is_none() {
                return;
            }
            let tab = self.browse.tab;
            let rows: Vec<Row> = self.rows().into_iter().filter(|r| r.on(tab)).collect();
            // (A game's own details may change with its row the same.)
            let game = self.selected_row().and_then(|r| r.game).and_then(|k| self.games().get(k)).map(|g| g.1.clone());
            if rows != self.browse.rows || game != self.browse.shown {
                self.browse.shown = game;
                self.sync_join(tree, db);
            }
        }
    }

    /// The rows the table shows at once, once it is laid out.
    fn page(tree: &FrameTree) -> Option<usize> {
        tree.get("ServerListContainer").and_then(|i| tree.frames[i].rect).map(|c| ((c.h() - 2.0 * END) / ROW) as usize)
    }

    /// The rows past the first page, and the first row shown.
    fn past(&self, tree: &FrameTree) -> (usize, usize) {
        let past = Self::page(tree).map_or(0, |n| self.browse.rows.len().saturating_sub(n));
        (past, self.browse.scroll.min(past))
    }

    /// The scroll bar shows only when the rows outgrow the table (as the profile list's).
    fn set_bar(&self, tree: &mut FrameTree) {
        tree.layout();
        let Some(bar) = tree.get("ListScrollBar") else { return };
        let (past, first) = self.past(tree);
        tree.frames[bar].visible = past > 0;
        tree.frames[bar].range = (past > 0).then_some((0.0, past as f32, 1.0));
        tree.frames[bar].value = (past - first) as f32;
        tree.layout();
    }

    /// The table scrolls to the row chosen.
    fn show_selected(&mut self, tree: &mut FrameTree) {
        let Some(k) = self.browse.rows.iter().position(|r| Some(&r.address) == self.browse.selected.as_ref()) else { return };
        let (page, first) = (Self::page(tree).unwrap_or(1).max(1), self.past(tree).1);
        self.browse.scroll = first.clamp((k + 1).saturating_sub(page), k);
        self.set_bar(tree);
    }

    /// The pointer moved the table's scroll bar: the table follows it.
    pub fn follow_bar(&mut self, tree: &mut FrameTree) {
        let Some(bar) = tree.scrolled.filter(|&b| Some(b) == tree.get("ListScrollBar")) else { return };
        tree.scrolled = None;
        let past = tree.frames[bar].range.map_or(0.0, |r| r.1);
        self.browse.scroll = (past - tree.frames[bar].value).round().max(0.0) as usize;
    }

    /// The mouse wheel over the table scrolls it a row a notch.
    pub fn browse_wheel(&mut self, tree: &mut FrameTree, x: f32, y: f32, lines: f32) {
        if !self.browse.list.is_some_and(|r| r.contains(x, y)) {
            return;
        }
        self.browse.wheel += lines;
        let notches = self.browse.wheel.trunc();
        self.browse.wheel -= notches;
        let (past, first) = self.past(tree);
        self.browse.scroll = (first as i64 - notches as i64).clamp(0, past as i64) as usize;
        self.set_bar(tree);
    }

    /// A click in the table chooses a server; a second on it within 0.4 s (as the game's
    /// double click on a unit) returns true: it is to be joined.
    pub fn click(&mut self, tree: &mut FrameTree, db: &FrameDb, x: f32, y: f32) -> bool {
        let Some(r) = self.browse.list.filter(|r| r.contains(x, y)) else { return false };
        let k = ((r.y1 - y) / ROW) as usize;
        if k >= Self::page(tree).unwrap_or(0) {
            return false;
        }
        let Some(address) = self.browse.rows.get(k + self.past(tree).1).map(|r| r.address.clone()) else { return false };
        let now = Instant::now();
        if self.browse.last_click.take().is_some_and(|(a, t)| a == address && now - t < Duration::from_millis(400)) {
            return true;
        }
        self.browse.last_click = Some((address.clone(), now));
        self.browse.selected = Some(address);
        self.sync_join(tree, db);
        false
    }

    /// The table's rows, the chosen one highlighted.
    pub(super) fn browse_draws(&mut self, tree: &FrameTree, db: &FrameDb, out: &mut Vec<Draw>) {
        let Some(c) = tree.get("ServerListContainer").and_then(|i| tree.frames[i].rect) else { return };
        // The rows stop at the scroll bar while it shows.
        let bar = tree.get("ListScrollBar").filter(|&b| tree.is_visible(b)).and_then(|b| tree.frames[b].rect).map_or(0.0, |r| r.w());
        let inner = Rect { x0: c.x0 + COLUMNS[0], x1: c.x1 - SIDE - bar, y0: c.y0 + END, y1: c.y1 - END };
        self.browse.list = Some(inner);
        let font = db.decorate("MasterFont");
        let mut text = |rect, text, color, justify_h| out.push(Draw::Text { font: font.clone(), size: TEXT, rect, text, color, justify_h, justify_v: Justify::Middle, shadow: None });
        if self.browse.rows.is_empty() {
            let empty = match self.browse.tab {
                Tab::All => "No servers found.",
                Tab::Lan => "No games found on this network.",
                Tab::History => "No servers joined yet.",
                Tab::Favorites => "No favorites added yet.",
            };
            text(inner, empty.to_string(), [0.5, 0.5, 0.5, 1.0], Justify::Middle);
            return;
        }
        let (now, first, page) = (servers::now(), self.past(tree).1, Self::page(tree).unwrap_or(0));
        for (k, r) in self.browse.rows.iter().skip(first).take(page).enumerate() {
            let y1 = inner.y1 - k as f32 * ROW;
            let row = Rect { x0: inner.x0, x1: inner.x1, y0: y1 - ROW, y1 };
            let chosen = self.browse.selected.as_ref() == Some(&r.address);
            if chosen {
                out.push(Draw::Image { texture: String::new(), rect: row, uv: [0.0, 0.0, 1.0, 1.0], color: [0.0, 0.0, 0.8, 0.8], blend: w3_ui::Blend::Alpha, rotated: false });
            }
            let color = match (chosen, r.latency) {
                (true, _) => [1.0, 0.8, 0.0, 1.0],
                (_, Latency::Offline) => [0.6, 0.6, 0.6, 1.0],
                _ => [1.0; 4],
            };
            for (k, cell) in [r.address.clone(), r.latency_text(), servers::ago(r.connected, now), r.source().to_string()].into_iter().enumerate() {
                let x0 = c.x0 + COLUMNS[k] + 0.004;
                let x1 = COLUMNS.get(k + 1).map_or(row.x1, |x| c.x0 + x);
                let cell = shorten(cell, |t| db.text_width(&font, TEXT, t) <= x1 - x0);
                out.push(Draw::Text { font: font.clone(), size: TEXT, rect: Rect { x0, x1: x1 + 0.004, ..row }, text: cell, color, justify_h: Justify::Start, justify_v: Justify::Middle, shadow: None });
            }
        }
    }
}

/// A cell's text, its end cut for "..." when it does not fit.
fn shorten(text: String, fits: impl Fn(&str) -> bool) -> String {
    if fits(&text) {
        return text;
    }
    let mut t = text;
    while t.pop().is_some() {
        let short = format!("{t}...");
        if fits(&short) {
            return short;
        }
    }
    t
}

/// The open tab stays pressed in, its text white.
fn press_tab(tree: &mut FrameTree, name: &str, open: bool) {
    if let Some(i) = tree.get(name) {
        tree.frames[i].latched = open;
    }
    if let Some(t) = tree.get(&format!("{name}Text")) {
        tree.frames[t].color = open.then_some([1.0; 4]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lan(servers: &[(&str, bool, Option<u64>)]) -> Lan {
        let mut l = Lan::new(Path::new("."), "Tester".into(), Default::default());
        l.browse.servers.list = servers.iter().map(|&(a, favorite, connected)| servers::Server { address: a.into(), favorite, connected }).collect();
        l
    }

    fn free_port() -> u16 {
        std::net::UdpSocket::bind(("0.0.0.0", 0)).unwrap().local_addr().unwrap().port()
    }

    #[test]
    fn a_long_address_is_cut_to_its_column() {
        assert_eq!(shorten("short".into(), |t| t.len() <= 8), "short");
        assert_eq!(shorten("much too long".into(), |t| t.len() <= 8), "much ...");
    }

    #[test]
    fn a_server_that_does_not_answer_is_asked_then_offline() {
        let mut l = lan(&[("127.0.0.1:9", true, None), ("nowhere:port", false, Some(1))]);
        l.search(free_port());
        let since = Instant::now();
        while l.browse.looked["nowhere:port"].at.is_none() && since.elapsed() < Duration::from_secs(10) {
            if let Ok((k, at)) = l.browse.found.1.recv_timeout(Duration::from_millis(100)) {
                l.found(k, at);
            }
        }
        let latency = |l: &Lan| l.rows().iter().map(|r| r.latency).collect::<Vec<_>>();
        // The one asked is waited on; the one with no address is offline at once.
        assert_eq!(latency(&l), [Latency::Asking, Latency::Offline]);
        l.browse.looked.get_mut("127.0.0.1:9").unwrap().since -= ANSWER_WAIT;
        assert_eq!(latency(&l), [Latency::Offline, Latency::Offline]);
    }
}
