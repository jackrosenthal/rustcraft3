//! The Custom Game screen (CSkirmish): browsing the Maps folder, the selected map's
//! information, and the player slots.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use w3_formats::map::MapInfo;
use w3_ui::{Draw, FrameDb, FrameTree, Justify, Rect};

/// One row of the map list.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub kind: EntryKind,
    /// Player slots of a map, shown on its icon.
    pub players: usize,
    /// A melee map (w3i flag 4), shown with the melee icon rather than the custom one.
    pub melee: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Up,
    Folder,
    Map,
    /// A saved game (the Load Saved Game screen).
    Save,
    /// A custom campaign (the Custom Campaign screen).
    Campaign,
    /// A replay (the View Replay screen).
    Replay,
}

/// The keys a list takes (game.dll's key codes 0x205, 0x207, 0x20c, 0x20d with Space,
/// 0x20a, 0x20b; Backspace and Left, Right, and Enter).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Back,
    Open,
    Enter,
}

/// What the Custom Campaign screen shows about the selected campaign.
#[derive(Clone, Debug, Default)]
pub struct CampaignSummary {
    pub info: w3_formats::campaign::CampaignInfo,
    pub strings: HashMap<u32, String>,
}

impl CampaignSummary {
    pub fn read(path: &Path) -> Option<CampaignSummary> {
        let ar = w3_mpq::Archive::open(path).ok()?;
        let info = w3_formats::campaign::CampaignInfo::parse(&ar.read("war3campaign.w3f").ok()?).ok()?;
        let strings = ar.read("war3campaign.wts").ok().map(|b| w3_formats::map::parse_wts(&String::from_utf8_lossy(&b))).unwrap_or_default();
        Some(CampaignSummary { info, strings })
    }

    pub fn text(&self, s: &str) -> String {
        match s.strip_prefix("TRIGSTR_").and_then(|n| n.parse::<u32>().ok()) {
            Some(n) => self.strings.get(&n).cloned().unwrap_or_default(),
            None => s.to_string(),
        }
    }
}

/// Who plays a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Controller {
    Local,
    Open,
    Closed,
    /// AI_DIFFICULTY_NEWBIE (0), _NORMAL (1), or _INSANE (2).
    Computer(i32),
}

/// One row of the team setup.
#[derive(Clone, Debug)]
pub struct SlotChoice {
    pub player: u8,
    pub controller: Controller,
    /// Index into RaceMenu: random, human, orc, undead, night elf.
    pub race: usize,
    pub team: i32,
    pub color: i32,
    /// Index into HandicapMenu: 100% down to 50%.
    pub handicap: usize,
    /// The map's own force the player is in (a map that sets its forces).
    pub force: Option<u32>,
}

/// NameMenu entries for slots other than the local player's, in order.
const NAME_KEYS: [&str; 5] = ["OPEN", "CLOSED", "COMPUTER_NEWBIE", "COMPUTER_NORMAL", "COMPUTER_INSANE"];

/// What the info pane shows about the selected map.
#[derive(Clone, Debug, Default)]
pub struct MapSummary {
    pub info: MapInfo,
    pub strings: HashMap<u32, String>,
    pub preview: Option<w3_formats::blp::Image>,
    /// war3map.mmp's icons, read with the preview: kind (0 gold mine, 1 neutral
    /// building, 2 start location, 3 and 4 creep camps), x and y on the preview's
    /// pixels from its top left, and color (B, G, R, A).
    pub icons: Vec<(i32, i32, i32, [u8; 4])>,
    /// The map carries a strong signature (the 'NGIS' block after the archive, as
    /// Blizzard's maps do), for the pane's AuthIcon.  The original also checks the
    /// signature against Blizzard's key; this takes its presence.
    pub signed: bool,
}

impl MapSummary {
    pub fn text(&self, s: &str) -> String {
        match s.strip_prefix("TRIGSTR_").and_then(|n| n.parse::<u32>().ok()) {
            Some(n) => self.strings.get(&n).cloned().unwrap_or_default(),
            None => s.to_string(),
        }
    }

    /// The map's forces when it sets its own (w3i flag 0x40, "use custom forces"): each
    /// force's name and its players' bits.
    pub fn custom_forces(&self) -> Vec<(String, u32)> {
        if self.info.flags & 0x40 == 0 {
            return Vec::new();
        }
        self.info.forces.iter().map(|f| (self.text(&f.name), f.players)).collect()
    }

    /// Human-controllable slots (the number on the map icon).
    pub fn user_slots(&self) -> usize {
        self.info.players.iter().filter(|p| p.kind == 1).count()
    }
}

pub struct Skirmish {
    /// The game's archives, for maps inside them (saved campaign games).
    chain: Option<std::sync::Arc<w3_mpq::Chain>>,
    /// The frame holding the list: MapListContainer, or FileListFrame on the Load
    /// Saved Game screen.
    list_frame: &'static str,
    root: PathBuf,
    dir: PathBuf,
    /// The expansion's .w3x maps are listed only with its data.
    expansion: bool,
    pub entries: Vec<Entry>,
    pub selected: Option<usize>,
    scroll: usize,
    /// Wheel movement short of a notch.
    wheel_lines: f32,
    /// The list has the keyboard (FUN_6f0f0a00): a press on it gives it, and a press on
    /// another control takes it, but not one on the list's scroll bar's arrows and thumb
    /// (their flag 0x80).  Its keys act only while it has it.
    pub list_focus: bool,
    pub summary: Option<MapSummary>,
    /// Map list rows' rectangle, from MapListContainer.
    list: Option<Rect>,
    /// WorldEditData [MapSizes] and [TileSets], and WorldEditStrings, for the info pane.
    pub world_edit: w3_formats::profile::Profile,
    pub preview_dirty: bool,
    pub slots: Vec<SlotChoice>,
    /// The screen's frames need rebuilding (the slot count changed).
    pub rebuild: bool,
    /// The local player's name for its slot.
    pub player_name: String,
    /// The Maps folder, which the Custom Game screen browses.
    maps_root: PathBuf,
    /// The selected custom campaign.
    pub campaign: Option<CampaignSummary>,
    /// The selected replay's players.
    replay_players: Option<usize>,
    /// The file name of a map asked for that could not be read.
    unknown_map: Option<String>,
    /// The game setup's advanced options (crate::advanced).
    pub flags: u32,
    /// The Map key's setting keeping the map list's last map, on the Custom Game and
    /// LAN screens (skirmish_V<n> and lan_V<n>, FUN_6f2bf310).
    map_setting: Option<String>,
}

/// Each team setup row's color button shows its player color.
pub fn color_draws(tree: &FrameTree, colors: impl Iterator<Item = i32>, out: &mut Vec<Draw>) {
    for (k, color) in colors.enumerate() {
        if let Some(r) = tree.get(&format!("ColorButtonValue#{k}")).filter(|&i| tree.is_visible(i)).and_then(|i| tree.frames[i].rect) {
            out.push(Draw::Image { texture: format!("ReplaceableTextures\\TeamColor\\TeamColor{color:02}.blp"), rect: r, uv: [0.0, 0.0, 1.0, 1.0], color: [1.0; 4], blend: w3_ui::Blend::Alpha, rotated: false });
        }
    }
}

/// The Custom Campaign screen's list frame (as on the Load Saved Game screen, whose
/// list is also FileListFrame, the mode is told apart by this name).
const CAMPAIGN_LIST: &str = "FileListFrame#campaigns";

