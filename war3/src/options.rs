//! The player's options: what the original keeps in the registry under Warcraft III's
//! keys, every setting of game.dll's settings table (0x6fa7efe8: name, key, kind,
//! default), with its defaults.  Kept on disk in the user's data directory as a
//! registry file.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    // Gameplay.
    pub mousescroll: u32,
    pub mousescrolldisable: bool,
    pub keyscroll: u32,
    pub tooltips: bool,
    pub healthbars: bool,
    /// The port's own: health bars over the selection and every hurt unit.
    #[serde(rename = "healthbarsDamaged")]
    pub healthbars_damaged: bool,
    /// The port's own: a game played alone saves itself every five minutes
    /// (`AUTOSAVE_FILE`).
    pub autosave: bool,
    pub formationtoggle: bool,
    pub formations: bool,
    #[serde(rename = "allyFilter")]
    pub ally_filter: u32,
    #[serde(rename = "creepFilter")]
    pub creep_filter: bool,
    #[serde(rename = "terrainFilter")]
    pub terrain_filter: bool,
    pub subgrouporder: bool,
    pub customkeys: bool,
    pub netgameport: u32,
    #[serde(rename = "autosaveReplay")]
    pub autosave_replay: bool,
    /// The chat font chosen from UI\MiscUI.txt's [ChatFonts].
    pub chatsupport: u32,
    // Sound.
    pub sfx: bool,
    pub sfxvolume: u32,
    pub music: bool,
    pub musicvolume: u32,
    pub ambient: bool,
    pub movement: bool,
    pub unit: bool,
    pub subtitles: bool,
    pub environmental: bool,
    pub positional: bool,
    // Video.  The original picks the quality settings from the hardware the first time
    // it runs; the renderer here always draws everything, at the highest settings.
    pub gamma: u32,
    pub particles: u32,
    pub lights: u32,
    pub unitshadows: bool,
    pub occlusion: bool,
    /// The name typed on the Local Area Network screen (setting 0x41, String\userlocal,
    /// empty at first).
    #[serde(rename = "userlocal")]
    pub lanname: String,
    /// The chosen profile's name (Misc\campaignprofile).
    pub campaignprofile: String,
    /// The table's other settings, which this port keeps as they were (a DWORD's
    /// number, or a string), by name.
    #[serde(skip)]
    pub others: BTreeMap<String, serde_json::Value>,
}

impl Default for Options {
    fn default() -> Options {
        let mut o = Options {
            mousescroll: 50,
            mousescrolldisable: false,
            keyscroll: 50,
            tooltips: true,
            healthbars: false,
            healthbars_damaged: false,
            autosave: false,
            formationtoggle: true,
            formations: true,
            ally_filter: 1,
            creep_filter: true,
            terrain_filter: true,
            subgrouporder: false,
            customkeys: false,
            netgameport: 6112,
            autosave_replay: false,
            chatsupport: 0,
            sfx: true,
            sfxvolume: 100,
            music: true,
            musicvolume: 40,
            ambient: true,
            movement: true,
            unit: true,
            subtitles: false,
            environmental: true,
            positional: true,
            gamma: 30,
            particles: 1,
            lights: 1,
            unitshadows: true,
            occlusion: true,
            lanname: String::new(),
            campaignprofile: String::new(),
            others: BTreeMap::new(),
        };
        let typed = o.values();
        o.others = SETTINGS.iter().filter(|s| !typed.contains_key(s.0)).map(|s| (s.0.to_string(), default_value(s))).collect();
        o
    }
}

/// The registry key the original keeps its settings under (HKEY_CURRENT_USER).
const KEY: &str = "Software\\Blizzard Entertainment\\Warcraft III";

/// The keys below `KEY` the settings are kept in, by the table's key number
/// (0x6fa7efcc).
const KEYS: [&str; 6] = ["Video", "Sound", "Gameplay", "String", "Misc", "Map"];

