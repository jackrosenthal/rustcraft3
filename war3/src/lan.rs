//! The Local Area Network screens: CLocalMultiplayerJoin (the games found, the player's
//! name, Create and Join), CLocalMultiplayerCreate (a map to host, which the Custom Game
//! screen's map list chooses), and CGameChatroom (the game setup everyone shares, with
//! chat, which the host starts).  They speak the original's protocol (`w3_net`), so the
//! original's games are listed and joined, and it can join theirs.

use std::net::{SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use w3_net::client::{self, Browser, Client};
use w3_net::host::{self, HOST_PID, Host, HostMap};
use w3_net::packet::{TFT, ROC, VERSION, leave};
use w3_net::{Chat, GameInfo, GameStat, SlotTable};
use w3_ui::{Draw, FrameDb, FramePoint as P, FrameTree, Justify, Rect};

use crate::editline::{EditKey, EditLine};
use crate::gamecheck::{self, Fingerprint};
use crate::net::{self, Holder, NetSlot, Setup};

mod draft;

const ROW: f32 = 0.0195;
/// CLocalMultiplayerJoin's name box takes 15 characters (FUN_6f104350).
pub const NAME_LEN: usize = 15;
/// A GAMEINFO's game type: a custom map, one of Blizzard's (8), a saved game (0x200).
const GAME_CUSTOM: u32 = 1;
const GAME_BLIZZARD: u32 = 8;
const GAME_SAVED: u32 = 0x200;

/// The hosts named on the command line (`--connect`), as typed: listed though on
/// another network.
static DIRECT: OnceLock<Vec<String>> = OnceLock::new();

pub fn set_direct(hosts: Vec<String>) {
    let _ = DIRECT.set(hosts);
}

/// A host named on the command line: its address (at the game port when it names
/// none), and whether it named its port, which the game is then joined at (a router's
/// forwarded port, which the host's GAMEINFO does not know).
fn resolve(host: &str, game_port: u16) -> Option<(SocketAddr, bool)> {
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) => (name, Some(port.parse::<u16>().ok()?)),
        None => (host, None),
    };
    // The game port's socket is IPv4's (0.0.0.0).
    let addr = (name, port.unwrap_or(game_port)).to_socket_addrs().ok()?.find(|a| a.is_ipv4())?;
    Some((addr, port.is_some()))
}

/// How long Direct Connect waits for its host's game.
const CONNECT_WAIT: Duration = Duration::from_secs(5);

/// What the screens ask of the glue.
pub enum Event {
    /// The lobby is open.
    Lobby,
    /// Back to the game list, with a message to show (a NETERROR key), if any.
    Joining(Option<&'static str>),
    /// Direct Connect found its host's game and asked to join it.
    Connected,
    /// A message to show (a string's key, or the text itself).
    Notice(String),
    /// The game begins: its map, the setup for this computer, how it plays, and its
    /// speed.
    Start(PathBuf, Vec<w3_game::LobbySlot>, net::Role, u8, u32),
    /// A loaded game begins: its map, its saved state, the setup for this computer (a
    /// save in the original's format starts its map so before it loads), how it plays,
    /// its speed, and this computer's player.
    StartSaved(PathBuf, Vec<u8>, Vec<w3_game::LobbySlot>, net::Role, u8, u8),
}

/// The heights of the game list's name box and the lobby's chat line.
const NAME_SIZE: f32 = 0.012;
const CHAT_SIZE: f32 = 0.015;

pub struct Lan {
    pub name: EditLine,
    port: u16,
    game_dir: PathBuf,
    browser: Option<Browser>,
    /// The hosts named on the command line or connected to, resolved (`resolve`).
    direct: Vec<(SocketAddr, bool)>,
    /// Direct Connect's host, while its game is awaited, and since when.
    connecting: Option<(SocketAddr, Instant)>,
    pub selected: Option<usize>,
    /// The game list's row last clicked and when, for double clicks.
    last_click: Option<(usize, Instant)>,
    list: Option<Rect>,
    /// The lobby: as host, or joined to one; this computer's player id in it.
    host: Option<Box<Host>>,
    client: Option<Box<Client>>,
    me: u8,
    pub setup: Setup,
    /// A joined player's game: as offered, and its slots until this computer has the
    /// map they are of.
    joined: Option<GameInfo>,
    table: Option<SlotTable>,
    pub chat: Vec<String>,
    /// The chat's first line shown while scrolled back from its newest lines.
    chat_first: Option<usize>,
    draft_chat_end: usize,
    handicap_open: bool,
    /// Wheel movement short of a notch.
    wheel_lines: f32,
    /// Since the lobby's chat line took the focus: its cursor blinks from then.
    cursor_clock: std::time::Instant,
    pub line: EditLine,
    /// The lobby's frames need rebuilding (the setup changed).
    pub rebuild: bool,
    /// The game list's selection changed, and its map's details are due.
    pub summary_due: Option<PathBuf>,
    /// A joined player's copy of the host's map, when this computer has it.
    local_map: Option<PathBuf>,
    /// The saved game being loaded (the host's file).
    save: Option<Vec<u8>>,
    /// The countdown to the start: seconds since it began.
    countdown: Option<f32>,
    /// Sound labels for the glue to play.
    pub sounds: Vec<String>,
    /// Sounds the lobby's chat asked for (/nuke, /play), for the glue to play.
    pub chat_sounds: Vec<crate::chatsound::ChatSound>,
    /// The game's sound labels (`w3_audio::Audio::labels`), for /play and /sounds, once
    /// given.
    sound_labels: Option<Vec<String>>,
    /// The people the host turned out, by id and name, until they are gone.
    kicked: Vec<(u8, String)>,
    /// The map's name, while the host's lobby serves Mafarazzo TD's dashboard.
    tddash: Option<String>,
    // A joined client can show the map even before (or without) a ballot from the host.
    mafarazzo_map: bool,
    draft: Option<draft::Draft>,
    /// What this computer plays with (crate::gamecheck); and, by id, how each player who
    /// has answered the host's differs from it (nothing for one alike).
    fingerprint: Fingerprint,
    checked: Vec<(u8, Vec<String>)>,
    /// The host starts whatever the check says (/ignorecheck).
    unchecked: bool,
    /// A joined player's: the host has said its fingerprints.
    host_checked: bool,
}

impl Lan {
    pub fn new(game_dir: &Path, name: String, fingerprint: Fingerprint) -> Lan {
        Lan {
            name: EditLine::new(name),
            port: net::DEFAULT_PORT,
            game_dir: game_dir.to_path_buf(),
            browser: None,
            direct: Vec::new(),
            connecting: None,
            selected: None,
            last_click: None,
            list: None,
            host: None,
            client: None,
            me: 0,
            setup: Setup::default(),
            joined: None,
            table: None,
            chat: Vec::new(),
            chat_first: None,
            draft_chat_end: 0,
            handicap_open: false,
            wheel_lines: 0.0,
            cursor_clock: std::time::Instant::now(),
            line: EditLine::default(),
            rebuild: false,
            summary_due: None,
            local_map: None,
            save: None,
            countdown: None,
            sounds: Vec::new(),
            chat_sounds: Vec::new(),
            sound_labels: None,
            kicked: Vec::new(),
            tddash: None,
            mafarazzo_map: false,
            draft: None,
            fingerprint,
            checked: Vec::new(),
            unchecked: false,
            host_checked: false,
        }
    }

    /// A map's path as the protocol names it: within the game folder, relative to it,
    /// with backslashes (`Maps\(2)BootyBay.w3m`).
    fn map_name(&self, map: &Path) -> String {
        map.strip_prefix(&self.game_dir).unwrap_or(map).to_string_lossy().replace('/', "\\")
    }

    fn map_path(&self, name: &str) -> PathBuf {
        let p = PathBuf::from(name.replace('\\', "/"));
        if p.is_absolute() { p } else { self.game_dir.join(p) }
    }

    /// The game list screen: searching starts.
    pub fn attach_join(&mut self, tree: &mut FrameTree, db: &FrameDb, port: u16) {
        self.search(port);
        self.selected = None;
        self.connecting = None;
        self.sync_join(tree, db);
    }

    /// Searching for games on the game port `port`, and at the hosts named on the
    /// command line, unless it goes on already.
    fn search(&mut self, port: u16) {
        self.port = port;
        if self.browser.is_none() {
            self.direct = DIRECT.get().into_iter().flatten().filter_map(|h| resolve(h, port).or_else(|| {
                log::warn!("lan: no address for {h}");
                None
            })).collect();
            self.browser = Browser::new(port, TFT, VERSION).map_err(|e| log::warn!("lan: {e}")).ok();
            if let Some(b) = self.browser.as_mut() {
                b.direct = self.direct.iter().map(|d| d.0).collect();
            }
        }
    }

    /// Direct Connect (the main menu's): the host at `host` (with `port`, if one is
    /// given) is asked for its game, which is joined once it answers (`update`), searching
    /// on the game port `game_port`.  Err is a message to show (a string's key, or the
    /// text itself).
    pub fn connect(&mut self, host: &str, port: Option<u16>, game_port: u16) -> Result<(), String> {
        if self.name.is_empty() {
            return Err("NETERROR_NOPLAYERNAMESPECIFIED".into());
        }
        let host = host.trim();
        if host.is_empty() {
            return Err("Type the address of the computer hosting the game.".into());
        }
        let typed = match port {
            Some(p) => format!("{host}:{p}"),
            None => host.to_string(),
        };
        let Some(direct) = resolve(&typed, game_port) else { return Err(format!("No address was found for {host}.")) };
        self.search(game_port);
        let Some(b) = self.browser.as_mut() else { return Err("NETERROR_JOINGAMEFAILED".into()) };
        b.add_direct(direct.0);
        if !self.direct.contains(&direct) {
            self.direct.push(direct);
        }
        self.connecting = Some((direct.0, Instant::now()));
        Ok(())
    }

    /// Direct Connect no longer waits on its host; off the game list, searching stops.
    pub fn cancel_connect(&mut self, searching: bool) {
        self.connecting = None;
        if !searching {
            self.browser = None;
        }
    }

    pub fn connecting(&self) -> bool {
        self.connecting.is_some()
    }

    pub fn detach(&mut self) {
        self.browser = None;
    }