/// Height of a map list row and its text, in interface units.
const ROW: f32 = 0.0195;
/// A force's heading's height in the team setup.
const FORCE_HEADING: f32 = 0.0141;
/// CMapList's margins and row height (its +0x200..+0x20c and +0x230).
const MAP_LIST_INSET: f32 = 0.013125;
const MAP_ROW: f32 = 0.02;
const ROW_FONT: f32 = 0.012;
/// The file lists' (saved games, replays, campaigns) margins at their ends and right side,
/// measured from their rows in the original.
const FILE_LIST_END: f32 = 0.008;
const FILE_LIST_SIDE: f32 = 0.0125;

impl Skirmish {
    pub fn new(game_dir: &Path) -> Skirmish {
        let root = game_dir.join("Maps");
        Skirmish {
            chain: None,
            list_frame: "MapListContainer",
            dir: root.clone(),
            root,
            expansion: true,
            entries: Vec::new(),
            selected: None,
            scroll: 0,
            wheel_lines: 0.0,
            list_focus: false,
            summary: None,
            list: None,
            world_edit: w3_formats::profile::Profile::default(),
            preview_dirty: false,
            slots: Vec::new(),
            rebuild: false,
            player_name: String::new(),
            maps_root: game_dir.join("Maps"),
            campaign: None,
            replay_players: None,
            unknown_map: None,
            flags: crate::advanced::DEFAULT_FLAGS,
            map_setting: None,
        }
    }

    pub fn load_strings(&mut self, chain: &std::sync::Arc<w3_mpq::Chain>, expansion: bool) {
        self.expansion = expansion;
        self.chain = Some(chain.clone());
        let mut p = w3_formats::profile::Profile::default();
        for f in ["UI\\WorldEditData.txt", "UI\\WorldEditStrings.txt", "UI\\WorldEditGameStrings.txt"] {
            if let Ok(s) = chain.read_string(f) {
                p.merge(&s);
            }
        }
        self.world_edit = p;
    }

    /// Lists the current folder: ".." when below the root, then folders, then maps.
    fn scan(&mut self) {
        self.entries.clear();
        if self.dir != self.root {
            // (Up from an extra map folder's folder is the top of the list.)
            let up = self.dir.parent().filter(|p| !crate::data::extra_maps().iter().any(|x| x == p)).unwrap_or(&self.root).to_path_buf();
            self.entries.push(Entry { name: String::new(), path: up, kind: EntryKind::Up, players: 0, melee: false });
        }
        // At the top of the map list the extra map folders' contents list beside the game's own.
        let mut dirs = vec![self.dir.clone()];
        if self.dir == self.root && self.root == self.maps_root {
            dirs.extend(crate::data::extra_maps().iter().cloned());
        }
        let mut folders: Vec<Entry> = Vec::new();
        let mut maps = Vec::new();
        for e in dirs.iter().filter_map(|d| std::fs::read_dir(d).ok()).flat_map(|rd| rd.flatten()) {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if p.is_dir() {
                // (A folder of the same name in two places lists once, the game's own.)
                if folders.iter().any(|f| f.name.eq_ignore_ascii_case(&name)) {
                    continue;
                }
                folders.push(Entry { name, path: p, kind: EntryKind::Folder, players: 0, melee: false });
            } else {
                let ext = p.extension().map(|x| x.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                if self.list_frame == CAMPAIGN_LIST {
                    // Custom campaigns list under their own names.
                    if ext == "w3n" {
                        let title = CampaignSummary::read(&p).map(|s| s.text(&s.info.name)).unwrap_or_default();
                        maps.push(Entry { name: if title.is_empty() { name } else { title }, path: p, kind: EntryKind::Campaign, players: 0, melee: false });
                    }
                } else if ext == "w3m" || ext == "w3x" && self.expansion {
                    // Maps list under their own names, by player count.
                    // (The list needs no signature checked.)
                    let Some(s) = w3_mpq::Archive::open(&p).ok().and_then(|ar| summarize_archive(&ar, false)) else { continue };
                    let title = s.text(&s.info.name);
                    maps.push(Entry { name: if title.is_empty() { name } else { title }, path: p, kind: EntryKind::Map, players: s.user_slots(), melee: s.info.flags & 0x4 != 0 });
                }
            }
        }
        folders.sort_by_key(|e| e.name.to_ascii_lowercase());
        maps.sort_by_key(|e| (e.players, e.name.to_ascii_lowercase()));
        self.entries.extend(folders);
        self.entries.extend(maps);
        self.scroll = 0;
        self.selected = None;
    }

    fn select(&mut self, i: usize) {
        self.selected = Some(i);
        self.summary = None;
        self.unknown_map = None;
        self.campaign = None;
        let Some(e) = self.entries.get(i) else { return };
        if e.kind == EntryKind::Campaign {
            self.campaign = CampaignSummary::read(&e.path);
            return;
        }
        if e.kind == EntryKind::Replay {
            // The replay's map, as a file or in the game's archives.
            let replay = std::fs::read(&e.path).ok().and_then(|b| w3_game::replay::Replay::parse(&b).ok());
            self.replay_players = replay.as_ref().and_then(|r| r.lobby.as_ref()).map(|l| l.iter().filter(|s| !matches!(s.fill, w3_game::SlotFill::Empty)).count());
            let map = replay.map(|r| r.map);
            self.summary = map.and_then(|m| {
                let p = PathBuf::from(&m);
                if p.is_file() { summarize(&p, true) } else { self.chain.as_ref().and_then(|c| summarize_from(c, &m)) }
            });
            self.preview_dirty = true;
            return;
        }
        if e.kind == EntryKind::Save {
            // The saved game's map (its header's): a file, or one in the game's archives.
            let map = w3_game::save::read(&e.path).ok().map(|s| s.map);
            self.summary = map.and_then(|m| {
                // (Its path from the game's folder, or a file outside it.)
                let p = PathBuf::from(&m);
                let p = if p.is_file() { p } else { self.maps_root.parent().map_or(p.clone(), |g| g.join(m.replace('\\', "/"))) };
                // Saved games show the unknown map image, not the map's preview.
                if p.is_file() { summarize(&p, false) } else { self.chain.as_ref().and_then(|c| summarize_from(c, &m)) }
            });
            self.preview_dirty = true;
            return;
        }
        if e.kind != EntryKind::Map {
            return;
        }
        self.summary = summarize(&e.path, true);
        self.preview_dirty = true;
        // The map's user slots: the local player first, a computer in the second, the
        // rest open (as the original sets them up).  A map with its own forces lists its
        // players force by force, each on its force's team.
        let old = self.slots.len();
        let forces = self.summary.as_ref().map(MapSummary::custom_forces).unwrap_or_default();
        let mut users: Vec<(u32, u32)> = self.summary.iter().flat_map(|s| s.info.players.iter().filter(|p| p.kind == 1)).map(|p| (p.id, 0)).collect();
        if !forces.is_empty() {
            for u in &mut users {
                u.1 = forces.iter().position(|f| f.1 & (1 << u.0) != 0).unwrap_or(forces.len()) as u32;
            }
            users.sort_by_key(|u| u.1);
        }
        self.slots = users
            .iter()
            .enumerate()
            .map(|(k, &(id, force))| SlotChoice {
                player: id as u8,
                controller: match k {
                    0 => Controller::Local,
                    1 => Controller::Computer(1),
                    _ => Controller::Open,
                },
                race: 0,
                team: if forces.is_empty() { k as i32 } else { force as i32 },
                color: id as i32,
                handicap: 0,
                force: (!forces.is_empty()).then_some(force),
            })
            .collect();
        self.rebuild |= self.slots.len() != old;
        // The screen's setting keeps the map chosen, by its path from the game's folder
        // (FUN_6f2f70d0 by way of FUN_6f2b9ab0).
        if let (Some(setting), Some(path)) = (self.map_setting.clone(), self.game_path(&e.path)) {
            let mut o = crate::options::Options::load();
            if o.string(&setting) != path {
                o.set_string(&setting, &path);
                o.store();
            }
        }
    }

    /// A file's path from the game's folder, with backslashes ("Maps\\x.w3m").
    fn game_path(&self, file: &Path) -> Option<String> {
        let Ok(rel) = file.strip_prefix(self.maps_root.parent()?) else { return crate::data::extra_game_path(file) };
        Some(rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("\\"))
    }

    /// Selects the map at a path from the game's folder, opening its folder in the list,
    /// when it is there (FUN_6f2b9640).
    fn select_path(&mut self, path: &str) -> bool {
        let Some(game) = self.maps_root.parent() else { return false };
        let mut file = game.join(path.replace('\\', "/"));
        if !file.is_file() {
            file = crate::data::extra_map_file(path).unwrap_or(file);
        }
        let Some(dir) = file.parent().filter(|d| file.is_file() && (d.starts_with(&self.maps_root) || crate::data::extra_maps().iter().any(|x| d.starts_with(x)))) else { return false };
        self.dir = dir.to_path_buf();
        self.scan();
        let Some(i) = self.entries.iter().position(|e| e.kind == EntryKind::Map && e.path == file) else { return false };
        self.select(i);
        true
    }

    /// WorldEditData [LoadingScreens] entry `i`: its background model and which of the
    /// model's sequences to play (the map's place on it).
    pub fn loading_screen(&self, i: i32) -> Option<(String, usize)> {
        let v = self.world_edit.get_list("LoadingScreens", &format!("{i:02}"));
        let model = v.get(3).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())?;
        Some((model, v.get(2).and_then(|s| s.trim().parse().ok()).unwrap_or(0)))
    }