/// game.dll's settings table (0x6fa7efe8, 79 rows of 16 bytes): each setting's value
/// name, key number (`KEYS`), whether it is a string (else a DWORD), and default.  The
/// original reads every one at start (FUN_6f041cc0 with 0x50) and writes every one at
/// exit and after its options menu's OK (FUN_6f042620 with 0x50).
const SETTINGS: [(&str, usize, bool, &str); 81] = [
    ("reswidth", 0, false, "800"),
    ("resheight", 0, false, "600"),
    ("colordepth", 0, false, "16"),
    ("adapter", 0, false, "0"),
    ("refreshrate", 0, false, "75"),
    ("gamma", 0, false, "30"),
    ("modeldetail", 0, false, "0"),
    ("animquality", 0, false, "1"),
    ("texquality", 0, false, "1"),
    ("miplevel", 0, false, "0"),
    ("texcolordepth", 0, false, "16"),
    ("particles", 0, false, "1"),
    ("lights", 0, false, "1"),
    ("lockfb", 0, false, "1"),
    ("unitshadows", 0, false, "1"),
    ("occlusion", 0, false, "1"),
    ("cinematicoverrides", 0, false, "0"),
    ("cinematicrefresh", 0, false, "75"),
    ("cinematicbpp", 0, false, "32"),
    ("cinematicwidth", 0, false, "800"),
    ("cinematicheight", 0, false, "600"),
    ("spellfilter", 0, false, "2"),
    ("maxfps", 0, false, "200"),
    ("provider", 1, false, "2"),
    ("positional", 1, false, "1"),
    ("environmental", 1, false, "1"),
    ("music", 1, false, "1"),
    ("musicvolume", 1, false, "40"),
    ("sfx", 1, false, "1"),
    ("sfxvolume", 1, false, "100"),
    ("ambient", 1, false, "1"),
    ("movement", 1, false, "1"),
    ("unit", 1, false, "1"),
    ("subtitles", 1, false, "0"),
    ("nomidi", 1, false, "0"),
    ("softwaremidi", 1, false, "1"),
    ("nosoundwarn", 1, false, "1"),
    ("donotusewaveout", 1, false, "0"),
    ("gamespeed", 2, false, "3"),
    ("mousescroll", 2, false, "50"),
    ("mousescrolldisable", 2, false, "0"),
    ("keyscroll", 2, false, "50"),
    ("tooltips", 2, false, "1"),
    ("healthbars", 2, false, "0"),
    ("formations", 2, false, "1"),
    ("formationtoggle", 2, false, "1"),
    ("herobar", 2, false, "1"),
    ("netgameport", 2, false, "6112"),
    ("inputsprocket", 2, false, "0"),
    ("ammtype", 2, false, "0"),
    ("ammstyles", 2, true, ""),
    ("ammmapprefs", 2, true, ""),
    ("ammmaphashes", 2, true, ""),
    ("ammrace", 2, false, "32"),
    ("customfilter", 2, false, "0"),
    ("custommask", 2, false, "0"),
    ("allyFilter", 2, false, "1"),
    ("creepFilter", 2, false, "1"),
    ("terrainFilter", 2, false, "1"),
    ("subgrouporder", 2, false, "0"),
    ("multiboardon", 2, false, "1"),
    ("customkeys", 2, false, "0"),
    ("schedrace", 2, false, "32"),
    ("autosaveReplay", 2, false, "0"),
    ("userbnet", 3, true, ""),
    ("userlocal", 3, true, ""),
    ("skirmish_V0", 5, true, ""),
    ("skirmish_V1", 5, true, ""),
    ("lan_V0", 5, true, ""),
    ("lan_V1", 5, true, ""),
    ("battlenet_V0", 5, true, ""),
    ("battlenet_V1", 5, true, ""),
    ("seenintromovie", 4, false, "0"),
    ("campaignprofile", 4, true, ""),
    ("clickedtourn", 4, false, "0"),
    ("clickedclan", 4, false, "0"),
    ("clickedladder", 4, false, "0"),
    ("clickedad", 4, false, "0"),
    ("chatsupport", 4, false, "0"),
    // The port's own settings, under Gameplay.
    ("healthbarsDamaged", 2, false, "0"),
    ("autosave", 2, false, "0"),
];

/// A setting's default as the values hold it.
fn default_value(s: &(&str, usize, bool, &str)) -> serde_json::Value {
    if s.2 { serde_json::Value::String(s.3.to_string()) } else { serde_json::Value::from(s.3.parse::<u32>().unwrap_or(0)) }
}