    fn games(&self) -> &[(std::net::SocketAddr, GameInfo, std::time::Instant)] {
        self.browser.as_ref().map_or(&[], |b| &b.games)
    }

    fn sync_join(&self, tree: &mut FrameTree, db: &FrameDb) {
        let g = self.selected.and_then(|k| self.games().get(k)).map(|g| &g.1);
        let (flags, speed) = g.map_or((crate::advanced::DEFAULT_FLAGS, 0), |g| net::from_settings(g.stat.settings));
        tree.set_text("GameCreatorValue", g.map_or("", |g| g.stat.host.as_str()));
        tree.set_text("GameSpeedValue", &g.map_or(String::new(), |_| db.string(speed_key(speed))));
        crate::advanced::display(tree, db, flags);
        // The buttons stay enabled: without a name or a game they say what is needed.
    }

    /// Searches go on, the lobby's messages come in.
    pub fn update(&mut self, tree: &mut FrameTree, db: &FrameDb) -> Option<Event> {
        if let Some(b) = self.browser.as_mut() {
            if b.poll() {
                let n = b.games.len();
                self.selected = self.selected.filter(|&k| k < n);
                self.sync_join(tree, db);
            }
        }
        if let Some((addr, since)) = self.connecting {
            if let Some(k) = self.games().iter().position(|g| g.0.ip() == addr.ip()) {
                self.connecting = None;
                self.selected = Some(k);
                self.sync_join(tree, db);
                return Some(self.join().map_or_else(|key| Event::Notice(key.into()), |()| Event::Connected));
            }
            if since.elapsed() >= CONNECT_WAIT {
                self.connecting = None;
                return Some(Event::Notice(format!("No game answered at {addr}.")));
            }
        }
        if self.host.is_some() {
            let e = self.host_update(db);
            self.publish_tddash(false);
            return e;
        }
        if self.client.is_some() {
            return self.client_update(db);
        }
        None
    }

    /// Typing goes to the name on the game list, to the chat line in the lobby.
    pub fn key(&mut self, c: char, tree: &mut FrameTree, db: &FrameDb, lobby: bool) -> bool {
        let (text, max) = if lobby { (&mut self.line, 255) } else { (&mut self.name, NAME_LEN) };
        match c {
            '\u{8}' => text.backspace(),
            '\r' | '\n' if lobby => {
                let line = self.line.take();
                if !line.trim().is_empty() {
                    self.say(&line);
                }
            }
            c if !c.is_control() && text.chars().count() < max => text.insert(c),
            _ => return false,
        }
        if !lobby {
            self.sync_join(tree, db);
        }
        true
    }

    /// Left, Right, Home, End, or Delete in the name on the game list, in the chat line
    /// in the lobby.
    pub fn edit_key(&mut self, key: EditKey, tree: &mut FrameTree, db: &FrameDb, lobby: bool) {
        if lobby {
            self.line.key(key);
        } else {
            self.name.key(key);
            self.sync_join(tree, db);
        }
    }

    /// The edit box `frame`'s text area (inside its EditBorderSize), while it shows.
    fn edit_rect(tree: &FrameTree, frame: &str) -> Option<Rect> {
        let i = tree.get(frame).filter(|&i| tree.is_visible(i))?;
        let r = tree.frames[i].rect?;
        let inset = tree.frames[i].def.num("EditBorderSize").unwrap_or(0.009);
        Some(Rect { x0: r.x0 + inset, x1: r.x1 - inset, ..r })
    }

    /// A press in the name's box (the chat line's, in the lobby) puts its cursor there.
    pub fn edit_click(&mut self, tree: &FrameTree, db: &FrameDb, x: f32, y: f32, lobby: bool) {
        let (frame, line, size) = if lobby { ("ChatEditBox", &mut self.line, CHAT_SIZE) } else { ("PlayerNameEditBox", &mut self.name, NAME_SIZE) };
        let Some(i) = tree.get(frame).filter(|&i| tree.is_visible(i)) else { return };
        if !tree.frames[i].rect.is_some_and(|r| r.contains(x, y)) {
            return;
        }
        if let Some(r) = Self::edit_rect(tree, frame) {
            line.set_caret(db.caret_index(&db.decorate("MasterFont"), size, line, x - r.x0));
            self.cursor_clock = std::time::Instant::now();
        }
    }

    /// A click in the game list chooses a game; a second on it within 0.4 s (as the
    /// game's double click on a unit) returns true: the game is to be joined.
    pub fn click(&mut self, tree: &mut FrameTree, db: &FrameDb, x: f32, y: f32) -> bool {
        let Some(r) = self.list else { return false };
        if !r.contains(x, y) {
            return false;
        }
        let k = ((r.y1 - y) / ROW) as usize;
        if k >= self.games().len() {
            return false;
        }
        let now = Instant::now();
        if self.last_click.take().is_some_and(|(row, t)| row == k && now - t < Duration::from_millis(400)) {
            return true;
        }
        self.last_click = Some((k, now));
        self.selected = Some(k);
        self.summary_due = Some(self.map_path(&self.games()[k].1.stat.map_path));
        self.sync_join(tree, db);
        false
    }

    /// The map's slots for the setup, in its player order: its users' open, its
    /// computers' computers.  With custom forces each slot's team is its player's force;
    /// with fixed player settings the map's races hold and its computers are locked.
    /// With full observers or referees, the players the map leaves unused are the
    /// Observers team (team 12, as CPlayerSlot's team list ends).
    fn map_setup(summary: &crate::skirmish::MapSummary, flags: u32) -> Setup {
        let info = &summary.info;
        let fixed = info.flags & 0x20 != 0;
        let forces: Vec<String> = if info.flags & 0x40 != 0 { info.forces.iter().map(|f| summary.text(&f.name)).collect() } else { Vec::new() };
        let force = |id: u32| info.forces.iter().position(|f| f.players & (1 << id) != 0).unwrap_or(0) as i32;
        let mut players: Vec<_> = info.players.iter().filter(|p| p.kind == 1 || p.kind == 2).collect();
        players.sort_by_key(|p| p.id);
        let mut slots: Vec<NetSlot> = players
            .iter()
            .enumerate()
            .map(|(k, p)| NetSlot {
                player: p.id as u8,
                holder: if p.kind == 2 { Holder::Computer(1) } else { Holder::Open },
                name: String::new(),
                race: if fixed { p.race.min(4) as usize } else { 0 },
                team: if forces.is_empty() { k as i32 } else { force(p.id) },
                color: p.id as i32,
                handicap: 0,
                locked: fixed && p.kind == 2,
            })
            .collect();
        if flags & 0x10 != 0 || flags & 0x400000 != 0 {
            let used: Vec<u8> = slots.iter().map(|s| s.player).collect();
            for id in (0..12u8).filter(|id| !used.contains(id)) {
                slots.push(NetSlot { player: id, holder: Holder::Open, name: String::new(), race: 0, team: OBSERVERS, color: id as i32, handicap: 0, locked: false });
            }
        }
        Setup { slots, flags, fixed, forces, ..Default::default() }
    }

    /// Hosts a game on a map, its user slots open for others, the host in the first.
    /// `chain` gives the game's scripts, which the map's checksums cover.
    pub fn host_game(&mut self, map: &Path, summary: &crate::skirmish::MapSummary, game: &str, expansion: bool, speed: u8, flags: u32, chain: &w3_mpq::Chain) -> Result<(), &'static str> {
        let mut setup = Lan::map_setup(summary, flags);
        let first = setup.slots.iter_mut().find(|s| s.holder == Holder::Open && s.team != OBSERVERS).ok_or("NETERROR_CREATEGAMEFAILED")?;
        first.holder = Holder::Human(HOST_PID);
        first.name = self.name.to_string();
        setup.game = game.to_string();
        setup.map = self.map_name(map);
        setup.speed = speed;
        let users = summary.info.players.iter().filter(|p| p.kind == 1).count() as u32;
        let game_type = GAME_CUSTOM | if summary.signed { GAME_BLIZZARD } else { 0 };
        self.host_setup(map, setup, summary, expansion, game_type, users, None, chain)
    }