    /// The game setup for the selected map.
    pub fn lobby(&self) -> Vec<w3_game::LobbySlot> {
        self.slots
            .iter()
            .map(|s| w3_game::LobbySlot {
                player: s.player,
                fill: match s.controller {
                    Controller::Local => w3_game::SlotFill::Local,
                    Controller::Computer(_) => w3_game::SlotFill::Computer,
                    Controller::Open | Controller::Closed => w3_game::SlotFill::Empty,
                },
                name: (s.controller == Controller::Local).then(|| self.player_name.clone()),
                race: (s.race > 0).then_some(s.race as i32),
                team: s.team,
                color: s.color,
                handicap: 100.0 - 10.0 * s.handicap as f32,
                difficulty: match s.controller {
                    Controller::Computer(d) => d,
                    _ => 1,
                },
            })
            .collect()
    }

    /// The forces' headings over their players' rows: each one's name and its top below
    /// TeamSetup's (none unless the map sets its own forces).
    fn force_headings(&self) -> Vec<(String, f32)> {
        let forces = self.summary.as_ref().map(MapSummary::custom_forces).unwrap_or_default();
        let mut out = Vec::new();
        for (k, s) in self.slots.iter().enumerate() {
            if let Some(f) = s.force.filter(|_| self.heads(k)) {
                let name = forces.get(f as usize).map(|f| f.0.clone()).unwrap_or_default();
                out.push((name, self.slot_top(k) - FORCE_HEADING));
            }
        }
        out
    }

    /// A slot row's top below TeamSetup's: rows 0.025 apart, a force's heading 0.0141
    /// over its first (measured from the original 1.27 with Mini-RPG's two forces; the
    /// first heading starts 0.0042 above the container).
    fn slot_top(&self, k: usize) -> f32 {
        let headings = (0..=k).filter(|&i| self.heads(i)).count();
        if headings == 0 {
            return k as f32 * 0.025;
        }
        k as f32 * 0.025 + headings as f32 * FORCE_HEADING - 0.0042
    }

    /// Whether slot `k` is the first of its force.
    fn heads(&self, k: usize) -> bool {
        match (self.slots.get(k).and_then(|s| s.force), k.checked_sub(1).and_then(|p| self.slots[p].force)) {
            (Some(f), prev) => prev != Some(f),
            _ => false,
        }
    }

    /// The forces' headings, in the labels' gold, at TeamSetup's left.
    fn heading_draws(&self, tree: &FrameTree, db: &FrameDb, out: &mut Vec<Draw>) {
        let Some(r) = tree.get("TeamSetup").and_then(|i| tree.frames[i].rect) else { return };
        for (name, top) in self.force_headings() {
            out.push(Draw::Text {
                font: db.decorate("MasterFont"),
                size: 0.011,
                rect: Rect { x0: r.x0, x1: r.x1, y0: r.y1 - top - FORCE_HEADING, y1: r.y1 - top },
                text: name,
                color: [0.99, 0.827, 0.0705, 1.0],
                justify_h: w3_ui::Justify::Start,
                justify_v: w3_ui::Justify::Middle,
                shadow: Some(([0.0, 0.0, 0.0, 1.0], 0.001, -0.001)),
            });
        }
    }

    /// Creates a PlayerSlot row per slot in TeamSetup and shows each slot's choices.
    fn attach_slots(&self, tree: &mut FrameTree, db: &FrameDb) {
        use w3_ui::FramePoint as P;
        let Some(team_setup) = tree.get("TeamSetup") else { return };
        let width = tree.get("TeamSetupContainer").and_then(|i| tree.frames[i].width);
        for (k, s) in self.slots.iter().enumerate() {
            let scope = format!("#{k}");
            if tree.create_scoped(db, "PlayerSlot", team_setup, &scope).is_none() {
                continue;
            }
            let row = format!("PlayerSlot{scope}");
            tree.set_point(&row, P::TopLeft, "TeamSetup", P::TopLeft, 0.0, -self.slot_top(k));
            tree.set_size(&row, width, None);
            let name_menu = format!("NameMenu{scope}");
            match s.controller {
                Controller::Local => {
                    tree.set_items(&name_menu, vec![self.player_name.clone()], 0);
                    tree.set_enabled(&name_menu, false);
                }
                c => {
                    let items = NAME_KEYS.iter().map(|k| db.string(k)).collect();
                    let sel = match c {
                        Controller::Open => 0,
                        Controller::Closed => 1,
                        Controller::Computer(d) => 2 + d.clamp(0, 2) as usize,
                        Controller::Local => 0,
                    };
                    tree.set_items(&name_menu, items, sel);
                }
            }
            tree.set_selected(&format!("RaceMenu{scope}"), s.race);
            tree.set_selected(&format!("HandicapMenu{scope}"), s.handicap);
            let team = db.string("TEAM_FORMAT").replace("%d", &(s.team + 1).to_string());
            tree.set_text(&format!("TeamButtonTitle{scope}"), &team);
            // The team button opens the list of teams, "TEAM %u" (FUN_6f2bc6e0).
            let teams = (1..=self.slots.len()).map(|t| format!("{} {t}", db.string("TEAM"))).collect();
            tree.set_pulldown(&format!("TeamButton{scope}"), &format!("RacePopupMenuMenu{scope}"), teams, s.team.max(0) as usize);
            // The color button opens the player colors' swatches (FUN_6f2bc6e0).
            let swatches = (0..12).map(|c| format!("ReplaceableTextures\\TeamColor\\TeamColor{c:02}.blp")).collect();
            tree.set_pulldown_images(&format!("ColorButton{scope}"), &format!("RacePopupMenuMenu{scope}"), swatches, s.color.clamp(0, 11) as usize);
            let open = matches!(s.controller, Controller::Open | Controller::Closed);
            for f in ["RaceMenu", "TeamButton", "ColorButton", "HandicapMenu"] {
                tree.set_visible(&format!("{f}{scope}"), !open);
            }
        }
    }