/// A registry file's string, quoted, and back.
fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn unquote(s: &str) -> String {
    s.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(s).replace("\\\"", "\"").replace("\\\\", "\\")
}

impl Options {
    /// The settings as the original keeps them: its registry keys and values, written as
    /// a registry file (REGEDIT4) under the user's data folder.
    fn path() -> Option<PathBuf> {
        Some(crate::data::data_root()?.join("Warcraft III.reg"))
    }

    pub fn load() -> Options {
        Self::path().and_then(|p| std::fs::read_to_string(p).ok()).map_or_else(Options::default, |text| Self::from_reg(&text))
    }

    pub fn store(&self) {
        let Some(path) = Self::path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, self.to_reg()) {
            log::warn!("writing {}: {e}", path.display());
        }
    }

    /// The settings this port uses, by name, as serde has them (numbers, flags, and
    /// strings).
    fn values(&self) -> serde_json::Map<String, serde_json::Value> {
        match serde_json::to_value(self) {
            Ok(serde_json::Value::Object(m)) => m,
            _ => Default::default(),
        }
    }

    /// Every setting, by name.
    fn all_values(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut v = self.values();
        v.extend(self.others.iter().map(|(k, v)| (k.clone(), v.clone())));
        v
    }

    /// The registry file: every setting of the table under its key (the keys in name
    /// order, as a registry export lists them, and the values in the table's), flags and
    /// numbers as DWORDs.
    fn to_reg(&self) -> String {
        let v = self.all_values();
        let mut out = String::from("REGEDIT4\r\n");
        let mut keys: Vec<(usize, &str)> = KEYS.iter().copied().enumerate().collect();
        keys.sort_by_key(|k| k.1);
        for (k, sec) in keys {
            out += &format!("\r\n[HKEY_CURRENT_USER\\{KEY}\\{sec}]\r\n");
            for name in SETTINGS.iter().filter(|s| s.1 == k).map(|s| s.0) {
                match v.get(name) {
                    Some(serde_json::Value::String(s)) => out += &format!("\"{name}\"={}\r\n", quote(s)),
                    Some(serde_json::Value::Bool(b)) => out += &format!("\"{name}\"=dword:{:08x}\r\n", *b as u32),
                    Some(serde_json::Value::Number(n)) => out += &format!("\"{name}\"=dword:{:08x}\r\n", n.as_u64().unwrap_or(0) as u32),
                    _ => {}
                }
            }
        }
        out
    }

    /// Reads a registry file; settings it lacks keep their defaults.
    fn from_reg(text: &str) -> Options {
        let mut v = Options::default().all_values();
        let mut section = String::new();
        for line in text.lines().map(str::trim) {
            if let Some(key) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = key.rsplit('\\').next().unwrap_or_default().to_string();
                continue;
            }
            let Some((name, value)) = line.split_once('=') else { continue };
            let name = name.trim_matches('"');
            let Some(s) = SETTINGS.iter().find(|s| KEYS[s.1].eq_ignore_ascii_case(&section) && s.0.eq_ignore_ascii_case(name)) else { continue };
            let new = if s.2 {
                serde_json::Value::String(unquote(value))
            } else {
                let Some(n) = value.strip_prefix("dword:").and_then(|h| u32::from_str_radix(h, 16).ok()) else { continue };
                match v.get(s.0) {
                    Some(serde_json::Value::Bool(_)) => serde_json::Value::Bool(n != 0),
                    _ => serde_json::Value::from(n),
                }
            };
            v.insert(s.0.to_string(), new);
        }
        let mut o: Options = serde_json::from_value(serde_json::Value::Object(v.clone())).unwrap_or_default();
        let typed = o.values();
        o.others = v.into_iter().filter(|(k, _)| !typed.contains_key(k)).collect();
        o
    }

    /// A string setting this port keeps without a field for it (the Map key's last
    /// setups), and its change.
    pub fn string(&self, name: &str) -> String {
        self.others.get(name).and_then(|v| v.as_str()).unwrap_or_default().to_string()
    }

    pub fn set_string(&mut self, name: &str, value: &str) {
        self.others.insert(name.to_string(), serde_json::Value::String(value.to_string()));
    }

    /// The scroll rate multipliers (keyboard, mouse): a setting of 0 to 100 is 0.5 to
    /// 1.5 times the camera's rate (game.dll FUN_6f363920 and FUN_6f363950).
    pub fn scroll_factors(&self) -> (f32, f32) {
        (self.keyscroll.min(100) as f32 / 100.0 + 0.5, self.mousescroll.min(100) as f32 / 100.0 + 0.5)
    }

    /// The sound effect and music volumes, 0 to 1.
    pub fn volumes(&self) -> (f32, f32) {
        let v = |on: bool, v: u32| if on { v.min(100) as f32 / 100.0 } else { 0.0 };
        (v(self.sfx, self.sfxvolume), v(self.music, self.musicvolume))
    }
}