    /// Offers the setup's game.  A loaded game is offered as 1.27b offers one: by its
    /// save's path and an identifier of the save in place of the map's, its size and
    /// SHA-1 zero (the map itself is still checked as a joining player's MAPCHECK).
    #[allow(clippy::too_many_arguments)]
    fn host_setup(&mut self, map: &Path, setup: Setup, summary: &crate::skirmish::MapSummary, expansion: bool, game_type: u32, users: u32, save: Option<(String, u32)>, chain: &w3_mpq::Chain) -> Result<(), &'static str> {
        let failed = |e: &dyn std::fmt::Display| {
            log::warn!("lan: hosting: {e}");
            "NETERROR_CREATEGAMEFAILED"
        };
        let bytes = std::fs::read(map).map_err(|e| failed(&e))?;
        let archive = w3_mpq::Archive::open(map).map_err(|e| failed(&e))?;
        let (common, blizzard) = (chain.read("Scripts\\common.j").unwrap_or_default(), chain.read("Scripts\\blizzard.j").unwrap_or_default());
        let checksums = w3_net::map::Checksums::compute(&bytes, &common, &blizzard, |n| archive.read(n).ok());
        let stat = match save {
            Some((path, id)) => GameStat { settings: net::settings(setup.flags, setup.speed), map_width: 0, map_height: 0, map_xoro: id, map_path: path, host: self.name.to_string(), map_sha1: [0; 20] },
            None => GameStat {
                settings: net::settings(setup.flags, setup.speed),
                map_width: summary.info.playable_width as u16,
                map_height: summary.info.playable_height as u16,
                map_xoro: checksums.xoro,
                map_path: setup.map.clone(),
                host: self.name.to_string(),
                map_sha1: checksums.sha1,
            },
        };
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() ^ d.as_secs() as u32);
        let table = setup.table(seed, None);
        let info = GameInfo {
            product: if expansion { TFT } else { ROC },
            version: VERSION,
            host_counter: 0,
            entry_key: 0,
            name: setup.game.clone(),
            stat,
            slots_total: table.slots.len() as u32,
            game_type,
            players: 1,
            player_slots: users,
            uptime: 0,
            port: self.port,
        };
        // The game list's searches stop; the host answers others'.
        self.browser = None;
        let h = Host::new(self.port, info, HostMap { path: setup.map.clone(), bytes, checksums }, table, self.name.to_string()).map_err(|e| failed(&e))?;
        self.local_map = None;
        self.handicap_open = false;
        self.mafarazzo_map = false;
        self.draft = None;
        self.countdown = None;
        self.setup = setup;
        self.host = Some(Box::new(h));
        self.checked.clear();
        self.unchecked = false;
        self.me = HOST_PID;
        self.chat.clear();
        self.chat_first = None;
        self.cursor_clock = std::time::Instant::now();
        self.rebuild = true;
        // Mafarazzo TD's dashboard serves from the lobby on; its game takes it over.
        self.tddash = None;
        let dashboard = draft::has_dashboard(&archive);
        if !self.setup.saved && (dashboard || draft::named_map(summary)) {
            self.draft = Some(Default::default());
        }
        if dashboard {
            match crate::tddash::open_lobby(chain, crate::tddash::DEFAULT_PORT) {
                Ok(url) => {
                    log::info!("Mafarazzo TD dashboard at {url}");
                    self.chat.push(format!("|cffffcc00Level dashboard:|r {url}"));
                    self.tddash = Some(summary.text(&summary.info.name));
                }
                Err(e) => log::warn!("Mafarazzo TD dashboard: port {}: {e}", crate::tddash::DEFAULT_PORT),
            }
        }
        Ok(())
    }

    /// A saved network game's setup: its slot table's slots, its people's kept for them by the names their players' records
    /// hold, its computers as they were; and its people's count.
    fn original_setup(save: &w3_formats::w3z::SaveGame) -> Option<(Setup, u32)> {
        let table = w3_net::SlotTable::read(&mut w3_net::wire::Reader::new(&save.slots)).ok()?;
        let names = save.player_names().unwrap_or_default();
        // (The races the game drew, the table keeping the choice.)
        let races = save.player_races().unwrap_or_default();
        let mut users = 0;
        let slots = table
            .slots
            .iter()
            .map(|t| {
                let human = !t.computer && t.status == w3_net::slot::status::OCCUPIED;
                users += u32::from(human);
                NetSlot {
                    player: t.color,
                    holder: match t.status {
                        w3_net::slot::status::CLOSED => Holder::Closed,
                        _ if t.computer => Holder::Computer(t.ai as i32),
                        _ => Holder::Open,
                    },
                    name: if human { names.get(t.color as usize).cloned().unwrap_or_default() } else { String::new() },
                    race: races.get(t.color as usize).map(|&r| r as usize).filter(|r| (1..=4).contains(r)).unwrap_or_else(|| crate::net::race_index(t.race)),
                    team: t.team as i32,
                    color: t.color as i32,
                    handicap: (100u8.saturating_sub(t.handicap) / 10).min(5) as usize,
                    locked: false,
                }
            })
            .collect();
        Some((Setup { slots, speed: 2, flags: crate::advanced::DEFAULT_FLAGS, saved: true, ..Default::default() }, users))
    }

    /// A save's identifier, as GAMEINFO carries it in place of the map's checksum: its
    /// objects' word (`FUN_6f324930`'s sum, the same in every computer's copy; the
    /// original's join compares it with its own copy's, CSaveGame +0x430), so that the
    /// original's computers and the port's load it together.
    fn save_id(file: &Path) -> Option<u32> {
        Some(w3_game::save::read(file).ok()?.objects_word)
    }

    /// This computer's copy of a saved network game.
    fn saved_copy(file: &Path) -> Option<Vec<u8>> {
        std::fs::read(file).ok().filter(|b| b.starts_with(w3_formats::container::MAGIC))
    }

    /// A saved copy's setup and its people's count.
    fn copy_setup(bytes: &[u8]) -> Option<(Setup, u32, String)> {
        let save = w3_game::save::parse(bytes).ok()?;
        Lan::original_setup(&save).map(|(s, n)| (s, n, save.map.clone()))
    }

    /// Hosts a saved network game (CLocalMultiplayerLoad): its map and speed, its
    /// people's slots kept for them by name, its computers as they were.  Everyone
    /// loads their own copy of the save (each computer saved it).
    pub fn host_saved(&mut self, file: &Path, game: &str, expansion: bool, chain: &w3_mpq::Chain) -> Result<(), &'static str> {
        // (Everyone's own copy loaded alike.)
        let bytes = Lan::saved_copy(file).ok_or("SAVE_ERROR_BAD_SAVE")?;
        let (mut setup, users, map) = Lan::copy_setup(&bytes).ok_or("SAVE_ERROR_BAD_SAVE")?;
        let mine = setup.slots.iter_mut().find(|s| s.holder == Holder::Open && s.name.eq_ignore_ascii_case(&self.name)).ok_or("NETERROR_JOINGAMEFAILED")?;
        mine.holder = Holder::Human(HOST_PID);
        // The save names its map as the game loaded it: a file, or one in the game's
        // folder.
        let map = Some(PathBuf::from(&map)).filter(|p| p.is_file()).unwrap_or_else(|| self.map_path(&map));
        let summary = crate::skirmish::summarize_path(&map).ok_or("NETERROR_MAPFILENOTFOUND")?;
        setup.game = game.to_string();
        setup.map = self.map_name(&map);
        let path = format!("Save\\Multiplayer\\{}", file.file_name().unwrap_or_default().to_string_lossy());
        let id = Lan::save_id(file).ok_or("SAVE_ERROR_BAD_SAVE")?;
        self.host_setup(&map, setup, &summary, expansion, GAME_SAVED, users, Some((path, id)), chain)?;
        self.save = Some(bytes);
        Ok(())
    }

    /// Joins the chosen game.
    pub fn join(&mut self) -> Result<(), &'static str> {
        self.handicap_open = false;
        self.mafarazzo_map = false;
        self.draft = None;
        self.countdown = None;
        self.local_map = None;
        self.table = None;
        let Some((addr, mut game, _)) = self.selected.and_then(|k| self.games().get(k)).cloned() else { return Err("NETERROR_NOGAMESPECIFIED") };
        // A host named with its port is joined there.
        if let Some(d) = self.direct.iter().find(|d| d.1 && d.0.ip() == addr.ip()) {
            game.port = d.0.port();
        }
        // A loaded game is joined with this computer's own copy of its save.
        let saved = game.game_type & GAME_SAVED != 0;
        self.save = None;
        if saved {
            let file = Path::new(&game.stat.map_path.replace('\\', "/")).file_name().map(|f| f.to_owned()).unwrap_or_default();
            let path = crate::data::multiplayer_save_dir().map(|d| d.join(file));
            match path.as_deref().and_then(|p| Some((Lan::save_id(p)?, Lan::saved_copy(p)?))) {
                Some((id, b)) if id == game.stat.map_xoro => self.save = Some(b),
                _ => return Err("NETERROR_DIFFERENTSAVEFILE"),
            }
        }
        let c = Client::join(addr, &game, &self.name, self.port).map_err(|_| "NETERROR_JOINGAMEFAILED")?;
        let (flags, speed) = net::from_settings(game.stat.settings);
        self.setup = Setup { game: game.name.clone(), speed, flags, saved, ..Default::default() };
        self.joined = Some(game);
        self.client = Some(Box::new(c));
        self.host_checked = false;
        self.chat.clear();
        self.chat_first = None;
        self.cursor_clock = std::time::Instant::now();
        Ok(())
    }

    /// Leaves the lobby (a host's closes it).
    pub fn leave(&mut self) {
        self.handicap_open = false;
        self.mafarazzo_map = false;
        self.draft = None;
        if let Some(mut h) = self.host.take() {
            h.close();
        }
        if self.tddash.take().is_some() {
            crate::tddash::close_lobby();
        }
        if let Some(mut c) = self.client.take() {
            c.leave(leave::LOBBY);
        }
        self.countdown = None;
        self.setup = Setup::default();
    }

    /// Everyone in the lobby but this computer.
    fn others(&self) -> Vec<u8> {
        self.people().into_iter().map(|p| p.0).filter(|&pid| pid != self.me).collect()
    }

    /// The lobby's people: their ids and names.
    fn people(&self) -> Vec<(u8, String)> {
        match (&self.host, &self.client) {
            (Some(h), _) => h.players(),
            (_, Some(c)) => c.players.iter().cloned().chain(std::iter::once((self.me, self.name.to_string()))).collect(),
            _ => Vec::new(),
        }
    }

    /// The game's sound labels, once the sound is open.
    pub fn set_sound_labels(&mut self, labels: Vec<String>) {
        self.sound_labels = Some(labels);
    }

    pub fn has_sound_labels(&self) -> bool {
        self.sound_labels.is_some()
    }

    fn labels(&self) -> &[String] {
        self.sound_labels.as_deref().unwrap_or_default()
    }

    /// A chat line's sound plays on this computer: each computer plays it as the line
    /// comes, the sender's as it is said.
    fn chat_sound(&mut self, text: &str) {
        if let Some(s) = crate::chatsound::parse(text, self.labels()) {
            self.chat_sounds.push(s);
        }
    }

    /// Communism mode: the game's human players divide their income evenly
    /// (`w3_game::communism`).  The host's to set, the setup's flag says it, so the game
    /// and its record carry it; the host tells everyone, and each newcomer, as it
    /// changes ("/communism on" or "off", heard from the host alone).
    fn communism(&self) -> bool {
        self.setup.flags & w3_game::communism::COMMUNISM != 0
    }

    fn set_communism(&mut self, on: bool) {
        if on {
            self.setup.flags |= w3_game::communism::COMMUNISM;
        } else {
            self.setup.flags &= !w3_game::communism::COMMUNISM;
        }
        let (flags, speed) = (self.setup.flags, self.setup.speed);
        if let Some(h) = self.host.as_mut() {
            h.info.stat.settings = net::settings(flags, speed);
        } else if let Some(game) = self.joined.as_mut() {
            game.stat.settings = net::settings(flags, speed);
        }
        let text = if on { "Communism mode is on: all income is split evenly." } else { "Communism mode is off: each player keeps their own income." };
        self.chat.push(format!("|cffffcc00{text}|r"));
    }

    /// The host's word on the mode, to the people given.
    fn tell_communism(&mut self, to: &[u8]) {
        let line = format!("/communism {}", if self.communism() { "on" } else { "off" });
        if let Some(h) = self.host.as_mut() {
            h.chat(to, Chat::Lobby(line));
        }
    }

    /// A joined player hears the host's fingerprints: what differs is told here, and
    /// this computer's own go back for the host to judge.
    fn hear_host_check(&mut self, args: &str) {
        self.host_checked = true;
        let differs = self.fingerprint.differences(&Fingerprint::read(args));
        if !differs.is_empty() {
            log::warn!("lan: this game does not match the host's: {}", differs.join(", "));
            self.chat.push(format!("|cffff4040Your game does not match the host's: {}. It would fall out of step, so the host cannot start with you.|r", differs.join(", ")));
        }
        let line = self.fingerprint.line();
        if let Some(c) = self.client.as_mut() {
            c.chat_to(vec![HOST_PID], Chat::Lobby(line));
        }
    }

    /// The host hears a player's.
    fn hear_check(&mut self, pid: u8, args: &str) {
        let differs = self.fingerprint.differences(&Fingerprint::read(args));
        if !differs.is_empty() {
            let name = self.person(pid);
            log::warn!("lan: {name}'s game does not match: {}", differs.join(", "));
            self.chat.push(format!("|cffff4040{name}'s game does not match yours: {}.|r", differs.join(", ")));
        }
        self.checked.retain(|c| c.0 != pid);
        self.checked.push((pid, differs));
    }

    fn person(&self, pid: u8) -> String {
        self.people().into_iter().find(|p| p.0 == pid).map(|p| p.1).unwrap_or_default()
    }

    /// Why the host may not start with the people here: those whose games do not match,
    /// and those who have not said (an older rustcraft3, or the original game).
    fn check_refusal(&self) -> Option<String> {
        if self.unchecked {
            return None;
        }
        let mut lines = Vec::new();
        for pid in self.others() {
            match self.checked.iter().find(|c| c.0 == pid) {
                Some((_, differs)) if differs.is_empty() => {}
                Some((_, differs)) => lines.push(format!("{}'s game does not match: {}.", self.person(pid), differs.join(", "))),
                None => lines.push(format!("{} has not confirmed a matching game (an older version?).", self.person(pid))),
            }
        }
        if lines.is_empty() {
            return None;
        }
        lines.push(format!("Type /{} to start anyway.", gamecheck::IGNORE));
        Some(lines.join("|n"))
    }

    fn say(&mut self, text: &str) {
        if self.drafting() && self.draft_command(text) {
            return;
        }
        // /sounds is this computer's alone; a /play of no sound goes nowhere.
        if let Some(lines) = crate::chatsound::local_reply(text, self.labels()) {
            self.chat.extend(lines);
            return;
        }
        // /ignorecheck: the host starts with players whose games do not match.
        if crate::chatsound::command(text, gamecheck::IGNORE).is_some() {
            self.unchecked = self.is_host();
            let line = if self.unchecked { "|cffffcc00The game can start with players whose games do not match; they may fall out of step.|r" } else { "|cff999999Only the host can do that.|r" };
            self.chat.push(line.to_string());
            // A draft all have accepted has no Start Game to press again.
            if self.unchecked && self.drafting() {
                self.start_draft();
            }
            return;
        }
        // The check's own line is the program's to say.
        if crate::chatsound::command(text, gamecheck::COMMAND).is_some() {
            return;
        }
        // /communism [on|off]: the host's to change, everyone told.
        if let Some(arg) = crate::chatsound::command(text, "communism") {
            if !self.is_host() {
                self.chat.push("|cff999999Only the host can change communism mode.|r".to_string());
                return;
            }
            let on = match arg.to_ascii_lowercase().as_str() {
                "on" => true,
                "off" => false,
                _ => !self.communism(),
            };
            self.set_communism(on);
            let to = self.others();
            self.tell_communism(&to);
            return;
        }
        self.chat_sound(text);
        let line = chat_line(&self.name, text);
        let to = self.others();
        if let Some(h) = self.host.as_mut() {
            h.chat(&to, Chat::Lobby(text.to_string()));
            self.chat.push(line);
        } else if let Some(c) = self.client.as_mut() {
            c.chat(Chat::Lobby(text.to_string()));
            self.chat.push(line);
        }
    }

    /// A lobby notice (NETMESSAGE_PLAYERJOINED, _PLAYERLEFT): each computer says it
    /// when it hears of the player.
    fn notice(&mut self, db: &FrameDb, key: &str, name: &str) {
        self.chat.push(db.string(key).replace("%s", name));
    }

    /// The host's setup goes to everyone as the slot table.
    fn send_setup(&mut self) {
        if let Some(h) = self.host.as_mut() {
            h.slots = self.setup.table(h.slots.seed, Some(&h.slots));
            h.send_slots();
        }
    }

    fn host_update(&mut self, db: &FrameDb) -> Option<Event> {
        let h = self.host.as_mut()?;
        let events = h.poll();
        let mut changed = false;
        let mut messages = Vec::new();
        for e in events {
            match e {
                host::Event::Joined { pid, name } => {
                    self.roster_change(pid, true);
                    if self.drafting() {
                        // A new player doesn't inherit the previous occupant's handicap.
                        let h = self.host.as_mut()?;
                        if let Some(s) = h.slots.slots.iter_mut().find(|s| s.pid == pid && s.handicap != 100) {
                            s.handicap = 100;
                            h.send_slots();
                        }
                    }
                    // A loaded game seats only those who were in it, each in their slot.
                    if self.setup.saved {
                        self.seat_saved(pid, &name);
                    }
                    self.notice(db, "NETMESSAGE_PLAYERJOINED", &name);
                    if self.communism() {
                        self.tell_communism(&[pid]);
                    }
                    self.checked.retain(|c| c.0 != pid);
                    let line = self.fingerprint.line();
                    if let Some(h) = self.host.as_mut() {
                        h.chat(&[pid], Chat::Lobby(line));
                    }
                    changed = true;
                }
                host::Event::Left { pid, .. } => {
                    self.roster_change(pid, false);
                    let kicked = self.kicked.iter().position(|k| k.0 == pid).map(|k| self.kicked.remove(k).1);
                    let name = self.setup.slot_of(pid).map(|s| s.name.clone()).or(kicked).unwrap_or_default();
                    self.notice(db, "NETMESSAGE_PLAYERLEFT", &name);
                    changed = true;
                }
                host::Event::Chat { from, chat: Chat::Lobby(text) } if crate::chatsound::command(&text, gamecheck::COMMAND).is_some() => {
                    self.hear_check(from, crate::chatsound::command(&text, gamecheck::COMMAND).unwrap_or_default());
                }
                host::Event::Chat { from, chat: chat @ Chat::Lobby(_) } => {
                    messages.push((from, chat));
                }
                host::Event::Choice { pid, chat: chat @ Chat::Handicap(_) } if self.drafting() => {
                    messages.push((pid, chat));
                }
                host::Event::Choice { pid, chat } if !self.drafting() => {
                    self.choice(pid, chat);
                    self.send_setup();
                    self.rebuild = true;
                }
                _ => {}
            }
        }
        if changed {
            let h = self.host.as_ref()?;
            let (table, people) = (h.slots.clone(), h.players());
            self.setup.take_table(&table, &people);
            self.send_draft();
            self.rebuild = true;
        }
        // Host::poll has already updated the table for all joins and leaves.
        // Process ballots against that same roster, including late arrivals.
        for (from, chat) in messages {
            if let Chat::Handicap(percent) = chat {
                self.draft_handicap(from, percent);
            } else if let Chat::Lobby(text) = chat && !self.draft_message(from, &text) {
                let name = self.people().into_iter().find(|p| p.0 == from).map(|p| p.1).unwrap_or_default();
                self.chat_sound(&text);
                self.chat.push(chat_line(&name, &text));
            }
        }
        None
    }

    /// A loaded game's joining player takes their own slot (by name), or is turned away.
    fn seat_saved(&mut self, pid: u8, name: &str) {
        let Some(h) = self.host.as_mut() else { return };
        let mine = self.setup.slots.iter().position(|s| s.holder == Holder::Open && s.name.eq_ignore_ascii_case(name));
        let seated = h.slots.slots.iter().position(|s| s.pid == pid);
        match (mine, seated) {
            // Who holds the slots moves; the slots' choices stay.
            (Some(k), Some(at)) if k != at => {
                let (to, from) = (h.slots.slots[k], h.slots.slots[at]);
                let s = &mut h.slots.slots[k];
                (s.pid, s.status, s.download) = (from.pid, from.status, from.download);
                let s = &mut h.slots.slots[at];
                (s.pid, s.status, s.download) = (to.pid, to.status, to.download);
                h.send_slots();
            }
            (Some(_), Some(_)) => {}
            _ => h.drop_player(pid, leave::LOBBY),
        }
    }

    /// A joined player's choice for their own slot, as the host applies it.
    fn choice(&mut self, pid: u8, chat: Chat) {
        let fixed = self.setup.fixed;
        let Some(s) = self.setup.slots.iter_mut().find(|s| s.holder == Holder::Human(pid)) else { return };
        match chat {
            Chat::Team(t) => choose_team(&mut self.setup, Holder::Human(pid), t as i32),
            Chat::Color(c) if !fixed => s.color = (c as i32).min(11),
            Chat::Race(bits) if !fixed => s.race = [0x20u8, 0x01, 0x02, 0x08, 0x04].iter().position(|&r| bits & r != 0).unwrap_or(0),
            Chat::Handicap(h) => s.handicap = (100u8.saturating_sub(h) / 10).min(5) as usize,
            Chat::Slot(k) => take_slot(&mut self.setup, Holder::Human(pid), k as usize),
            _ => {}
        }
    }

    fn client_update(&mut self, db: &FrameDb) -> Option<Event> {
        let c = self.client.as_mut()?;
        let events = c.poll();
        let mut event = None;
        for e in events {
            match e {
                client::Event::Joined { pid } => {
                    self.me = pid;
                    event = Some(Event::Lobby);
                }
                client::Event::Rejected { .. } => {
                    self.client = None;
                    return Some(Event::Joining(Some("NETERROR_JOINGAMEFAILED")));
                }
                client::Event::Slots => {
                    self.table = self.client.as_ref().map(|c| c.slots.clone());
                    self.take_table();
                }
                client::Event::PlayerJoined { name, .. } => self.notice(db, "NETMESSAGE_PLAYERJOINED", &name),
                client::Event::PlayerLeft { pid, .. } => {
                    let name = self.setup.slot_of(pid).map(|s| s.name.clone()).unwrap_or_default();
                    self.notice(db, "NETMESSAGE_PLAYERLEFT", &name);
                }
                client::Event::Chat { from, chat: Chat::Lobby(text) } if crate::chatsound::command(&text, gamecheck::COMMAND).is_some() => {
                    if from == HOST_PID {
                        self.hear_host_check(crate::chatsound::command(&text, gamecheck::COMMAND).unwrap_or_default());
                    }
                }
                // The host's word on communism mode sets it here, told as a notice.
                client::Event::Chat { from: HOST_PID, chat: Chat::Lobby(text) } if crate::chatsound::command(&text, "communism").is_some_and(|a| a == "on" || a == "off") => {
                    let on = crate::chatsound::command(&text, "communism") == Some("on");
                    if on != self.communism() {
                        self.set_communism(on);
                    }
                }
                client::Event::Chat { from, chat: Chat::Lobby(text) } => {
                    if self.draft_message(from, &text) { continue; }
                    let name = self.people().into_iter().find(|p| p.0 == from).map(|p| p.1).unwrap_or_default();
                    self.chat_sound(&text);
                    self.chat.push(chat_line(&name, &text));
                }
                client::Event::MapCheck { path, size, crc32, .. } => {
                    self.setup.map = path.clone();
                    let have = self.find_map(&path, size, crc32);
                    if let Some(c) = self.client.as_mut() {
                        c.map_status(have.is_some());
                    }
                    if let Some(p) = have {
                        self.have_map(p);
                    }
                }
                client::Event::MapDownloaded(bytes) => {
                    // The host's map is kept in Maps\Download.
                    let dir = self.game_dir.join("Maps").join("Download");
                    let file = PathBuf::from(self.setup.map.replace('\\', "/"));
                    let path = dir.join(file.file_name().unwrap_or_default());
                    match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, &bytes)) {
                        Ok(()) => self.have_map(path),
                        Err(e) => log::warn!("lan: saving the map: {e}"),
                    }
                }
                client::Event::CountdownStart => {
                    self.countdown = Some(0.0);
                    if !self.host_checked {
                        self.chat.push("|cffff4040The host's version does not check that games match: yours may fall out of step.|r".to_string());
                    }
                }
                client::Event::CountdownEnd => {
                    self.countdown = None;
                    return self.client_start();
                }
                client::Event::Closed => {
                    self.client = None;
                    return Some(Event::Joining(None));
                }
                _ => {}
            }
        }
        event
    }

    /// The host's map on this computer, if it is here: at its path, or in Maps\Download,
    /// the same size and checksum.
    fn find_map(&self, name: &str, size: u32, crc32: u32) -> Option<PathBuf> {
        let at = self.map_path(name);
        let download = self.game_dir.join("Maps").join("Download").join(at.file_name()?);
        [at, download].into_iter().find(|p| std::fs::read(p).is_ok_and(|b| b.len() as u32 == size && crc32fast::hash(&b) == crc32))
    }

    /// This computer has the host's map: the setup takes its slots.
    fn have_map(&mut self, path: PathBuf) {
        let saved = self.save.as_ref().and_then(|b| Lan::copy_setup(b));
        if let Some((setup, ..)) = saved {
            self.setup.slots = setup.slots;
        } else if let Some(summary) = crate::skirmish::summarize_path(&path) {
            self.mafarazzo_map = !self.setup.saved && (draft::named_map(&summary) || w3_mpq::Archive::open(&path).is_ok_and(|a| draft::has_dashboard(&a)));
            let base = Lan::map_setup(&summary, self.setup.flags);
            (self.setup.slots, self.setup.fixed, self.setup.forces) = (base.slots, base.fixed, base.forces);
        }
        self.local_map = Some(path);
        self.take_table();
    }

    /// A joined player's setup from the host's slot table, once it has the map.
    fn take_table(&mut self) {
        let (Some(table), false) = (self.table.as_ref(), self.setup.slots.is_empty()) else { return };
        let people = self.people();
        if table.slots.len() == self.setup.slots.len() {
            self.setup.take_table(table, &people);
        }
        self.rebuild = true;
    }

    /// "Game starting in N ..." in the chat with the timer's tick (FUN_6f2fab40).
    fn countdown_line(&mut self, db: &FrameDb, n: u8) {
        self.chat.push(db.string("TIMER_COUNTDOWN").replacen("%d", &n.to_string(), 1));
        self.sounds.push("ChatroomTimerTick".to_string());
    }

    /// The host presses Start Game (FUN_6f2f9ce0): with fewer than two players, fewer
    /// than two who are not observers, or all of them on one team, the message to show
    /// (a string's key, or the text itself), and so with players whose games would fall
    /// out of step (`check_refusal`); otherwise the countdown begins.
    pub fn begin_start(&mut self) -> Option<String> {
        if self.host.is_none() || self.countdown.is_some() || !self.draft_approved() {
            return None;
        }
        let used: Vec<i32> = self.setup.slots.iter().filter(|s| matches!(s.holder, Holder::Human(_) | Holder::Computer(_))).map(|s| s.team).collect();
        let playing: Vec<i32> = used.iter().copied().filter(|&t| t != OBSERVERS).collect();
        if used.len() == 1 {
            return Some("NEED_MORE_THAN_ONE".into());
        }
        if playing.len() < 2 {
            return Some("NEED_AT_LEAST_TWO".into());
        }
        if playing.iter().all(|&t| t == playing[0]) {
            return Some("NEED_MORE_TEAMS".into());
        }
        if let Some(refusal) = self.check_refusal() {
            return Some(refusal);
        }
        if self.drafting() {
            // Freeze admission once everyone has accepted this roster.
            for s in &mut self.setup.slots {
                if s.holder == Holder::Open {
                    s.holder = Holder::Closed;
                }
            }
            self.send_setup();
        }
        if let Some(h) = self.host.as_mut() {
            h.start_countdown();
        }
        self.countdown = Some(0.0);
        None
    }

    /// The countdown: each second "Game starting in" five down to one; six seconds
    /// after Start Game the host starts the game (FUN_6f2fab40, timer 1.0), and the
    /// players when it says so.
    pub fn tick_countdown(&mut self, db: &FrameDb, dt: f32) -> Option<Event> {
        let t0 = self.countdown?;
        let t1 = t0 + dt;
        self.countdown = Some(t1);
        for s in (t0.floor() as i32 + 1)..=(t1.floor() as i32) {
            let left = 6 - s;
            if left <= 0 {
                if self.host.is_some() {
                    self.countdown = None;
                    return self.start();
                }
                break;
            }
            self.countdown_line(db, left as u8);
        }
        None
    }

    /// Whether the start's countdown is running.
    pub fn counting_down(&self) -> bool {
        self.countdown.is_some()
    }

    /// A hosted game's name: GAMENAME with the player's name, in 31 bytes
    /// (CLocalMultiplayerCreate and CLocalMultiplayerLoad, FUN_6f2ea760).
    pub fn game_name(&self, db: &FrameDb) -> String {
        let mut s = db.string("GAMENAME").replacen("%s", &self.name, 1);
        while s.len() > 31 {
            s.pop();
        }
        s
    }

    /// The game's setup as its replay's record copies it and its saves carry it: the
    /// type and description offered (a joined game's as its host offered it) and the
    /// slot table as the game began.
    fn record(game_type: u32, stat: Vec<u8>, table: &w3_net::slot::SlotTable) -> w3_game::replay::NetRecord {
        let slots = table.slots.iter().map(|s| w3_game::replay::NetRecordSlot { pid: s.pid, download: s.download, status: s.status, computer: s.computer, team: s.team, color: s.color, race: s.race, ai: s.ai, handicap: s.handicap }).collect();
        w3_game::replay::NetRecord { game_type, layout: table.layout, slots, stat, start_spots: table.player_slots }
    }

    /// Each person's id and player.
    fn players(&self) -> Vec<(u8, u8)> {
        self.setup
            .slots
            .iter()
            .filter_map(|s| match s.holder {
                Holder::Human(pid) => Some((pid, s.player)),
                _ => None,
            })
            .collect()
    }

    /// Mafarazzo TD's dashboard, while the lobby serves it: the lobby as it stands, or
    /// its game loading.
    fn publish_tddash(&self, loading: bool) {
        let Some(map) = self.tddash.clone() else { return };
        let players = self.setup.slots.iter().filter(|s| matches!(s.holder, Holder::Human(_))).map(|s| (s.name.clone(), s.color)).collect();
        let countdown = self.countdown.map(|t| (6.0 - t).ceil().max(1.0) as u32);
        crate::tddash::lobby_update(&crate::tddash::LobbyState { map, players, countdown, loading });
    }

    /// The host starts the game.
    pub fn start(&mut self) -> Option<Event> {
        // The dashboard's server stays, for the game to take over.
        if self.host.is_some() {
            self.publish_tddash(true);
            self.tddash = None;
        }
        let mut h = self.host.take()?;
        h.end_countdown();
        let seed = h.slots.seed;
        let record = Lan::record(h.info.game_type, h.info.stat.to_bytes(), &h.slots);
        let role = net::Role { link: net::Link::Host(h), players: self.players(), seed, game: self.setup.game.clone(), record };
        if self.setup.saved {
            let me = self.setup.slot_of(HOST_PID).map_or(0, |s| s.player);
            let (map, lobby) = self.start_setup();
            return Some(Event::StartSaved(map, self.save.take().unwrap_or_default(), lobby, role, self.setup.speed, me));
        }
        let (map, lobby) = self.start_setup();
        Some(Event::Start(map, lobby, role, self.setup.speed, self.setup.flags))
    }

    /// A joined player's game begins (the host's countdown is over).
    fn client_start(&mut self) -> Option<Event> {
        let c = self.client.take()?;
        let seed = c.slots.seed;
        let joined = self.joined.as_ref();
        let record = Lan::record(joined.map_or(GAME_CUSTOM, |g| g.game_type), joined.map(|g| g.stat.to_bytes()).unwrap_or_default(), &c.slots);
        let role = net::Role { link: net::Link::Client(c), players: self.players(), seed, game: self.setup.game.clone(), record };
        if self.setup.saved {
            let me = self.setup.slot_of(self.me).map_or(0, |s| s.player);
            let (map, lobby) = self.start_setup();
            return Some(Event::StartSaved(map, self.save.take().unwrap_or_default(), lobby, role, self.setup.speed, me));
        }
        let (map, lobby) = self.start_setup();
        Some(Event::Start(map, lobby, role, self.setup.speed, self.setup.flags))
    }

    /// The setup as this computer plays it: its own slot local, other people remote,
    /// and those on the Observers team observers.
    fn start_setup(&self) -> (PathBuf, Vec<w3_game::LobbySlot>) {
        let lobby = self
            .setup
            .slots
            .iter()
            .map(|s| w3_game::LobbySlot {
                player: s.player,
                fill: match s.holder {
                    Holder::Human(id) if s.team == OBSERVERS => w3_game::SlotFill::Observer(id == self.me),
                    Holder::Human(id) if id == self.me => w3_game::SlotFill::Local,
                    Holder::Human(_) => w3_game::SlotFill::Remote,
                    Holder::Computer(_) => w3_game::SlotFill::Computer,
                    Holder::Open | Holder::Closed => w3_game::SlotFill::Empty,
                },
                name: matches!(s.holder, Holder::Human(_)).then(|| s.name.clone()),
                race: (s.race > 0).then_some(s.race as i32),
                team: s.team,
                color: s.color,
                handicap: 100.0 - 10.0 * s.handicap as f32,
                difficulty: match s.holder {
                    Holder::Computer(d) => d,
                    _ => 1,
                },
            })
            .collect();
        (self.map(), lobby)
    }

    pub fn is_host(&self) -> bool {
        self.host.is_some()
    }

    pub fn map(&self) -> PathBuf {
        self.local_map.clone().unwrap_or_else(|| self.map_path(&self.setup.map))
    }

    /// The lobby: a PlayerSlot row per slot in TeamSetup, the host's to change, each
    /// person's own choices theirs; the chat; Start for the host.
    pub fn attach_lobby(&self, tree: &mut FrameTree, db: &FrameDb) {
        if let (Some(parent), true) = (tree.get("TeamSetupContainer"), db.templates.contains_key("TeamSetup")) {
            if let Some(i) = tree.create(db, "TeamSetup", parent) {
                tree.frames[i].all_points = true;
            }
        }
        let Some(team_setup) = tree.get("TeamSetup") else { return };
        let width = tree.get("TeamSetupContainer").and_then(|i| tree.frames[i].width);
        let host = self.is_host();
        let forces = &self.setup.forces;
        // With custom forces each force's slots come under its name (measured under
        // Wine: a 0.01 heading, 0.004 between forces).
        let mut y = 0.0;
        let mut heading = None;
        // The slots are the map's players in order; with custom forces their rows are
        // in force order.
        let mut order: Vec<usize> = (0..self.setup.slots.len()).collect();
        if !forces.is_empty() {
            order.sort_by_key(|&k| self.setup.slots[k].team);
        }
        for k in order {
            let s = &self.setup.slots[k];
            if !forces.is_empty() && s.team != OBSERVERS && heading != Some(s.team) {
                if heading.is_some() {
                    y += 0.004;
                }
                heading = Some(s.team);
                let scope = format!("#f{}", s.team);
                if tree.create_scoped(db, "StandardSmallTextTemplate", team_setup, &scope).is_some() {
                    let label = format!("StandardSmallTextTemplate{scope}");
                    tree.set_point(&label, P::TopLeft, "TeamSetup", P::TopLeft, 0.0, -y);
                    tree.set_size(&label, width, Some(0.01));
                    tree.set_text(&label, forces.get(s.team as usize).map_or("", |f| f.as_str()));
                }
                y += 0.01;
            }
            let scope = format!("#{k}");
            if tree.create_scoped(db, "PlayerSlot", team_setup, &scope).is_none() {
                continue;
            }
            let row = format!("PlayerSlot{scope}");
            tree.set_point(&row, P::TopLeft, "TeamSetup", P::TopLeft, 0.0, -y);
            y += 0.025;
            tree.set_size(&row, width, None);
            let name_menu = format!("NameMenu{scope}");
            let observer = s.team == OBSERVERS;
            match s.holder {
                // The host may make another person's slot open, closed, or a computer,
                // turning them out (`FUN_6f2a40d0`).
                Holder::Human(pid) if host && pid != HOST_PID && !self.setup.saved && !s.locked => {
                    let keys: &[&str] = if observer { &["OPEN", "CLOSED"] } else { &["OPEN", "CLOSED", "COMPUTER_NEWBIE", "COMPUTER_NORMAL", "COMPUTER_INSANE"] };
                    let items = std::iter::once(s.name.clone()).chain(keys.iter().map(|k| db.string(k))).collect();
                    tree.set_items(&name_menu, items, 0);
                    tree.set_enabled(&name_menu, true);
                }
                Holder::Human(_) => {
                    tree.set_items(&name_menu, vec![s.name.clone()], 0);
                    tree.set_enabled(&name_menu, false);
                }
                // A loaded game's slot waits for its player, by name.
                Holder::Open if self.setup.saved && !s.name.is_empty() => {
                    tree.set_items(&name_menu, vec![s.name.clone()], 0);
                    tree.set_enabled(&name_menu, false);
                }
                h => {
                    // An observer's slot is open or closed, never a computer's.
                    let keys: &[&str] = if observer { &["OPEN", "CLOSED"] } else { &["OPEN", "CLOSED", "COMPUTER_NEWBIE", "COMPUTER_NORMAL", "COMPUTER_INSANE"] };
                    let mut items: Vec<String> = keys.iter().map(|k| db.string(k)).collect();
                    let sel = match h {
                        Holder::Closed => 1,
                        Holder::Computer(d) => 2 + d.clamp(0, 2) as usize,
                        _ => 0,
                    };
                    // An open slot can be taken: a joined player's with a click, the host's
                    // by choosing their own name, after the menu's other entries.
                    let me = self.setup.slots.iter().find(|o| o.holder == Holder::Human(self.me) && !o.locked);
                    let take = h == Holder::Open && !self.setup.saved && !s.locked && me.is_some();
                    if let (true, true, Some(me)) = (host, take, me) {
                        items.push(me.name.clone());
                    }
                    tree.set_items(&name_menu, items, sel);
                    tree.set_enabled(&name_menu, (host || take) && !self.setup.saved && !s.locked);
                    tree.set_press_only(&name_menu, !host && take);
                }
            }
            tree.set_selected(&format!("RaceMenu{scope}"), s.race);
            tree.set_selected(&format!("HandicapMenu{scope}"), s.handicap);
            // An observer's team is OBSERVER (REFEREE with referees), FUN_6f2bade0.
            let team = if observer {
                db.string(if self.setup.flags & 0x400000 != 0 { "REFEREE" } else { "OBSERVER" })
            } else {
                db.string("TEAM_FORMAT").replace("%d", &(s.team + 1).to_string())
            };
            tree.set_text(&format!("TeamButtonTitle{scope}"), &team);
            // The team button opens the list of teams, "TEAM %u", then the Observers
            // (FUN_6f2bc6e0); with custom forces a team is a force.
            let teams_n = if forces.is_empty() { self.setup.slots.iter().filter(|s| s.team != OBSERVERS).count() } else { forces.len() };
            let mut teams: Vec<String> = (1..=teams_n).map(|t| format!("{} {t}", db.string("TEAM"))).collect();
            if self.setup.slots.iter().any(|s| s.team == OBSERVERS) && matches!(s.holder, Holder::Human(_)) {
                teams.push(db.string(if self.setup.flags & 0x400000 != 0 { "REFEREE" } else { "OBSERVER" }));
            }
            let at = if observer { teams.len() - 1 } else { s.team.max(0) as usize };
            tree.set_pulldown(&format!("TeamButton{scope}"), &format!("RacePopupMenuMenu{scope}"), teams, at);
            // The color button opens the player colors' swatches.
            let swatches = (0..12).map(|c| format!("ReplaceableTextures\\TeamColor\\TeamColor{c:02}.blp")).collect();
            tree.set_pulldown_images(&format!("ColorButton{scope}"), &format!("RacePopupMenuMenu{scope}"), swatches, s.color.clamp(0, 11) as usize);
            // Fixed player settings show even an open slot's race, team, and color.
            let open = matches!(s.holder, Holder::Open | Holder::Closed) && !(self.setup.saved && !s.name.is_empty()) && !(self.setup.fixed && !observer);
            // A loaded game's slots are as they were saved, and a locked computer as the
            // map sets it.
            let mine = !self.setup.saved && !s.locked && (s.holder == Holder::Human(self.me) || (host && matches!(s.holder, Holder::Computer(_))));
            for f in ["RaceMenu", "TeamButton", "ColorButton", "HandicapMenu"] {
                tree.set_visible(&format!("{f}{scope}"), !open && (f == "TeamButton" || !observer));
                let fixed = self.setup.fixed && matches!(f, "RaceMenu" | "ColorButton");
                tree.set_enabled(&format!("{f}{scope}"), mine && !fixed);
                // A disabled team or color button shows no arrow (seen under Wine).
                if matches!(f, "TeamButton" | "ColorButton") {
                    tree.set_visible(&format!("{f}Arrow{scope}"), mine && !fixed);
                }
            }
        }
        tree.set_text("GameNameValue", &self.setup.game);
        tree.place_text_area_scroll_bars();
        tree.set_visible("StartGameBackdrop", host);
        crate::advanced::display(tree, db, self.setup.flags);
        self.sync_chat(tree, db);
    }

    /// The chat: its newest lines, and its scroll bar at its end, unless scrolled back,
    /// when a new line leaves the lines shown where they are (CTextArea's FUN_6f109ee0;
    /// provisional for CGameChatroom: not captured).
    pub fn sync_chat(&self, tree: &mut FrameTree, db: &FrameDb) {
        if self.map_lobby() { return; }
        tree.set_text("ChatTextArea", &self.chat.join("\n"));
        let past = tree.text_area_past(db, "ChatTextArea");
        tree.set_selected("ChatTextArea", self.chat_first.map_or(past, |k| k.min(past)));
        tree.sync_text_area_bars(db);
    }

    /// The pointer scrolled the chat: the lines it shows stay, or follow the newest once
    /// back at its end (its scroll bar's range runs to the lines past its first page).
    pub fn follow_chat(&mut self, tree: &FrameTree) {
        if self.map_lobby() { return; }
        let Some(i) = tree.get("ChatTextArea") else { return };
        let past = tree.get("ChatScrollBar").and_then(|b| tree.frames[b].range).map_or(0, |r| r.1 as usize);
        let first = tree.frames[i].selected;
        self.chat_first = (first < past).then_some(first);
    }

    /// The mouse wheel over the chat scrolls it a line a notch (CTextArea's FUN_6f109d60).
    pub fn wheel(&mut self, tree: &mut FrameTree, x: f32, y: f32, lines: f32) {
        // A touchpad's small movements add up to notches.
        self.wheel_lines += lines;
        let notches = self.wheel_lines.trunc();
        self.wheel_lines -= notches;
        if self.map_lobby() {
            self.scroll_draft(x, y, notches as i32);
            return;
        }
        if notches != 0.0 && tree.wheel_text_area(x, y, notches as i32) {
            self.follow_chat(tree);
        }
    }

    /// A lobby control: the host sets any slot, a joined player their own.
    pub fn button(&mut self, tree: &mut FrameTree, db: &FrameDb, name: &str) {
        let Some((part, k)) = name.split_once('#') else { return };
        let Ok(k) = k.parse::<usize>() else { return };
        // The map's teams: its forces, or one a player slot.
        let n = if self.setup.forces.is_empty() { self.setup.slots.iter().filter(|s| s.team != OBSERVERS).count() } else { self.setup.forces.len() } as i32;
        let fixed = self.setup.fixed;
        let observers = self.setup.slots.iter().any(|s| s.team == OBSERVERS);
        let chosen = tree.get(name).map_or(0, |i| tree.frames[i].selected);
        let me = self.me;
        let host = self.is_host();
        let mut move_to = None;
        let mut choice = Chat::Lobby(String::new());
        let saved = self.setup.saved;
        let Some(s) = self.setup.slots.get_mut(k) else { return };
        let mine = !s.locked && (s.holder == Holder::Human(me) || (host && matches!(s.holder, Holder::Computer(_))));
        let mut kick = None;
        let mut take = None;
        // The entry past an open slot's choices is the host's own name.
        let host_take = if s.team == OBSERVERS { 2 } else { 5 };
        match part {
            "NameMenu" if s.holder == Holder::Open && !saved && !s.locked && (!host || chosen == host_take) => {
                take = Some(k);
                choice = Chat::Slot(k as u8);
            }
            "NameMenu" if host && !saved && !s.locked && !matches!(s.holder, Holder::Human(_)) => {
                s.holder = match chosen {
                    0 => Holder::Open,
                    1 => Holder::Closed,
                    d => Holder::Computer(d as i32 - 2),
                };
            }
            // Another person's slot made open, closed, or a computer (its menu's first
            // entry is their name): they are turned out with 0x0D (`FUN_6f2a40d0`).
            "NameMenu" if host && !saved && !s.locked && matches!(s.holder, Holder::Human(pid) if pid != HOST_PID) && chosen > 0 => {
                if let Holder::Human(pid) = s.holder {
                    kick = Some((pid, std::mem::take(&mut s.name)));
                }
                s.holder = match chosen {
                    1 => Holder::Open,
                    2 => Holder::Closed,
                    d => Holder::Computer(d as i32 - 3),
                };
            }
            "RaceMenu" if mine && !fixed => {
                s.race = chosen;
                choice = Chat::Race([0x20, 0x01, 0x02, 0x08, 0x04][chosen.min(4)]);
            }
            "HandicapMenu" if mine => {
                s.handicap = chosen;
                choice = Chat::Handicap(100 - 10 * chosen.min(5) as u8);
            }
            // The team list runs through the map's teams, then the Observers; a joined
            // player's choice is the host's to make.
            "TeamButton" if mine => {
                // The list's last entry past the map's teams is the Observers.
                let next = if chosen as i32 >= n && observers && matches!(s.holder, Holder::Human(_)) { OBSERVERS } else { (chosen as i32).min(n - 1).max(0) };
                if host {
                    move_to = Some((s.holder, next));
                }
                choice = Chat::Team(next as u8);
            }
            "ColorButton" if mine && !fixed => {
                s.color = chosen.min(11) as i32;
                choice = Chat::Color(s.color as u8);
            }
            _ => return,
        }
        if let Some((holder, team)) = move_to {
            choose_team(&mut self.setup, holder, team);
        }
        // A joined player's request is the host's to grant.
        if let (Some(to), true) = (take, host) {
            take_slot(&mut self.setup, Holder::Human(me), to);
        }
        if let (Some((pid, name)), Some(h)) = (kick, self.host.as_mut()) {
            h.kick(pid, leave::LOBBY);
            self.kicked.push((pid, name));
        }
        if host {
            self.send_setup();
        } else if let Some(c) = self.client.as_mut() {
            c.chat(choice);
        }
        self.rebuild = true;
        let _ = db;
    }

    /// The game list's rows, and the edit boxes' text.
    pub fn draws(&mut self, tree: &FrameTree, db: &FrameDb, out: &mut Vec<Draw>) {
        let font = db.decorate("MasterFont");
        if let Some(c) = tree.get("GameListContainer").and_then(|i| tree.frames[i].rect) {
            let inner = Rect { x0: c.x0 + 0.006, x1: c.x1 - 0.006, y0: c.y0, y1: c.y1 - 0.004 };
            self.list = Some(inner);
            for (k, (_, ad, _)) in self.games().iter().enumerate().take((inner.h() / ROW) as usize) {
                let y1 = inner.y1 - k as f32 * ROW;
                let row = Rect { x0: inner.x0, x1: inner.x1, y0: y1 - ROW, y1 };
                let chosen = self.selected == Some(k);
                if chosen {
                    out.push(Draw::Image { texture: String::new(), rect: row, uv: [0.0, 0.0, 1.0, 1.0], color: [0.0, 0.0, 0.8, 0.8], blend: w3_ui::Blend::Alpha, rotated: false });
                }
                let color = if chosen { [1.0, 0.8, 0.0, 1.0] } else { [1.0; 4] };
                // The name, then in gold how many of the slots are taken (as 1.27b counts
                // them: the slots less those open to people).
                let taken = (ad.slots_total + ad.players).saturating_sub(ad.player_slots);
                let text = format!("{} |cffFCD312({taken}/{})|r", ad.name, ad.slots_total);
                out.push(Draw::Text { font: font.clone(), size: 0.012, rect: Rect { x0: row.x0 + 0.004, ..row }, text, color, justify_h: Justify::Start, justify_v: Justify::Middle, shadow: None });
            }
        }
        crate::skirmish::color_draws(tree, self.setup.slots.iter().map(|s| s.color), out);
        // Edit boxes without a text frame of their own: their text in MasterFont, inside
        // EditBorderSize, with the cursor (CEditBox's +0x258, FUN_6f101ff0; see
        // FrameDb::caret_draw) shown and hidden in turn each 0.5 s from the box's focus
        // (FUN_6f103940), the typing leaving its rhythm alone.
        let cursor = self.cursor_clock.elapsed().as_secs_f32() % 1.0 < 0.5;
        for (frame, line, size) in [("PlayerNameEditBox", &self.name, NAME_SIZE), ("ChatEditBox", &self.line, CHAT_SIZE)] {
            let Some(rect) = Self::edit_rect(tree, frame) else { continue };
            out.push(Draw::Text { font: font.clone(), size, rect, text: line.to_string(), color: [1.0; 4], justify_h: Justify::Start, justify_v: Justify::Middle, shadow: None });
            if cursor {
                out.push(db.caret_draw(&font, size, rect, line, line.caret(), [1.0; 4], None));
            }
        }
    }
}