    /// Lists the saved games in `dir` for the Load Saved Game screen, newest first, and
    /// selects the first.
    pub fn attach_saves(&mut self, tree: &mut FrameTree, db: &FrameDb, dir: &Path) {
        self.list_frame = "FileListFrame";
        for (template, container) in [("MapListBox", "FileListFrame"), ("MapInfoPane", "MapInfoPaneContainer")] {
            if let (Some(parent), true) = (tree.get(container), db.templates.contains_key(template)) {
                if let Some(i) = tree.create(db, template, parent) {
                    tree.frames[i].all_points = true;
                }
            }
        }
        Self::place_file_bar(tree);
        // Measured from the original's Load Saved Game screen.
        Self::layout_info_at(tree, [0.001, -0.033, -0.172, -0.2233]);
        self.entries = crate::saveload::saved_games(dir).into_iter().map(|(name, path)| Entry { name, path, kind: EntryKind::Save, players: 0, melee: false }).collect();
        self.scroll = 0;
        self.selected = None;
        self.summary = None;
        self.unknown_map = None;
        if !self.entries.is_empty() {
            self.select(0);
        }
        self.fill_info(tree, db);
    }

    /// Lists the custom campaigns in `dir` (the Campaigns folder) for the Custom
    /// Campaign screen (CCustomCampaignMenu), and selects the first.
    pub fn attach_campaigns(&mut self, tree: &mut FrameTree, db: &FrameDb, dir: &Path) {
        self.list_frame = CAMPAIGN_LIST;
        if let (Some(parent), true) = (tree.get("FileListFrame"), db.templates.contains_key("MapListBox")) {
            if let Some(i) = tree.create(db, "MapListBox", parent) {
                tree.frames[i].all_points = true;
            }
        }
        Self::place_file_bar(tree);
        self.root = dir.to_path_buf();
        self.dir = self.root.clone();
        self.scan();
        if let Some(i) = self.entries.iter().position(|e| e.kind == EntryKind::Campaign) {
            self.select(i);
        }
        self.fill_campaign(tree, db);
    }

    /// The selected campaign's details in CampaignInfoPane, and its difficulty choice
    /// (Normal or Hard, when the campaign lets the player choose).
    fn fill_campaign(&self, tree: &mut FrameTree, db: &FrameDb) {
        let Some(s) = &self.campaign else {
            for f in ["CampaignNameValue", "AuthorValue", "DifficultyValue", "NumMissionsValue", "MapDescValue"] {
                tree.set_text(f, "");
            }
            tree.set_enabled("DifficultySelect", false);
            return;
        };
        tree.set_text("CampaignNameValue", &s.text(&s.info.name));
        tree.set_text("AuthorValue", &s.text(&s.info.author));
        // A campaign whose player picks the difficulty reads VARIABLE (FUN_6f2f8ca0).
        let difficulty = if s.info.flags & 1 != 0 { db.string("VARIABLE") } else { s.text(&s.info.difficulty) };
        tree.set_text("DifficultyValue", &difficulty);
        tree.set_text("NumMissionsValue", &s.info.missions.len().to_string());
        tree.set_text("MapDescValue", &s.text(&s.info.description));
        let sel = tree.get("DifficultySelect").map_or(0, |i| tree.frames[i].selected);
        tree.set_items("DifficultySelect", vec![db.string("NORMAL"), db.string("HARD")], sel.min(1));
        tree.set_enabled("DifficultySelect", s.info.flags & 1 != 0);
    }

    pub fn selected_campaign(&self) -> Option<PathBuf> {
        let e = self.entries.get(self.selected?)?;
        (e.kind == EntryKind::Campaign).then(|| e.path.clone())
    }

    /// Lists the replays in `dir` (the Replay folder, its folders first) for the View
    /// Replay screen, and selects the first.
    pub fn attach_replays(&mut self, tree: &mut FrameTree, db: &FrameDb, dir: &Path) {
        self.list_frame = "FileListFrame";
        for (template, container) in [("MapListBox", "FileListFrame"), ("MapInfoPane", "MapInfoPaneContainer")] {
            if let (Some(parent), true) = (tree.get(container), db.templates.contains_key(template)) {
                if let Some(i) = tree.create(db, template, parent) {
                    tree.frames[i].all_points = true;
                }
            }
        }
        Self::place_file_bar(tree);
        Self::layout_info_at(tree, [0.001, -0.033, -0.172, -0.2233]);
        // CViewReplayScreen clears the pane's description row (+0x194 bit 0x80).
        tree.set_visible("MapDescLabel", false);
        tree.set_visible("MapDescValue", false);
        let mut entries = Vec::new();
        if let Ok(rd) = std::fs::read_dir(dir) {
            let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            files.sort();
            for p in files {
                let name = p.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                if p.is_dir() {
                    entries.insert(0, Entry { name, path: p, kind: EntryKind::Folder, players: 0, melee: false });
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("w3g")) {
                    entries.push(Entry { name, path: p, kind: EntryKind::Replay, players: 0, melee: false });
                }
            }
        }
        self.entries = entries;
        self.scroll = 0;
        self.selected = None;
        self.summary = None;
        self.unknown_map = None;
        if let Some(i) = self.entries.iter().position(|e| e.kind == EntryKind::Replay) {
            self.select(i);
        }
        self.fill_info(tree, db);
    }

    pub fn selected_replay(&self) -> Option<PathBuf> {
        let e = self.entries.get(self.selected?)?;
        (e.kind == EntryKind::Replay).then(|| e.path.clone())
    }

    /// MapInfoPane in a screen's MapInfoPaneContainer, showing a map, laid out as the
    /// game list and game setup screens have it (+0x3a0 1, the description row cleared
    /// from +0x194, as CLocalMultiplayerJoin's and CGameChatroom's vf55 set it).
    pub fn attach_pane(&mut self, tree: &mut FrameTree, db: &FrameDb, map: Option<&Path>) {
        if let (Some(parent), true) = (tree.get("MapInfoPaneContainer"), db.templates.contains_key("MapInfoPane")) {
            if let Some(i) = tree.create(db, "MapInfoPane", parent) {
                tree.frames[i].all_points = true;
            }
        }
        Self::layout_info_at(tree, [0.001, -0.033, -0.172, -0.2233]);
        tree.set_visible("MapDescLabel", false);
        tree.set_visible("MapDescValue", false);
        self.show_map(tree, db, map);
    }

    /// The pane shows a map (a file or one in the game's archives), or nothing.
    pub fn show_map(&mut self, tree: &mut FrameTree, db: &FrameDb, map: Option<&Path>) {
        self.campaign = None;
        self.replay_players = None;
        self.summary = map.and_then(|p| if p.is_file() { summarize(p, true) } else { self.chain.as_ref().and_then(|c| summarize_from(c, &p.to_string_lossy())) });
        self.unknown_map = map.filter(|_| self.summary.is_none()).map(|p| p.to_string_lossy().rsplit(['\\', '/']).next().unwrap_or_default().to_string());
        self.preview_dirty = true;
        self.fill_info(tree, db);
    }