/// The port's own options' checkboxes: (box, label, text).
pub const OWN_ROWS: [(&str, &str, &str); 2] = [
    ("HealthBarsDamagedCheckBox", "HealthBarsDamagedLabel", "Selected & hurt units"),
    ("AutosaveCheckBox", "AutosaveLabel", "Autosave (5 min)"),
];

/// Where one of `OWN_ROWS` goes on a page: `dx` right of a row's box, or under a row's.
#[derive(Clone, Copy)]
pub enum Place<'a> {
    Beside(&'a str, f32),
    Below(&'a str, f32),
}

/// Adds `OWN_ROWS` to an options page, those `places` names (in their order), as
/// checkboxes and labels like `like` (the pages' rows are full, so beside other rows or
/// in a line the page can spare).  Once per tree.
pub fn add_own_rows(tree: &mut w3_ui::FrameTree, db: &w3_ui::FrameDb, like: (&str, &str), places: &[Option<Place>]) {
    use w3_ui::FramePoint as P;
    if OWN_ROWS.iter().any(|r| tree.get(r.0).is_some()) {
        return;
    }
    // The page's own points first (a glue screen binds them after filling it).
    tree.bind_points();
    let Some(parent) = tree.get(like.0).and_then(|i| tree.frames[i].parent) else { return };
    let label_x = tree.get(like.1).and_then(|i| tree.frames[i].points.first().map(|p| p.x)).unwrap_or(0.01);
    for ((b, l, text), place) in OWN_ROWS.into_iter().zip(places) {
        let Some(place) = place else { continue };
        let row = match *place {
            Place::Beside(r, _) | Place::Below(r, _) => r,
        };
        if tree.get(row).is_none() || tree.create_like(db, like.0, parent, b, &["SetPoint"]).is_none() || tree.create_like(db, like.1, parent, l, &["SetPoint", "Text"]).is_none() {
            continue;
        }
        match *place {
            Place::Beside(r, dx) => tree.set_point(b, P::Left, r, P::Left, dx, 0.0),
            Place::Below(r, dy) => tree.set_point(b, P::TopLeft, r, P::BottomLeft, 0.0, dy),
        }
        tree.set_point(l, P::Left, b, P::Right, label_x, 0.0);
        tree.set_text(l, text);
    }
}

/// An own option's checkbox as the page shows it, or the option as it was where the page
/// has no such box.
pub fn own_checked(tree: &w3_ui::FrameTree, name: &str, was: bool) -> bool {
    if tree.get(name).is_some() { tree.checked(name) } else { was }
}

/// The game menu's options panels (CEscMenuOptionsPanel): their pages, and the
/// controls' values to and from the options.
pub mod panel {
    use w3_ui::{FrameDb, FrameTree};

    use super::Options;

    pub const PAGES: [&str; 5] = ["OptionsPanel", "GameplayPanel", "VideoPanel", "SoundPanel", "NetworkPanel"];

    /// Shows one page; the OK and Cancel buttons go with every page but the first.
    pub fn show(tree: &mut FrameTree, page: &str) {
        for p in PAGES {
            tree.set_visible(p, p == page);
        }
        tree.set_visible("BottomButtonPanel", page != "OptionsPanel");
        // Network options are for network games (vf55_6f3b1ea0 hides the button).
        tree.set_visible("NetworkButton", false);
    }

    /// The game speed's name (FUN_6f3ce3e0).
    pub fn speed_name(db: &FrameDb, speed: usize) -> String {
        db.string(["SLOW", "NORMAL", "FAST"].get(speed).copied().unwrap_or("UNKNOWN"))
    }

    pub struct Context {
        pub speed: usize,
        /// The difficulty of a campaign mission (shown only then).
        pub difficulty: Option<i32>,
        pub resolution: (u32, u32),
    }

    pub fn fill(tree: &mut FrameTree, db: &FrameDb, o: &Options, c: &Context) {
        // Gameplay.
        tree.set_value("GameSpeedSlider", c.speed as f32);
        tree.set_text("GameSpeedValue", &speed_name(db, c.speed));
        tree.set_value("MouseScrollSlider", o.mousescroll as f32);
        tree.set_checked("MouseScrollDisable", o.mousescrolldisable);
        tree.set_value("KeyScrollSlider", o.keyscroll as f32);
        tree.set_checked("TooltipsCheckBox", o.tooltips);
        tree.set_checked("SubgroupCheckBox", o.subgrouporder);
        tree.set_checked("FormationToggleCheckBox", o.formationtoggle);
        tree.set_checked("HealthBarsCheckBox", o.healthbars);
        // The game menu's page has one line to spare, the custom keys' (which this port
        // does not read): the health bars' own option goes there, autosave only on the
        // main menu's page.
        if tree.get("HealthBarsDamagedCheckBox").is_none() {
            super::add_own_rows(tree, db, ("HealthBarsCheckBox", "HealthBarsLabel"), &[Some(super::Place::Below("HealthBarsCheckBox", 0.0)), None]);
            for n in ["CustomKeysLabel", "CustomKeysValue"] {
                tree.set_visible(n, false);
            }
            if let Some(p) = tree.get("DifficultyLabel").and_then(|i| tree.frames[i].points.first().cloned()) {
                tree.set_point("DifficultyLabel", p.point, "HealthBarsDamagedCheckBox", p.relative_point, p.x, p.y);
            }
        }
        tree.set_checked("HealthBarsDamagedCheckBox", o.healthbars_damaged);
        tree.set_checked("AutosaveCheckBox", o.autosave);
        tree.layout();
        tree.set_text("CustomKeysValue", &db.string(if o.customkeys { "ON" } else { "OFF" }));
        for n in ["DifficultyLabel", "DifficultyValue"] {
            tree.set_visible(n, c.difficulty.is_some());
        }
        if let Some(d) = c.difficulty {
            tree.set_text("DifficultyValue", &db.string(["EASY", "NORMAL", "HARD"].get(d as usize).copied().unwrap_or("UNKNOWN")));
        }
        // Video.
        tree.set_value("GammaSlider", o.gamma as f32);
        for (menu, v) in [("EscOptionsParticlesMenu", o.particles as usize), ("EscOptionsLightsMenu", o.lights as usize), ("EscOptionsShadowsMenu", o.unitshadows as usize), ("EscOptionsOcclusionMenu", o.occlusion as usize)] {
            tree.set_selected(menu, v);
        }
        tree.set_text("ResolutionValue", &format!("{}x{}x32", c.resolution.0, c.resolution.1));
        for n in ["ModelDetailValue", "AnimQualityValue", "TextureQualityValue", "SpellFilterValue"] {
            tree.set_text(n, &db.string("HIGH"));
        }
        // Sound.
        tree.set_checked("SoundCheckBox", o.sfx);
        tree.set_value("SoundVolumeSlider", o.sfxvolume as f32);
        tree.set_checked("MusicCheckBox", o.music);
        tree.set_value("MusicVolumeSlider", o.musicvolume as f32);
        tree.set_checked("AmbientCheckBox", o.ambient);
        tree.set_checked("MovementCheckBox", o.movement);
        tree.set_checked("UnitCheckBox", o.unit);
        tree.set_checked("SubtitlesCheckBox", o.subtitles);
        tree.set_checked("EnviroCheckBox", o.environmental);
        tree.set_checked("PositionalCheckBox", o.positional);
        sync(tree);
    }

    /// Controls that follow others: the volume sliders their checkboxes, the mouse
    /// scroll slider its disable box.
    pub fn sync(tree: &mut FrameTree) {
        let sfx = tree.checked("SoundCheckBox");
        tree.set_enabled("SoundVolumeSlider", sfx);
        let music = tree.checked("MusicCheckBox");
        tree.set_enabled("MusicVolumeSlider", music);
        let mouse = !tree.checked("MouseScrollDisable");
        tree.set_enabled("MouseScrollSlider", mouse);
    }

    /// The options as the page shows them, and the game speed chosen.
    pub fn read(tree: &FrameTree, page: &str, o: &mut Options) -> Option<usize> {
        let v = |n: &str| tree.value(n).round().max(0.0) as u32;
        match page {
            "GameplayPanel" => {
                o.mousescroll = v("MouseScrollSlider");
                o.mousescrolldisable = tree.checked("MouseScrollDisable");
                o.keyscroll = v("KeyScrollSlider");
                o.tooltips = tree.checked("TooltipsCheckBox");
                o.subgrouporder = tree.checked("SubgroupCheckBox");
                o.formationtoggle = tree.checked("FormationToggleCheckBox");
                o.healthbars = tree.checked("HealthBarsCheckBox");
                o.healthbars_damaged = super::own_checked(tree, "HealthBarsDamagedCheckBox", o.healthbars_damaged);
                o.autosave = super::own_checked(tree, "AutosaveCheckBox", o.autosave);
                return Some(v("GameSpeedSlider") as usize);
            }
            "VideoPanel" => {
                o.gamma = v("GammaSlider");
                let sel = |n: &str| tree.get(n).map_or(0, |i| tree.frames[i].selected) as u32;
                o.particles = sel("EscOptionsParticlesMenu");
                o.lights = sel("EscOptionsLightsMenu");
                o.unitshadows = sel("EscOptionsShadowsMenu") != 0;
                o.occlusion = sel("EscOptionsOcclusionMenu") != 0;
            }
            "SoundPanel" => {
                o.sfx = tree.checked("SoundCheckBox");
                o.sfxvolume = v("SoundVolumeSlider");
                o.music = tree.checked("MusicCheckBox");
                o.musicvolume = v("MusicVolumeSlider");
                o.ambient = tree.checked("AmbientCheckBox");
                o.movement = tree.checked("MovementCheckBox");
                o.unit = tree.checked("UnitCheckBox");
                o.subtitles = tree.checked("SubtitlesCheckBox");
                o.environmental = tree.checked("EnviroCheckBox");
                o.positional = tree.checked("PositionalCheckBox");
            }
            _ => {}
        }
        None
    }
}

/// The main menu's options (COptionsMenu, OptionsMenu.fdf): the Gameplay, Video, and
/// Sound panels, chosen by their buttons, with OK and Cancel.
pub mod menu {
    use w3_ui::{FrameDb, FrameTree};

    use super::Options;

    pub const PANELS: [&str; 3] = ["GameplayPanel", "VideoPanel", "SoundPanel"];

    /// The video menus whose quality the renderer does not vary: shown at High.
    const FIXED_HIGH: [&str; 4] = ["ModelDetailMenu", "AnimQualityMenu", "TextureQualityMenu", "SpellFilterMenu"];

    /// Puts the options in the controls (FUN_6f2b2c50 and its kin).  No panel shows and
    /// OK waits until a panel is chosen.
    pub fn fill(tree: &mut FrameTree, db: &FrameDb, o: &Options, resolution: (u32, u32)) {
        for p in PANELS {
            tree.set_visible(p, false);
        }
        tree.set_enabled("OKButton", false);
        tree.set_visible("OptionsConfirmDialog", false);
        // Chat support shows only with [ChatFonts] ChatFontEnabled set, listing its
        // ChatFontDisplayName<n>.
        let fonts = &db.misc_ui;
        let chat = fonts.get_str("ChatFonts", "ChatFontEnabled").is_some_and(|v| v.trim() != "0");
        for n in ["ChatSupportMenu", "ChatSupportInfoText", "ChatSupportLabel", "ChatSupportBackdrop"] {
            tree.set_visible(n, chat);
        }
        if chat {
            let count = fonts.get_str("ChatFonts", "ChatFontCount").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
            let names: Vec<String> = (0..count).map(|k| fonts.get_str("ChatFonts", &format!("ChatFontDisplayName{k}")).unwrap_or_default()).collect();
            let sel = (o.chatsupport as usize).min(names.len().saturating_sub(1));
            tree.set_items("ChatSupportMenu", names, sel);
        }
        // Gameplay.
        tree.set_value("MouseScrollSlider", o.mousescroll as f32);
        tree.set_checked("MouseScrollDisableCheckBox", o.mousescrolldisable);
        tree.set_value("KeyScrollSlider", o.keyscroll as f32);
        tree.set_checked("TooltipsCheckBox", o.tooltips);
        tree.set_checked("HealthBarsCheckBox", o.healthbars);
        tree.set_checked("SubgroupCheckBox", o.subgrouporder);
        tree.set_checked("FormationToggleCheckBox", o.formationtoggle);
        tree.set_checked("CustomKeysCheckBox", o.customkeys);
        tree.set_checked("AutosaveReplayCheckBox", o.autosave_replay);
        super::add_own_rows(tree, db, ("HealthBarsCheckBox", "HealthBarsLabel"), &[Some(super::Place::Beside("HealthBarsCheckBox", 0.215)), Some(super::Place::Beside("AutosaveReplayCheckBox", 0.215))]);
        tree.set_checked("HealthBarsDamagedCheckBox", o.healthbars_damaged);
        tree.set_checked("AutosaveCheckBox", o.autosave);
        tree.set_text("GamePortEditBox", &o.netgameport.to_string());
        // Video: the display's one resolution (FUN_6f2ab650's "%dx%dx%d").
        tree.set_value("GammaSlider", o.gamma as f32);
        tree.set_items("ResolutionMenu", vec![format!("{}x{}x{}", resolution.0, resolution.1, 32)], 0);
        tree.set_enabled("ResolutionMenu", false);
        for n in FIXED_HIGH {
            tree.set_selected(n, 2);
            tree.set_enabled(n, false);
        }
        tree.set_selected("ParticlesMenu", o.particles as usize);
        tree.set_selected("LightsMenu", o.lights as usize);
        tree.set_selected("ShadowsMenu", o.unitshadows as usize);
        tree.set_selected("OcclusionMenu", o.occlusion as usize);
        // Sound.  There is one sound system, so no provider to choose.
        tree.set_checked("SoundCheckBox", o.sfx);
        tree.set_value("SoundVolumeSlider", o.sfxvolume as f32);
        tree.set_checked("MusicCheckBox", o.music);
        tree.set_value("MusicVolumeSlider", o.musicvolume as f32);
        tree.set_checked("AmbientCheckBox", o.ambient);
        tree.set_checked("MovementCheckBox", o.movement);
        tree.set_checked("UnitCheckBox", o.unit);
        tree.set_checked("SubtitlesCheckBox", o.subtitles);
        tree.set_checked("EnviroCheckBox", o.environmental);
        tree.set_checked("PositionalCheckBox", o.positional);
        tree.set_enabled("ProviderMenu", false);
        sync(tree);
    }

    /// Controls that follow others: the volume sliders their checkboxes (FUN_6f2b5e60,
    /// FUN_6f2b62c0), the mouse scroll slider its disable box.
    pub fn sync(tree: &mut FrameTree) {
        let sfx = tree.checked("SoundCheckBox");
        tree.set_enabled("SoundVolumeSlider", sfx);
        let music = tree.checked("MusicCheckBox");
        tree.set_enabled("MusicVolumeSlider", music);
        let mouse = !tree.checked("MouseScrollDisableCheckBox");
        tree.set_enabled("MouseScrollSlider", mouse);
    }

    /// Shows a panel; choosing one lets OK be pressed (COptionsMenu vf3 cases 0 to 2).
    pub fn show(tree: &mut FrameTree, panel: usize) {
        for (k, p) in PANELS.iter().enumerate() {
            tree.set_visible(p, k == panel);
        }
        tree.set_enabled("OKButton", true);
    }

    /// The options as the controls show them.
    pub fn read(tree: &FrameTree, o: &mut Options) {
        let v = |n: &str| tree.value(n).round().max(0.0) as u32;
        let sel = |n: &str| tree.get(n).map_or(0, |i| tree.frames[i].selected) as u32;
        o.mousescroll = v("MouseScrollSlider");
        o.mousescrolldisable = tree.checked("MouseScrollDisableCheckBox");
        o.keyscroll = v("KeyScrollSlider");
        o.tooltips = tree.checked("TooltipsCheckBox");
        o.healthbars = tree.checked("HealthBarsCheckBox");
        o.healthbars_damaged = super::own_checked(tree, "HealthBarsDamagedCheckBox", o.healthbars_damaged);
        o.autosave = super::own_checked(tree, "AutosaveCheckBox", o.autosave);
        o.subgrouporder = tree.checked("SubgroupCheckBox");
        o.formationtoggle = tree.checked("FormationToggleCheckBox");
        o.customkeys = tree.checked("CustomKeysCheckBox");
        o.autosave_replay = tree.checked("AutosaveReplayCheckBox");
        if let Some(port) = tree.get("GamePortEditBox").and_then(|i| tree.frames[i].text.as_deref()?.trim().parse().ok()) {
            o.netgameport = port;
        }
        o.chatsupport = sel("ChatSupportMenu");
        o.gamma = v("GammaSlider");
        o.particles = sel("ParticlesMenu");
        o.lights = sel("LightsMenu");
        o.unitshadows = sel("ShadowsMenu") != 0;
        o.occlusion = sel("OcclusionMenu") != 0;
        o.sfx = tree.checked("SoundCheckBox");
        o.sfxvolume = v("SoundVolumeSlider");
        o.music = tree.checked("MusicCheckBox");
        o.musicvolume = v("MusicVolumeSlider");
        o.ambient = tree.checked("AmbientCheckBox");
        o.movement = tree.checked("MovementCheckBox");
        o.unit = tree.checked("UnitCheckBox");
        o.subtitles = tree.checked("SubtitlesCheckBox");
        o.environmental = tree.checked("EnviroCheckBox");
        o.positional = tree.checked("PositionalCheckBox");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Settings go to the registry file and back as they were.
    #[test]
    fn settings_keep_through_the_registry_file() {
        let o = Options { mousescroll: 70, healthbars: true, musicvolume: 12, chatsupport: 2, lanname: "Jack \"J\"".into(), ally_filter: 2, creep_filter: false, terrain_filter: false, formations: false, ..Default::default() };
        let reg = o.to_reg();
        assert!(reg.contains("[HKEY_CURRENT_USER\\Software\\Blizzard Entertainment\\Warcraft III\\Gameplay]"));
        assert!(reg.contains("\"mousescroll\"=dword:00000046"));
        assert!(reg.contains("\"allyFilter\"=dword:00000002"));
        assert!(reg.contains("\"creepFilter\"=dword:00000000"));
        assert!(reg.contains("\"terrainFilter\"=dword:00000000"));
        let back = Options::from_reg(&reg);
        assert_eq!(back, o);
    }

    /// The defaults are the table's, every one of its settings is kept, and those this
    /// port has no use for go back as they came.
    #[test]
    fn every_setting_keeps_with_the_tables_defaults() {
        let d = Options::default().all_values();
        assert_eq!(d.len(), SETTINGS.len());
        for s in &SETTINGS {
            let v = match &d[s.0] {
                serde_json::Value::Bool(b) => (*b as u32).to_string(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::String(t) => t.clone(),
                _ => unreachable!(),
            };
            assert_eq!(v, s.3, "{}", s.0);
        }
        let text = "REGEDIT4\r\n\r\n[HKEY_CURRENT_USER\\Software\\Blizzard Entertainment\\Warcraft III\\Map]\r\n\"skirmish_V1\"=\"Maps\\\\FrozenThrone\\\\(2)EchoIsles.w3x\"\r\n\r\n[HKEY_CURRENT_USER\\Software\\Blizzard Entertainment\\Warcraft III\\Gameplay]\r\n\"gamespeed\"=dword:00000002\r\n";
        let o = Options::from_reg(text);
        assert_eq!(o.string("skirmish_V1"), "Maps\\FrozenThrone\\(2)EchoIsles.w3x");
        assert_eq!(o.others["gamespeed"], serde_json::Value::from(2));
        assert_eq!(Options::from_reg(&o.to_reg()), o);
    }
}