/// A lobby chat line: the name and its colon in gold, then the text in white
/// ("|CFFFED312%s:|R %s", as CGameChatroom shows the player's own line, FUN_6f2f9b50;
/// another player's line likewise, provisional: not captured).
fn chat_line(name: &str, text: &str) -> String {
    format!("|CFFFED312{name}:|R {text}")
}

/// The speed's GlobalStrings name.
pub fn speed_key(speed: u8) -> &'static str {
    match speed {
        0 => "SLOW",
        1 => "NORMAL",
        _ => "FAST",
    }
}

/// The Observers team's number (CPlayerSlot's team list: the map's teams, then 12).
pub const OBSERVERS: i32 = 12;

/// A team chosen for the slot `holder` holds: moving to the Observers team takes the
/// first open observer's slot, and leaving it the first open player's slot, the old
/// slot left open; otherwise the slot's team changes.  With custom forces a slot's team
/// is its force, so another team means the first open slot of that force.
fn choose_team(setup: &mut net::Setup, holder: Holder, team: i32) {
    let Some(k) = setup.slots.iter().position(|s| s.holder == holder) else { return };
    let observer = setup.slots[k].team == OBSERVERS;
    let forces = !setup.forces.is_empty();
    if setup.slots[k].team == team || (!forces && (team == OBSERVERS) == observer) {
        if !observer {
            setup.slots[k].team = team;
        }
        return;
    }
    let to = setup.slots.iter().position(|s| s.holder == Holder::Open && if forces { s.team == team } else { (s.team == OBSERVERS) == (team == OBSERVERS) });
    if let Some(to) = to {
        move_to(setup, k, to);
    }
}