    /// Back to the Custom Game screen's map list.
    pub fn detach_saves(&mut self) {
        if self.list_frame != "MapListContainer" {
            self.list_frame = "MapListContainer";
            self.root = self.maps_root.clone();
            self.dir = self.root.clone();
            self.entries.clear();
            self.selected = None;
            self.summary = None;
            self.unknown_map = None;
            self.campaign = None;
        }
    }

    pub fn selected_save(&self) -> Option<PathBuf> {
        let e = self.entries.get(self.selected?)?;
        (e.kind == EntryKind::Save).then(|| e.path.clone())
    }

    pub fn selected_map(&self) -> Option<PathBuf> {
        let e = self.entries.get(self.selected?)?;
        (e.kind == EntryKind::Map).then(|| e.path.clone())
    }

    /// A file list's scroll bar (MapListBox's, which has only its top right point) goes
    /// inside the list's margins, the list's height less them, as CMapList sets the map
    /// list's (FUN_6f2abb20; provisional: the file lists' margins beside their bar were not
    /// measured, these are their rows').
    fn place_file_bar(tree: &mut FrameTree) {
        use w3_ui::FramePoint as FP;
        tree.set_point("MapListScrollBar", FP::TopRight, "MapListBox", FP::TopRight, -FILE_LIST_SIDE, -FILE_LIST_END);
        tree.set_point("MapListScrollBar", FP::BottomRight, "MapListBox", FP::BottomRight, -FILE_LIST_SIDE, FILE_LIST_END);
    }

    /// Creates the screen's parts in their containers and fills in the map its setting
    /// (`map_setting`) names, else the first.
    pub fn attach(&mut self, tree: &mut FrameTree, db: &FrameDb, setting: &str) {
        for (template, container) in [("MapListBox", "MapListContainer"), ("MapInfoPane", "MapInfoPaneContainer"), ("TeamSetup", "TeamSetupContainer")] {
            if let (Some(parent), true) = (tree.get(container), db.templates.contains_key(template)) {
                if let Some(i) = tree.create(db, template, parent) {
                    tree.frames[i].all_points = true;
                }
            }
        }
        // CMapList sets its scroll bar inside its margins, the list's height less them.
        use w3_ui::FramePoint as FP;
        tree.set_point("MapListScrollBar", FP::TopRight, "MapListBox", FP::TopRight, -MAP_LIST_INSET, -MAP_LIST_INSET);
        tree.set_point("MapListScrollBar", FP::BottomRight, "MapListBox", FP::BottomRight, -MAP_LIST_INSET, MAP_LIST_INSET);
        // It starts at the list's top (CMapList::vf55 sets 1.0).
        tree.set_value("MapListScrollBar", 1.0);
        Self::layout_info(tree);
        if self.entries.is_empty() || self.map_setting.as_deref() != Some(setting) {
            self.map_setting = Some(setting.to_string());
            self.dir = self.root.clone();
            // The map last chosen on this screen starts selected (FUN_6f2b9440), else the
            // first in the folder.
            if !self.select_path(&crate::options::Options::load().string(setting)) {
                self.dir = self.root.clone();
                self.scan();
                if let Some(i) = self.entries.iter().position(|e| e.kind == EntryKind::Map) {
                    self.select(i);
                }
            }
        }
        self.fill_info(tree, db);
        self.attach_slots(tree, db);
    }

    /// Places MapInfoPane's parts, which CMapInfoPane positions in code: the name row,
    /// the minimap below it, then the label rows and the description (offsets measured
    /// from the original 1.27 under Wine, Mini-RPG and Dark Forest selected: the name's
    /// middle 0.011 below the pane's top, the minimap's frame 0.026 to 0.170 below it,
    /// the first label's middle 0.183 and the description label's 0.233).
    fn layout_info(tree: &mut FrameTree) {
        Self::layout_info_at(tree, [-0.0016, -0.0344, -0.1757, -0.2258]);
    }

    /// The parts at these heights below the pane's top: the name row, the minimap, the
    /// first label row, and the description label.
    fn layout_info_at(tree: &mut FrameTree, [name, minimap, labels, desc]: [f32; 4]) {
        use w3_ui::FramePoint as P;
        let pane = "MapInfoPane";
        let Some(w) = tree.get("MapInfoPaneContainer").and_then(|i| tree.frames[i].width) else { return };
        tree.set_point("MaxPlayersIcon", P::TopLeft, pane, P::Top, -0.075, name);
        tree.set_point("MinimapImage", P::Top, pane, P::Top, 0.0, minimap);
        let rows = [("SuggestedPlayersLabel", labels), ("MapSizeLabel", labels - 0.0147), ("MapTilesetLabel", labels - 0.0293), ("MapDescLabel", desc)];
        for (label, y) in rows {
            tree.set_point(label, P::TopLeft, pane, P::TopLeft, 0.0, y);
            tree.set_size(label, Some(w), Some(0.0146));
        }
        for v in ["SuggestedPlayersValue", "MapSizeValue", "MapTilesetValue"] {
            tree.set_size(v, Some(w), Some(0.0146));
        }
        tree.set_size("MapDescValue", Some(w), Some(0.06));
    }

    /// Writes the selected map's details into MapInfoPane's text frames.
    fn fill_info(&self, tree: &mut FrameTree, db: &FrameDb) {
        // The list's scroll bar shows only when its rows outgrow it (an empty saved
        // games list has none, as in the original).
        let rows = tree.get(self.list_frame.split('#').next().unwrap_or_default()).and_then(|i| tree.frames[i].rect).map(|r| ((r.h() - 2.0 * MAP_LIST_INSET) / self.row_h()) as usize);
        tree.set_visible("MapListScrollBar", rows.map_or(!self.entries.is_empty(), |n| self.entries.len() > n));
        self.set_bar(tree);
        // The player count and the Blizzard logo show only with a map, the logo only
        // for a signed one.
        tree.set_visible("MaxPlayersIcon", self.summary.is_some());
        tree.set_visible("AuthIcon", self.summary.as_ref().is_some_and(|s| s.signed));
        let Some(s) = &self.summary else {
            for f in ["MapNameValue", "SuggestedPlayersValue", "MapSizeValue", "MapTilesetValue", "MapDescValue", "MaxPlayersValue"] {
                tree.set_text(f, "");
            }
            // A map that could not be read shows its file name and the UNKNOWNMAP texts
            // (CMapInfoPane, FUN_6f2d11d0).
            if let Some(name) = &self.unknown_map {
                tree.set_text("MapNameValue", name);
                tree.set_text("SuggestedPlayersValue", &db.string("UNKNOWNMAP_SUGGESTEDPLAYERS"));
                tree.set_text("MapSizeValue", &db.string("UNKNOWNMAP_MAPSIZE"));
                tree.set_text("MapTilesetValue", &db.string("UNKNOWNMAP_TILESET"));
                tree.set_text("MapDescValue", &db.string("UNKNOWNMAP_DESCRIPTION"));
            }
            return;
        };
        tree.set_text("MapNameValue", &s.text(&s.info.name));
        // The name row (the player count's icon, the name, the Blizzard logo) is centred
        // over the minimap, the icon a gear for a custom game's map.
        let melee = s.info.flags & 0x4 != 0;
        tree.set_texture("MaxPlayersIcon", if melee { "ui\\widgets\\glues\\icon-file-melee.blp" } else { "ui\\widgets\\glues\\icon-file-ums.blp" });
        let (font, size) = tree.text_font(db, "MapNameValue").unwrap_or_else(|| (db.decorate("MasterFont"), 0.011));
        let mut row = 0.01875 + 0.0025 + db.text_width(&font, size, &s.text(&s.info.name));
        if s.signed {
            row += 0.0025 + 0.01875;
        }
        if let Some(i) = tree.get("MaxPlayersIcon") {
            if let Some(p) = tree.frames[i].points.first_mut() {
                p.x = -row / 2.0;
            }
        }
        let players = self.replay_players.unwrap_or_else(|| s.info.players.len());
        tree.set_text("NumPlayersValue", &players.to_string());
        tree.set_text("MaxPlayersValue", &s.user_slots().to_string());
        tree.set_text("SuggestedPlayersValue", &s.text(&s.info.recommended_players));
        // [MapSizes]: the first size whose area bound is at least the playable area
        // (FUN_6f71f720).
        let area = s.info.playable_width as i64 * s.info.playable_height as i64;
        let n: i64 = self.world_edit.get_str("MapSizes", "NumSizes").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        let mut size = self.world_edit.get_str("WorldEditStrings", "WESTRING_UNKNOWN").unwrap_or_default();
        for i in 0..n {
            let v = self.world_edit.get_list("MapSizes", &format!("Size{i:02}"));
            let bound: i64 = v.first().and_then(|x| x.trim().parse().ok()).unwrap_or(0);
            if area <= bound {
                let key = v.get(1).cloned().unwrap_or_default();
                size = self.world_edit.get_str("WorldEditStrings", key.trim()).unwrap_or(key);
                break;
            }
        }
        tree.set_text("MapSizeValue", &size);
        let tileset_key = self.world_edit.get_list("TileSets", &(s.info.tileset as char).to_string()).first().cloned().unwrap_or_default();
        let tileset = self.world_edit.get_str("WorldEditStrings", tileset_key.trim()).unwrap_or(tileset_key);
        tree.set_text("MapTilesetValue", &tileset);
        tree.set_text("MapDescValue", &s.text(&s.info.description));
    }

    /// The list's scroll bar: the map list's MapListScrollBar, or the one inside a file
    /// list.
    fn bar(&self, tree: &FrameTree) -> Option<usize> {
        if self.list_frame == "MapListContainer" {
            return tree.get("MapListScrollBar");
        }
        let list = tree.get(self.list_frame.split('#').next().unwrap_or_default())?;
        (0..tree.frames.len()).find(|&i| {
            let mut p = tree.frames[i].parent;
            while let Some(k) = p.filter(|&k| k != list) {
                p = tree.frames[k].parent;
            }
            tree.frames[i].def.kind == "SCROLLBAR" && p == Some(list)
        })
    }

    /// A control is the list's scroll bar or one of its parts.
    pub fn is_bar(&self, tree: &FrameTree, i: usize) -> bool {
        self.bar(tree).is_some_and(|b| i == b || tree.frames[i].parent == Some(b))
    }

    /// The rows the list shows at once, inside its margins.
    fn rows(&self, tree: &FrameTree) -> usize {
        let Some(r) = tree.get(self.list_frame.split('#').next().unwrap_or_default()).and_then(|i| tree.frames[i].rect) else { return 0 };
        let inset = if self.list_frame == "MapListContainer" { MAP_LIST_INSET } else { FILE_LIST_END };
        ((r.h() - 2.0 * inset) / self.row_h()) as usize
    }

    /// Sets the scroll bar to the list: its range runs from 0 to the rows past the first
    /// page, a row a step, its value from that at the list's top to 0 at its end
    /// (FUN_6f2ac2a0).  The rows on a page come from the list's size, so this is set
    /// again once the screen is laid out.
    pub fn set_bar(&self, tree: &mut FrameTree) {
        let Some(bar) = self.bar(tree) else { return };
        let past = self.entries.len().saturating_sub(self.rows(tree)) as f32;
        tree.frames[bar].range = (past > 0.0).then_some((0.0, past, 1.0));
        tree.frames[bar].value = past - self.scroll as f32;
        tree.layout();
    }

    /// The pointer moved the list's scroll bar: the list follows it.
    pub fn follow_bar(&mut self, tree: &mut FrameTree) {
        // Another list's bar is that list's to follow.
        let Some(bar) = tree.scrolled.filter(|&b| Some(b) == self.bar(tree)) else { return };
        tree.scrolled = None;
        let past = tree.frames[bar].range.map_or(0.0, |r| r.1);
        self.scroll = (past - tree.frames[bar].value).round().max(0.0) as usize;
    }

    /// The mouse wheel over the list scrolls it a row a notch (provisional: the
    /// original's rows a notch were not measured).
    pub fn wheel(&mut self, tree: &mut FrameTree, x: f32, y: f32, lines: f32) {
        let Some(r) = tree.get(self.list_frame.split('#').next().unwrap_or_default()).and_then(|i| tree.frames[i].rect) else { return };
        if !r.contains(x, y) {
            return;
        }
        // A touchpad's small movements add up to notches.
        self.wheel_lines += lines;
        let notches = self.wheel_lines.trunc();
        self.wheel_lines -= notches;
        let notches = notches as i64;
        let past = self.entries.len().saturating_sub(self.rows(tree)) as i64;
        self.scroll = (self.scroll as i64 - notches).clamp(0, past.max(0)) as usize;
        self.set_bar(tree);
    }

    /// The list's row height: the map list's (CMapList), or the saved games list's.
    fn row_h(&self) -> f32 {
        if self.list_frame == "MapListContainer" { MAP_ROW } else { ROW }
    }

    /// A click in the map list: selects a row; a click on the selected folder opens it.
    pub fn click(&mut self, tree: &mut FrameTree, db: &FrameDb, x: f32, y: f32) {
        let Some(r) = self.list else { return };
        if !r.contains(x, y) {
            return;
        }
        self.list_focus = true;
        let row = ((r.y1 - y) / self.row_h()) as usize + self.scroll;
        if row >= self.entries.len() {
            return;
        }
        self.choose(tree, db, row, self.selected == Some(row));
    }

    /// A key in the list (CListBoxWar3's FUN_6f2b52b0, CMapList's vf21): Up and Down step
    /// the selection, Page Up and Page Down (and Space) move it a page, Home and End go to
    /// the ends, and with nothing selected any of them selects the first row; the list
    /// scrolls only as far as it must to show it (FUN_6f2b9330).  Backspace and Left go up
    /// a folder, Right opens the selected folder, and Enter opens it or goes up.
    pub fn key(&mut self, tree: &mut FrameTree, db: &FrameDb, key: ListKey) {
        let n = self.entries.len();
        if n == 0 {
            return;
        }
        let rows = self.rows(tree).max(1);
        let folder = |s: Option<usize>, up: bool| s.filter(|&s| self.entries[s].kind == EntryKind::Folder || (up && self.entries[s].kind == EntryKind::Up));
        let row = match (key, self.selected) {
            (ListKey::Back, _) => {
                if self.entries[0].kind == EntryKind::Up {
                    self.choose(tree, db, 0, true);
                }
                return;
            }
            (ListKey::Open | ListKey::Enter, s) => {
                if let Some(s) = folder(s, key == ListKey::Enter) {
                    self.choose(tree, db, s, true);
                }
                return;
            }
            (ListKey::Home, _) | (_, None) => 0,
            (ListKey::End, _) => n - 1,
            (ListKey::Up, Some(s)) => s.saturating_sub(1),
            (ListKey::Down, Some(s)) => (s + 1).min(n - 1),
            (ListKey::PageUp, Some(s)) => s.saturating_sub(rows),
            (ListKey::PageDown, Some(s)) => (s + rows).min(n - 1),
        };
        // A step past either end does nothing; Home and End always show their end.
        if self.selected == Some(row) && !matches!(key, ListKey::Home | ListKey::End) {
            return;
        }
        if self.selected != Some(row) {
            self.choose(tree, db, row, false);
        }
        if row < self.scroll {
            self.scroll = row;
        } else if row >= self.scroll + rows {
            self.scroll = row + 1 - rows;
        }
        self.set_bar(tree);
    }