/// A person takes an open slot they chose, keeping their race (unless the map fixes it)
/// and handicap; the slot keeps its team and color.  A loaded game's slots and a locked
/// slot stay as they are.
fn take_slot(setup: &mut net::Setup, holder: Holder, to: usize) {
    let Some(k) = setup.slots.iter().position(|s| s.holder == holder) else { return };
    if setup.saved || setup.slots.get(to).is_none_or(|s| s.holder != Holder::Open || s.locked) || setup.slots[k].locked {
        return;
    }
    move_to(setup, k, to);
}

/// Moves slot `k`'s person to the open slot `to`, leaving `k` open.
fn move_to(setup: &mut net::Setup, k: usize, to: usize) {
    let old = setup.slots[k].clone();
    let slot = &mut setup.slots[to];
    slot.holder = old.holder;
    slot.name = old.name;
    // Fixed player settings keep the new slot's race.
    if !setup.fixed {
        slot.race = old.race;
    }
    slot.handicap = old.handicap;
    let old_slot = &mut setup.slots[k];
    old_slot.holder = Holder::Open;
    old_slot.name.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_direct_host_is_at_the_game_port_unless_it_names_one() {
        assert_eq!(resolve("127.0.0.1", 6112), Some((SocketAddr::from(([127, 0, 0, 1], 6112)), false)));
        assert_eq!(resolve("localhost:7000", 6112), Some((SocketAddr::from(([127, 0, 0, 1], 7000)), true)));
        assert_eq!(resolve("127.0.0.1:port", 6112), None);
    }

    fn slot(player: u8, holder: Holder, team: i32) -> NetSlot {
        NetSlot { player, holder, name: if let Holder::Human(_) = holder { format!("p{player}") } else { String::new() }, race: 1, team, color: player as i32, handicap: 0, locked: false }
    }

    #[test]
    fn the_lobby_answers_sounds_itself_and_says_a_sound() {
        let mut lan = Lan::new(Path::new("."), "me".into(), Fingerprint::default());
        lan.set_sound_labels(vec!["Footman".into()]);
        // /sounds is said to no one; a /play of no sound neither.
        lan.say("/sounds foot");
        lan.say("/play nothing");
        assert!(lan.chat_sounds.is_empty());
        assert!(lan.chat.iter().any(|l| l.contains("Footman")) && lan.chat.iter().any(|l| l.contains("No sound is named")));
        lan.say("/wilhelm");
        assert_eq!(lan.chat_sounds, vec![crate::chatsound::ChatSound::File("wilhelm", crate::chatsound::WILHELM_SOUND)]);
    }

    /// A lobby over the loopback: a host playing with `ours` and a player with `theirs`,
    /// or one whose version answers no check, once the player has joined and all is said.
    pub(super) fn lobby(ours: Fingerprint, theirs: Option<Fingerprint>) -> (Lan, Lan) {
        use w3_net::packet;
        let dir = std::env::temp_dir().join(format!("rustcraft3-lobby-{}", std::process::id()));
        let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
        let mut setup = net::Setup { slots: vec![slot(0, Holder::Human(HOST_PID), 0), slot(1, Holder::Open, 1)], ..Default::default() };
        setup.slots[0].name = "Host".into();
        let stat = GameStat { settings: 0, map_width: 64, map_height: 64, map_xoro: 0, map_path: "Maps\\Test.w3m".into(), host: "Host".into(), map_sha1: [0; 20] };
        let info = GameInfo { product: packet::TFT, version: packet::VERSION, host_counter: 1, entry_key: 0, name: "test".into(), stat, slots_total: 2, game_type: 1, players: 1, player_slots: 2, uptime: 0, port };
        let map = HostMap { path: "Maps\\Test.w3m".into(), bytes: vec![0; 8], checksums: w3_net::map::Checksums::compute(&[0; 8], &[], &[], |_| None) };
        let h = Host::new(port, info.clone(), map, setup.table(0, None), "Host".into()).unwrap();
        let mut host = Lan::new(&dir, "Host".into(), ours);
        (host.me, host.setup, host.host) = (HOST_PID, setup, Some(Box::new(h)));
        let answers = theirs.is_some();
        let mut player = Lan::new(&dir, "Player".into(), theirs.unwrap_or_default());
        let mut c = Client::join(SocketAddr::from(([127, 0, 0, 1], port)), &info, "Player", 0).unwrap();
        let (db, mut tree) = (FrameDb::default(), FrameTree::new(4.0 / 3.0));
        if answers {
            player.client = Some(Box::new(c));
            let since = Instant::now();
            while host.checked.is_empty() && since.elapsed() < Duration::from_secs(5) {
                host.update(&mut tree, &db);
                player.update(&mut tree, &db);
                std::thread::sleep(Duration::from_millis(5));
            }
        } else {
            let since = Instant::now();
            while host.others().is_empty() && since.elapsed() < Duration::from_secs(5) {
                host.update(&mut tree, &db);
                c.poll();
                std::thread::sleep(Duration::from_millis(5));
            }
            player.client = Some(Box::new(c));
        }
        assert_eq!(host.others().len(), 1, "the player joined");
        (host, player)
    }

    #[test]
    fn a_lobby_of_matching_games_starts() {
        let print = Fingerprint { program: "aa".into(), build: "one".into(), ..Default::default() };
        let (mut host, mut player) = lobby(print.clone(), Some(Fingerprint { build: "two".into(), ..print }));
        assert!(player.host_checked);
        for l in host.chat.iter().chain(&player.chat) {
            assert!(!l.contains("match") && !l.contains(gamecheck::COMMAND), "{l}");
        }
        assert_eq!(host.begin_start(), None);
        assert!(host.counting_down());
        // No one comes in unchecked as the countdown runs.
        host.setup.slots.push(slot(2, Holder::Open, 2));
        host.send_setup();
        let h = host.host.as_mut().unwrap();
        let (info, port) = (h.info.clone(), h.port());
        let mut late = Client::join(SocketAddr::from(([127, 0, 0, 1], port)), &info, "Late", 0).unwrap();
        let since = Instant::now();
        let mut refused = false;
        while !refused && since.elapsed() < Duration::from_secs(5) {
            h.poll();
            refused = late.poll().iter().any(|e| matches!(e, client::Event::Rejected { .. }));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(refused);
        // The hosts go first, so that no one waits on an answer to leaving.
        drop(host);
        player.client = None;
    }

    #[test]
    fn a_lobby_with_another_games_files_warns_both_and_does_not_start() {
        let print = Fingerprint { program: "aa".into(), tables: 1, ..Default::default() };
        let (mut host, player) = lobby(print.clone(), Some(Fingerprint { tables: 2, ..print }));
        assert!(player.chat.iter().any(|l| l.contains("does not match the host's: game data")), "{:?}", player.chat);
        assert!(host.chat.iter().any(|l| l.contains("Player's game does not match yours: game data")), "{:?}", host.chat);
        assert!(host.begin_start().unwrap().contains("Player's game does not match: game data"));
        assert!(!host.counting_down());
        // The host may start all the same.
        host.say("/ignorecheck");
        assert_eq!(host.begin_start(), None);
        drop(host);
    }

    #[test]
    fn a_lobby_does_not_start_with_a_player_who_answers_no_check() {
        let (mut host, player) = lobby(Fingerprint::default(), None);
        assert!(host.begin_start().unwrap().contains("Player has not confirmed a matching game"));
        drop(host);
        drop(player);
    }

    #[test]
    fn a_player_takes_the_open_slot_they_chose() {
        let mut setup = net::Setup { slots: vec![slot(0, Holder::Human(0), 0), slot(1, Holder::Human(5), 1), slot(2, Holder::Open, 2), slot(3, Holder::Open, 3)], ..Default::default() };
        setup.slots[1].handicap = 2;
        take_slot(&mut setup, Holder::Human(5), 3);
        assert_eq!(setup.slots[1].holder, Holder::Open);
        assert!(setup.slots[1].name.is_empty());
        assert_eq!((setup.slots[3].holder, setup.slots[3].name.as_str(), setup.slots[3].handicap), (Holder::Human(5), "p1", 2));
        // The slot keeps its own team and color.
        assert_eq!((setup.slots[3].team, setup.slots[3].color), (3, 3));
        // A slot someone holds, or a locked one, is not taken.
        take_slot(&mut setup, Holder::Human(5), 0);
        assert_eq!(setup.slots[0].holder, Holder::Human(0));
        setup.slots[2].locked = true;
        take_slot(&mut setup, Holder::Human(5), 2);
        assert_eq!(setup.slots[3].holder, Holder::Human(5));
        // Nor any of a loaded game's.
        setup.saved = true;
        take_slot(&mut setup, Holder::Human(5), 1);
        assert_eq!(setup.slots[3].holder, Holder::Human(5));
    }

    #[test]
    fn a_player_moves_to_the_observers_and_back() {
        let mut setup = net::Setup { slots: vec![slot(0, Holder::Human(0), 0), slot(1, Holder::Human(5), 1), slot(2, Holder::Open, OBSERVERS), slot(3, Holder::Open, OBSERVERS)], ..Default::default() };
        choose_team(&mut setup, Holder::Human(5), OBSERVERS);
        assert_eq!(setup.slots[1].holder, Holder::Open);
        assert_eq!(setup.slots[2].holder, Holder::Human(5));
        assert_eq!(setup.slots[2].name, "p1");
        // Back to the first open player's slot.
        choose_team(&mut setup, Holder::Human(5), 0);
        assert_eq!(setup.slots[1].holder, Holder::Human(5));
        assert_eq!(setup.slots[2].holder, Holder::Open);
        // A team change among the map's teams stays in the slot.
        choose_team(&mut setup, Holder::Human(0), 1);
        assert_eq!(setup.slots[0].team, 1);
    }

    #[test]
    fn with_custom_forces_a_team_change_takes_an_open_slot_of_that_force() {
        let mut setup = net::Setup {
            slots: vec![slot(0, Holder::Human(0), 0), slot(1, Holder::Open, 0), slot(2, Holder::Open, 1), slot(3, Holder::Computer(1), 1)],
            fixed: true,
            forces: vec!["A".into(), "B".into()],
            ..Default::default()
        };
        setup.slots[2].race = 3;
        choose_team(&mut setup, Holder::Human(0), 1);
        assert_eq!(setup.slots[0].holder, Holder::Open);
        assert_eq!(setup.slots[2].holder, Holder::Human(0));
        assert_eq!(setup.slots[2].team, 1);
        // The map fixes the race.
        assert_eq!(setup.slots[2].race, 3);
        // No open slot in the force: nothing changes.
        setup.slots[0].holder = Holder::Closed;
        setup.slots[1].holder = Holder::Closed;
        choose_team(&mut setup, Holder::Human(0), 0);
        assert_eq!(setup.slots[2].holder, Holder::Human(0));
        assert_eq!(setup.slots[2].team, 1);
    }
}