    /// Selects a row, or opens it when `open` and it is a folder or the parent folder.
    fn choose(&mut self, tree: &mut FrameTree, db: &FrameDb, row: usize, open: bool) {
        let e = self.entries[row].clone();
        match e.kind {
            EntryKind::Up | EntryKind::Folder if open => {
                self.dir = e.path;
                self.scan();
                // A folder opens with its "(up one level)" row chosen.
                if self.entries.first().is_some_and(|e| e.kind == EntryKind::Up) {
                    self.select(0);
                }
            }
            _ => self.select(row),
        }
        if self.list_frame == CAMPAIGN_LIST {
            self.fill_campaign(tree, db);
        } else {
            self.fill_info(tree, db);
        }
        tree.layout();
    }

    /// A slot control changed: popup menus report their new choice; the team and
    /// color buttons step to the next team or color.
    pub fn button(&mut self, tree: &mut FrameTree, db: &FrameDb, name: &str) {
        let Some((part, k)) = name.split_once('#') else { return };
        let Ok(k) = k.parse::<usize>() else { return };
        let n = self.slots.len() as i32;
        let chosen = tree.get(name).map_or(0, |i| tree.frames[i].selected);
        let Some(s) = self.slots.get_mut(k) else { return };
        match part {
            "NameMenu" => {
                s.controller = match chosen {
                    0 => Controller::Open,
                    1 => Controller::Closed,
                    d => Controller::Computer(d as i32 - 2),
                };
                self.rebuild = true;
            }
            "RaceMenu" => s.race = chosen,
            "HandicapMenu" => s.handicap = chosen,
            "TeamButton" => {
                s.team = (chosen as i32).min(n - 1).max(0);
                let team = db.string("TEAM_FORMAT").replace("%d", &(s.team + 1).to_string());
                tree.set_text(&format!("TeamButtonTitle#{k}"), &team);
            }
            "ColorButton" => s.color = chosen.min(11) as i32,
            _ => {}
        }
    }

    /// The map list rows and the map preview.
    pub fn draws(&mut self, tree: &FrameTree, db: &FrameDb, out: &mut Vec<Draw>) {
        self.list_draws(tree, db, out);
        self.preview_draws(tree, out);
        self.heading_draws(tree, db, out);
    }

    fn list_draws(&mut self, tree: &FrameTree, db: &FrameDb, out: &mut Vec<Draw>) {
        let Some(container) = tree.get(self.list_frame.split('#').next().unwrap_or_default()).and_then(|i| tree.frames[i].rect) else { return };
        // Rows sit inside the list's border, left of its scroll bar; the saved games list
        // (measured from the original) runs nearly to the border, in larger text.
        let saves = self.list_frame != "MapListContainer";
        // The map list (CMapList) keeps 0.013125 inside its border on every side, its
        // rows 0.02 tall, and its scroll bar inside the same margins (FUN_6f2abb20).
        let inner = if saves {
            // Its rows stop at its scroll bar while that shows (FUN_6f2ac2a0).
            let bar = self.bar(tree).filter(|&b| tree.is_visible(b)).and_then(|b| tree.frames[b].rect).map_or(0.0, |r| r.w());
            Rect { x0: container.x0 + 0.012, x1: container.x1 - FILE_LIST_SIDE - bar, y0: container.y0 + FILE_LIST_END, y1: container.y1 - FILE_LIST_END }
        } else {
            Rect { x0: container.x0 + MAP_LIST_INSET, x1: container.x1 - MAP_LIST_INSET - 0.0165, y0: container.y0 + MAP_LIST_INSET, y1: container.y1 - MAP_LIST_INSET }
        };
        self.list = Some(inner);
        let row_h = if saves { ROW } else { MAP_ROW };
        let rows = (inner.h() / row_h) as usize;
        let row_font = if saves { 0.0135 } else { ROW_FONT };
        let font = db.decorate("MasterFont");
        for (k, e) in self.entries.iter().enumerate().skip(self.scroll).take(rows) {
            let y1 = inner.y1 - (k - self.scroll) as f32 * row_h;
            let row = Rect { x0: inner.x0, x1: inner.x1, y0: y1 - row_h, y1 };
            if self.selected == Some(k) {
                out.push(Draw::Image { texture: String::new(), rect: row, uv: [0.0, 0.0, 1.0, 1.0], color: [0.0, 0.0, 0.8, 0.8], blend: w3_ui::Blend::Alpha, rotated: false });
            } else if row.contains(tree.pointer.0, tree.pointer.1) {
                // The row under the pointer is lit (the original's band adds about
                // (15, 16, 30) to the list's dark rows; provisional: its texture was not
                // traced).
                out.push(Draw::Image { texture: String::new(), rect: row, uv: [0.0, 0.0, 1.0, 1.0], color: [0.06, 0.063, 0.118, 1.0], blend: w3_ui::Blend::Add, rotated: false });
            }
            let icon = match e.kind {
                EntryKind::Up => "ui\\widgets\\glues\\icon-folder-up.blp",
                EntryKind::Folder => "ui\\widgets\\glues\\icon-folder.blp",
                // game.dll's file icons (0x6faa37c4): melee and custom maps, files.
                EntryKind::Map if e.melee => "ui\\widgets\\glues\\icon-file-melee.blp",
                EntryKind::Map => "ui\\widgets\\glues\\icon-file-ums.blp",
                EntryKind::Save | EntryKind::Campaign | EntryKind::Replay => "ui\\widgets\\glues\\icon-file.blp",
            };
            let ir = if saves { Rect { x0: row.x0 + 0.004, x1: row.x0 + 0.004 + ROW, y0: row.y0, y1: row.y1 } } else { Rect { x0: row.x0 + 0.004, x1: row.x0 + 0.004 + ROW * 0.9 * 0.75, y0: row.y0 + ROW * 0.05, y1: row.y1 - ROW * 0.05 } };
            out.push(Draw::Image { texture: icon.into(), rect: ir, uv: [0.0, 0.0, 1.0, 1.0], color: [1.0; 4], blend: w3_ui::Blend::Alpha, rotated: false });
            if e.kind == EntryKind::Map {
                out.push(Draw::Text { font: font.clone(), size: 0.009, rect: ir, text: e.players.to_string(), color: [1.0; 4], justify_h: Justify::Middle, justify_v: Justify::Middle, shadow: None });
            }
            let tr = Rect { x0: ir.x1 + 0.008, x1: row.x1, y0: row.y0, y1: row.y1 };
            let color = if self.selected == Some(k) { [1.0, 0.8, 0.0, 1.0] } else { [1.0; 4] };
            // The parent folder's row reads UP_ONE_LEVEL (CMapList, FUN_6f2bf120).
            let text = if e.kind == EntryKind::Up { db.string("UP_ONE_LEVEL") } else { e.name.clone() };
            out.push(Draw::Text { font: font.clone(), size: row_font, rect: tr, text, color, justify_h: Justify::Start, justify_v: Justify::Middle, shadow: None });
        }
        // Each slot's color button shows the player color.
        color_draws(tree, self.slots.iter().map(|s| s.color), out);
    }

    /// The map preview, where MinimapImage is.
    pub fn preview_draws(&self, tree: &FrameTree, out: &mut Vec<Draw>) {
        // The preview goes where MinimapImage is; a map without one (and a saved game)
        // shows Minimap-Unknown.
        // A campaign shows its own image.
        if let (Some(c), Some(r)) = (self.campaign.as_ref(), tree.get("MinimapImage").filter(|&i| tree.is_visible(i)).and_then(|i| tree.frames[i].rect)) {
            out.push(Draw::Image { texture: c.info.minimap_path.clone(), rect: r, uv: [0.0, 0.0, 1.0, 1.0], color: [1.0; 4], blend: w3_ui::Blend::Alpha, rotated: false });
        }
        if let (Some(s), Some(r)) = (self.summary.as_ref(), tree.get("MinimapImage").filter(|&i| tree.is_visible(i)).and_then(|i| tree.frames[i].rect)) {
            let texture = if s.preview.is_some() { MAP_PREVIEW.to_string() } else { "UI\\Widgets\\Glues\\Minimap-Unknown.blp".to_string() };
            out.push(Draw::Image { texture, rect: r, uv: [0.0, 0.0, 1.0, 1.0], color: [1.0; 4], blend: w3_ui::Blend::Alpha, rotated: false });
        }
    }
}

/// A map in the game's archives (a campaign mission), read for the loading screen.
pub fn summarize_from(chain: &w3_mpq::Chain, name: &str) -> Option<MapSummary> {
    let ar = w3_mpq::Archive::from_bytes(name, chain.read(name).ok()?).ok()?;
    summarize_archive(&ar, false)
}

/// A map file on disk, read for the loading screen.
pub fn summarize_path(path: &Path) -> Option<MapSummary> {
    summarize(path, false)
}

/// Reads a map's w3i, trigger strings, and optionally its preview image.
fn summarize(path: &Path, preview: bool) -> Option<MapSummary> {
    let ar = w3_mpq::Archive::open(path).ok()?;
    let mut s = summarize_archive(&ar, preview)?;
    s.signed = strongly_signed(path);
    Some(s)
}

/// Whether a map file is Blizzard's: it ends in a strong signature block ('NGIS' and 256
/// bytes) that holds for it under its own name (`w3_net::map::blizzard_signed`).
pub fn strongly_signed(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut tag = [0u8; 4];
    if !(f.seek(SeekFrom::End(-260)).is_ok() && f.read_exact(&mut tag).is_ok() && &tag == b"NGIS") {
        return false;
    }
    let (Ok(bytes), Some(name)) = (std::fs::read(path), path.file_name()) else { return false };
    w3_net::map::blizzard_signed(&bytes, &name.to_string_lossy())
}

fn summarize_archive(ar: &w3_mpq::Archive, preview: bool) -> Option<MapSummary> {
    let info = MapInfo::parse(&ar.read("war3map.w3i").ok()?).ok()?;
    let strings = ar.read("war3map.wts").ok().map(|b| w3_formats::map::parse_wts(&String::from_utf8_lossy(&b))).unwrap_or_default();
    let image = |name: &str| ar.read(name).ok().and_then(|b| w3_formats::blp::decode_texture(name, &b).ok()).and_then(|m| m.into_iter().next());
    // A map's own preview picture (war3mapPreview.tga, MiniRPG's title) is shown as it
    // is; otherwise its minimap with the icons of war3map.mmp.
    let custom = if preview { image("war3mapPreview.tga") } else { None };
    let icons = if preview && custom.is_none() { ar.read("war3map.mmp").map(|b| parse_mmp(&b)).unwrap_or_default() } else { Vec::new() };
    let preview = if preview { custom.or_else(|| image("war3mapMap.blp")) } else { None };
    Some(MapSummary { info, strings, preview, icons, signed: false })
}

/// war3map.mmp: a version, a count, then each icon's kind, x, y, and color.
fn parse_mmp(b: &[u8]) -> Vec<(i32, i32, i32, [u8; 4])> {
    let int = |o: usize| b.get(o..o + 4).map(|s| i32::from_le_bytes(s.try_into().unwrap()));
    let n = int(4).unwrap_or(0).max(0) as usize;
    (0..n).map_while(|i| Some((int(8 + i * 16)?, int(12 + i * 16)?, int(16 + i * 16)?, b.get(20 + i * 16..24 + i * 16)?.try_into().ok()?))).collect()
}

/// WorldEditData [WorldEditArt]'s minimap icon for each war3map.mmp kind
/// (FUN_6f70f090).
const PREVIEW_ICON_KEYS: [&str; 5] = ["MinimapIconGold", "MinimapIconNeutralBuilding", "MinimapIconStartLoc", "MinimapIconCreepCampSmall", "MinimapIconCreepCampLarge"];

/// The preview with the map's icons stamped on it, as the original loads a map's
/// preview (FUN_6f7069a0, FUN_6f70bb20, FUN_6f70ee70): each icon's texture taken at 16
/// by 16 (FUN_6f7259f0), tinted by its color unless white, and blended by its alpha over
/// the 16 pixels from 8 left of and above its point (that corner held inside the
/// image), so each start location shows in its player's color.
pub fn stamp_preview(image: &mut w3_formats::blp::Image, icons: &[(i32, i32, i32, [u8; 4])], world_edit: &w3_formats::profile::Profile, chain: &w3_mpq::Chain) {
    let mut textures: [Option<Vec<[u8; 4]>>; 5] = Default::default();
    for (k, t) in textures.iter_mut().enumerate() {
        let Some(path) = world_edit.get_str("WorldEditArt", PREVIEW_ICON_KEYS[k]) else { continue };
        let Some(m) = chain.read(&path).ok().and_then(|b| w3_formats::blp::decode_texture(&path, &b).ok()).and_then(|m| m.into_iter().next()) else { continue };
        if m.width == 0 || m.height == 0 {
            continue;
        }
        // (Gold mines' and neutral buildings' are 8 by 8, each texel taken twice.)
        *t = Some((0..256).map(|i| {
            let (x, y) = ((i % 16) as u32 * m.width / 16, (i / 16) as u32 * m.height / 16);
            let o = ((y * m.width + x) * 4) as usize;
            m.rgba[o..o + 4].try_into().unwrap()
        }).collect());
    }
    let (w, h) = (image.width as i32, image.height as i32);
    for &(kind, x, y, [b, g, r, a]) in icons {
        let Some(tex) = usize::try_from(kind).ok().and_then(|k| textures.get(k)).and_then(|t| t.as_ref()) else { continue };
        let (x0, y0) = ((x - 8).min(w).max(0), (y - 8).min(h).max(0));
        let white = [b, g, r, a] == [0xff; 4];
        for (i, t) in tex.iter().enumerate() {
            let (px, py) = (x0 + (i % 16) as i32, y0 + (i / 16) as i32);
            if px >= w || py >= h {
                continue;
            }
            let t = if white { *t } else { [(t[0] as u32 * r as u32 / 255) as u8, (t[1] as u32 * g as u32 / 255) as u8, (t[2] as u32 * b as u32 / 255) as u8, (t[3] as u32 * a as u32 / 255) as u8] };
            let alpha = t[3] as f32 / 255.0;
            let o = ((py * w + px) * 4) as usize;
            for c in 0..3 {
                image.rgba[o + c] = (t[c] as f32 * alpha + image.rgba[o + c] as f32 * (1.0 - alpha)) as u8;
            }
        }
    }
}

/// The run-time texture holding the selected map's preview.
pub const MAP_PREVIEW: &str = "@mappreview";
