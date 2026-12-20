//! Game data: the archive stack and the shared text and SLK tables loaded from it.
//!
//! The layering mirrors game.dll 1.27b (FUN_6f03df20, FUN_6f03e070, FUN_6f046800):
//! `War3.mpq` (priority 0) and `War3x.mpq` (1) are always mounted, then `War3xLocal.mpq`
//! (3) and `War3Patch.mpq` (8).  When a game starts, the `Melee_V<n>` or `Custom_V<n>`
//! folder of War3x, War3xLocal, and War3Patch is mounted above them at priorities 9-12,
//! where `n` is 0 for Reign of Chaos and 1 for The Frozen Throne.  A map's tileset
//! archive, `<letter>.mpq` found in those (War3x's over War3's), is mounted at 6 while
//! it plays (FUN_6f78c570): its cliffs, water, ground splats, and some units' textures.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, bail};
use w3_formats::profile::Profile;
use w3_formats::slk::Table;
use w3_mpq::{Archive, Chain};

/// The two game versions game.dll distinguishes (`DAT_6fcd52f0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    ReignOfChaos = 0,
    FrozenThrone = 1,
}

/// Rule sets selected per game (`PTR_s_Melee_6fcd5050`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataSet {
    Melee = 0,
    Custom = 1,
}

impl DataSet {
    fn folder(self) -> &'static str {
        match self {
            DataSet::Melee => "Melee",
            DataSet::Custom => "Custom",
        }
    }
}

const PRIORITY_DATA_SET: [i32; 4] = [9, 10, 11, 12];
/// The map's tileset archive (FUN_6f78c570 opens "%c.mpq" at 6).
const PRIORITY_TILESET: i32 = 6;
/// Maps are mounted above everything else.
pub const PRIORITY_MAP: i32 = 100;
/// A custom campaign's archive: under its maps, over the game's data.
pub const PRIORITY_CAMPAIGN: i32 = 50;

pub struct GameData {
    pub dir: PathBuf,
    pub version: Version,
    pub chain: Arc<Chain>,
    war3x: Option<Arc<Archive>>,
    war3x_local: Option<Arc<Archive>>,
    patch: Option<Arc<Archive>>,
    pub misc: Profile,
    /// The player's profile (campaign progress and saved game caches), kept on disk
    /// in the original's files (`load_persist`, `save_profile`).
    pub persist: std::rc::Rc<std::cell::RefCell<w3_game::persist::Persist>>,
    /// Whether the next game is a campaign mission (it takes the profile's difficulty).
    pub campaign_game: std::cell::Cell<bool>,
    /// The game setup's advanced options for the next game (crate::advanced).
    pub setup_flags: std::cell::Cell<u32>,
    /// The seed the next game starts its generators from (a network game's slot table's;
    /// for one played alone, `tick_count` as its setup began).
    pub setup_seed: std::cell::Cell<u32>,
}

/// The player profiles, as the original keeps them: a folder each in `Save` holding its
/// Campaigns.w3p, named by that file's PlayerName (FUN_6f244450 by way of FUN_6f228e00;
/// FUN_6f22b790 makes the first free `Save\ProfileN`), the chosen one's name in the
/// registry's Misc\campaignprofile.
#[derive(Clone, Debug, Default)]
pub struct Profiles {
    pub entries: Vec<ProfileEntry>,
    /// The chosen profile, by position.
    pub current: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct ProfileEntry {
    pub name: String,
    /// Its folder under the user's data directory.
    pub dir: String,
}

/// The longest profile name (NewProfileEditBox's limit, FUN_6f104350 with 15).
pub const PROFILE_NAME_MAX: usize = 15;

/// The profile a map loaded directly (-loadfile) is played with, made when missing: the
/// World Editor's "Test Map - Player Profile" setting, whose default this is (its
/// table at 0x6fb817a8; FUN_6f2e2850 chooses it with FUN_6f247560).
pub const TEST_PROFILE: &str = "WorldEdit";

/// The user's data folder when the command line names one (`--userdir`), and the map
/// folders listed beside the game's own Maps (`--maps`).
static USER_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
static EXTRA_MAPS: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();

/// Keeps the profiles, settings, saves, replays, and captures in `dir` instead of the
/// platform's data folder (a launcher's per-account folder, an Android app's own storage).
pub fn set_user_dir(dir: PathBuf) {
    let _ = USER_DIR.set(dir);
}

/// More folders of maps: each one's contents list in the Maps folder's top level, and a
/// map path from the game's folder ("Maps\\x\\y.w3x") is found in them too.
pub fn set_extra_maps(dirs: Vec<PathBuf>) {
    let _ = EXTRA_MAPS.set(dirs.into_iter().filter(|d| d.is_dir()).collect());
}

pub fn extra_maps() -> &'static [PathBuf] {
    EXTRA_MAPS.get().map_or(&[], |v| v.as_slice())
}

/// A path under "Maps" from the game's folder (backslashes), found in an extra map folder
/// when the game's own folder lacks it.
pub fn extra_map_file(game_path: &str) -> Option<PathBuf> {
    let rel = game_path.replace('\\', "/");
    let mut parts = rel.split('/');
    if !parts.next()?.eq_ignore_ascii_case("Maps") {
        return None;
    }
    let rest: Vec<&str> = parts.collect();
    extra_maps().iter().map(|d| rest.iter().fold(d.clone(), |p, c| p.join(c))).find(|p| p.is_file())
}

/// A file in an extra map folder as its path from the game's folder ("Maps\\…").
pub fn extra_game_path(file: &std::path::Path) -> Option<String> {
    extra_maps().iter().find_map(|d| file.strip_prefix(d).ok()).map(|rel| {
        std::iter::once("Maps".to_string()).chain(rel.components().map(|c| c.as_os_str().to_string_lossy().to_string())).collect::<Vec<_>>().join("\\")
    })
}

pub fn data_root() -> Option<PathBuf> {
    if let Some(d) = USER_DIR.get() {
        return Some(d.clone());
    }
    Some(dirs::data_dir()?.join("rustcraft3"))
}

impl Profiles {
    /// The profiles: each folder in `Save` with a Campaigns.w3p naming a player
    /// (FUN_6f228e00), in the folders' order (provisional: by name, ignoring case, as
    /// Windows lists them), and the chosen one by the registry's name; when that names
    /// none of them, the first (FUN_6f247560 makes the first current).
    pub fn load() -> Profiles {
        let Some(save) = data_root().map(|r| r.join("Save")) else { return Profiles::default() };
        let Ok(rd) = std::fs::read_dir(&save) else { return Profiles::default() };
        let mut entries: Vec<ProfileEntry> = rd
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .filter_map(|e| {
                let folder = e.file_name().to_string_lossy().to_string();
                let w3p = std::fs::read_to_string(e.path().join("Campaigns.w3p")).ok()?;
                let name = crate::w3p::W3p::parse(&w3p).player_name()?.to_string();
                Some(ProfileEntry { name, dir: format!("Save\\{folder}") })
            })
            .collect();
        entries.sort_by_key(|e| e.dir.to_ascii_uppercase());
        let chosen = crate::options::Options::load().campaignprofile;
        let current = entries.iter().position(|e| e.name.eq_ignore_ascii_case(&chosen)).or((!entries.is_empty()).then_some(0));
        Profiles { entries, current }
    }

    /// The chosen one's name goes to the registry, as the original keeps it.
    pub fn store(&self) {
        let mut o = crate::options::Options::load();
        o.campaignprofile = self.current().map(|p| p.name.clone()).unwrap_or_default();
        o.store();
    }

    /// Chooses the profile of a name, made when there is none (FUN_6f247560 with its
    /// second argument set), and keeps the choice.
    pub fn choose(name: &str) {
        let mut p = Profiles::load();
        match p.find(name) {
            Some(k) => p.current = Some(k),
            None => {
                p.add(name);
            }
        }
        p.store();
    }

    pub fn current(&self) -> Option<&ProfileEntry> {
        self.entries.get(self.current?)
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.name.eq_ignore_ascii_case(name))
    }

    /// Adds a profile in the first free `Save\ProfileN` and chooses it; its
    /// Campaigns.w3p names it until its progress is first saved.
    pub fn add(&mut self, name: &str) -> usize {
        let root = data_root();
        let free = |n: &u32| !self.entries.iter().any(|e| e.dir == format!("Save\\Profile{n}")) && !root.as_ref().is_some_and(|r| r.join("Save").join(format!("Profile{n}")).exists());
        let n = (1..).find(free).unwrap();
        let dir = format!("Save\\Profile{n}");
        if let Some(d) = root.map(|r| r.join("Save").join(format!("Profile{n}"))) {
            let _ = std::fs::create_dir_all(&d);
            let mut w = crate::w3p::W3p::default();
            w.sections.push(("Campaign1".into(), vec![("PlayerName".into(), name.to_string())]));
            let _ = std::fs::write(d.join("Campaigns.w3p"), w.to_text());
        }
        self.entries.push(ProfileEntry { name: name.to_string(), dir });
        self.current = Some(self.entries.len() - 1);
        self.entries.len() - 1
    }

    /// Removes a profile and its folder's progress.
    pub fn remove(&mut self, k: usize) {
        if k >= self.entries.len() {
            return;
        }
        let e = self.entries.remove(k);
        if !e.dir.is_empty() {
            if let Some(d) = data_root().map(|r| r.join(e.dir.replace('\\', "/"))) {
                let _ = std::fs::remove_dir_all(d);
            }
        }
        self.current = match self.current {
            Some(c) if c == k => None,
            Some(c) if c > k => Some(c - 1),
            c => c,
        };
    }
}

/// The current profile's folder.
fn profile_dir() -> Option<PathBuf> {
    let p = Profiles::load();
    let dir = p.current()?.dir.clone();
    Some(data_root()?.join(dir.replace('\\', "/")))
}

/// Where games played alone are saved (from the game menu, and quick saves) and the
/// saved game caches kept: the current profile's folder, `Save\ProfileN`, or without a
/// profile `Save\WorldEdit` (FUN_6f2bfc90, FUN_6f237f60).
pub fn save_dir() -> Option<PathBuf> {
    profile_dir().or_else(|| Some(data_root()?.join("Save").join("WorldEdit")))
}

/// The folder a game's script names its saved games in (SaveGame, LoadGame,
/// SaveGameExists, CopySaveGame, RenameSaveDirectory, and RemoveSaveDirectory;
/// FUN_6f1fffd0): `CustomSaves\<name>` in the saved games' folder, the name the custom
/// campaign's file's (FUN_6f1e0a30) or else the map's, without its folders or
/// extension; for a map from the game's own archives (game type bit 8, set by
/// FUN_6f03e1a0 for the campaigns' maps) the saved games' folder itself.
pub fn script_save_dir(in_game_archives: bool, custom_campaign: Option<&str>, map_path: &str) -> Option<PathBuf> {
    let dir = save_dir()?;
    if in_game_archives && custom_campaign.is_none() {
        return Some(dir);
    }
    let file = map_path.rsplit(['\\', '/']).next().unwrap_or_default();
    let name = custom_campaign.map_or_else(|| file.rsplit_once('.').map_or(file, |(stem, _)| stem), |c| c);
    Some(dir.join("CustomSaves").join(name))
}

/// A custom campaign's file in the current profile's folder (FUN_6f2325c0).
fn custom_campaign_path(name: &str) -> Option<PathBuf> {
    Some(profile_dir()?.join(format!("{name}.w3p")))
}

/// What the current profile keeps for a custom campaign, from its file: its file name
/// without its extension, and its war3campaign.w3f's campaign version.
pub fn load_custom_campaign(name: &str, version: u32) -> w3_game::persist::CustomCampaign {
    let mut c = w3_game::persist::CustomCampaign { name: name.to_string(), version, ..Default::default() };
    if let Some(text) = custom_campaign_path(name).and_then(|p| std::fs::read_to_string(p).ok()) {
        crate::w3p::take_custom(&text, &mut c);
    }
    c
}

/// Writes what the profile keeps for a custom campaign to its file, with what else the
/// file held (none without a profile: FUN_6f219630 finds no file).
pub fn save_custom_campaign(c: &w3_game::persist::CustomCampaign) {
    let Some(path) = custom_campaign_path(&c.name) else { return };
    let text = crate::w3p::put_custom(&std::fs::read_to_string(&path).unwrap_or_default(), c);
    if let Err(e) = std::fs::write(&path, text) {
        log::warn!("saving {}: {e}", path.display());
    }
}

/// Where replays live (the original's Replay folder).
pub fn replay_dir() -> Option<PathBuf> {
    Some(data_root()?.join("Replay"))
}

/// Where screen captures go (the original's Screenshots).
pub fn screenshot_dir() -> Option<PathBuf> {
    Some(data_root()?.join("Screenshots"))
}

/// Where maps' preload files are written and read (the original's CustomMapData).
pub fn custom_map_data_dir() -> Option<PathBuf> {
    Some(data_root()?.join("CustomMapData"))
}

/// Where network games are saved (the original's Save\Multiplayer, FUN_6f2bfc90).
pub fn multiplayer_save_dir() -> Option<PathBuf> {
    Some(data_root()?.join("Save").join("Multiplayer"))
}

/// The current profile's progress, from the original's files alone (a fresh one at
/// Normal difficulty when it has none): the campaigns, menu race, tutorial, and
/// difficulty from Campaigns.w3p, and the saved game caches from Campaigns.w3v.
pub fn load_persist(version: Version, chain: &Chain) -> w3_game::persist::Persist {
    let mut p = w3_game::persist::Persist { difficulty: 1, ..Default::default() };
    if let Some(w) = profile_dir().and_then(|d| std::fs::read_to_string(d.join("Campaigns.w3p")).ok()) {
        let w = crate::w3p::W3p::parse(&w);
        // A file with no progress yet (a profile just made) or a broken Magic leaves
        // a fresh profile's.
        if w.has_progress(version as u32) && !w.take(version as u32, &campaign_names(chain, version), &mut p) {
            log::warn!("Campaigns.w3p: its Magic does not match; no progress taken");
        }
    }
    // The saved game caches from Campaigns.w3v (or from the one W3_CAMPAIGNS_W3V names:
    // another profile's, to compare a save with the original's).
    let w3v = std::env::var_os("W3_CAMPAIGNS_W3V").map(PathBuf::from).or_else(|| Some(save_dir()?.join("Campaigns.w3v")));
    if let Some(b) = w3v.and_then(|p| std::fs::read(p).ok()) {
        match w3_formats::w3v::Caches::parse(&b) {
            Ok(c) => p.take_caches_w3v(&c),
            Err(e) => log::warn!("Campaigns.w3v: {e}; no caches taken"),
        }
    }
    p
}

/// The campaigns as CampaignList (the data set's campaign strings) names them: their
/// places and names, the empty entries left out.
pub fn campaign_names(chain: &Chain, version: Version) -> Vec<(usize, String)> {
    let file = if version == Version::ReignOfChaos { "UI\\CampaignStrings.txt" } else { "UI\\CampaignStrings_exp.txt" };
    let p = w3_formats::profile::Profile::parse(&chain.read_string(file).unwrap_or_default());
    p.get_list("Index", "CampaignList").iter().map(|s| s.trim().trim_matches('"').to_string()).enumerate().filter(|(_, s)| !s.is_empty()).collect()
}

fn open_optional(dir: &Path, name: &str) -> anyhow::Result<Option<Arc<Archive>>> {
    // Archive names are matched case-insensitively, as on the original's file system.
    let Some(path) = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(name)))
    else {
        return Ok(None);
    };
    let a = Archive::open(&path).with_context(|| format!("opening {}", path.display()))?;
    log::info!("mounted {}", path.display());
    Ok(Some(Arc::new(a)))
}

impl GameData {
    /// The map a saved game is on: its path from the game's folder, or a file outside
    /// it as the port named it.
    pub fn map_of_save(&self, save: &w3_formats::w3z::SaveGame) -> std::path::PathBuf {
        let path = std::path::PathBuf::from(&save.map);
        if path.is_file() {
            return path;
        }
        Some(self.dir.join(save.map.replace('\\', "/"))).filter(|p| p.is_file()).or_else(|| extra_map_file(&save.map)).unwrap_or(path)
    }

    pub fn open(dir: &Path, classic: bool) -> anyhow::Result<GameData> {
        let chain = Arc::new(Chain::new());
        let Some(war3) = open_optional(dir, "War3.mpq")? else {
            bail!("War3.mpq not found in {}", dir.display());
        };
        chain.mount(war3, None, 0);
        let war3x = open_optional(dir, "War3X.mpq")?;
        if let Some(a) = &war3x {
            chain.mount(a.clone(), None, 1);
        }
        let war3x_local = open_optional(dir, "War3XLocal.mpq")?;
        if let Some(a) = &war3x_local {
            chain.mount(a.clone(), None, 3);
        }
        let patch = open_optional(dir, "War3Patch.mpq")?;
        if let Some(a) = &patch {
            chain.mount(a.clone(), None, 8);
        }
        // FUN_6f046800: the expansion is used when installed unless -classic is given.
        let version = if classic || war3x.is_none() { Version::ReignOfChaos } else { Version::FrozenThrone };
        let misc = Profile::parse(&chain.read_string("UI\\MiscData.txt").unwrap_or_default());
        let persist = load_persist(version, &chain);
        let data = GameData { dir: dir.to_path_buf(), version, chain, war3x, war3x_local, patch, misc, persist: std::rc::Rc::new(std::cell::RefCell::new(persist)), campaign_game: std::cell::Cell::new(false), setup_flags: std::cell::Cell::new(crate::advanced::DEFAULT_FLAGS), setup_seed: std::cell::Cell::new(0) };
        data.select_data_set(DataSet::Melee);
        Ok(data)
    }

    /// Writes the profile to the original's files: Campaigns.w3p (this data set's
    /// section; the other's kept) in the profile's folder, and the saved game caches as
    /// Campaigns.w3v beside the saved games (without a profile, Save\WorldEdit's).
    pub fn save_profile(&self) {
        let persist = self.persist.borrow();
        if let Some(dir) = profile_dir() {
            let _ = std::fs::create_dir_all(&dir);
            let w3p = dir.join("Campaigns.w3p");
            let mut w = crate::w3p::W3p::parse(&std::fs::read_to_string(&w3p).unwrap_or_default());
            let name = Profiles::load().current().map(|p| p.name.clone()).unwrap_or_default();
            w.put(self.version as u32, &campaign_names(&self.chain, self.version), &name, &persist);
            if let Err(e) = std::fs::write(&w3p, w.to_text()) {
                log::warn!("saving {}: {e}", w3p.display());
            }
        }
        if let (false, Some(dir)) = (persist.caches.is_empty(), save_dir()) {
            let _ = std::fs::create_dir_all(&dir);
            let w3v = dir.join("Campaigns.w3v");
            if let Err(e) = std::fs::write(&w3v, persist.caches_w3v().to_bytes(self.version != Version::ReignOfChaos)) {
                log::warn!("saving {}: {e}", w3v.display());
            }
        }
    }

    /// Mounts the rule-set folders for a game (FUN_6f03e070).
    pub fn select_data_set(&self, set: DataSet) {
        for p in PRIORITY_DATA_SET {
            self.chain.unmount(p);
        }
        let folder = format!("{}_V{}", set.folder(), self.version as u32);
        // With the expansion installed the folders come from War3x, War3xLocal, and
        // War3Patch (mounted twice, at 11 and 12, as the original does).
        let sources = [&self.war3x, &self.war3x_local, &self.patch, &self.patch];
        for (src, prio) in sources.into_iter().zip(PRIORITY_DATA_SET) {
            if let Some(a) = src {
                self.chain.mount(a.clone(), Some(&folder), prio);
            }
        }
    }

    /// Mounts the tileset archive of a map's w3i tileset letter, found among the
    /// archives mounted (measured: the original opens J.mpq for a map whose w3i says J,
    /// and draws its water and cliffs from it, where a map whose w3e alone says J draws
    /// Lordaeron's; with J.mpq's water missing from ours, Dalaran Ruins water showed the
    /// generic blue).
    pub fn select_tileset(&self, tileset: u8) {
        self.chain.unmount(PRIORITY_TILESET);
        let name = format!("{}.mpq", tileset as char);
        match self.chain.read(&name).map_err(anyhow::Error::from).and_then(|b| Archive::from_bytes(&name, b).map_err(Into::into)) {
            Ok(a) => self.chain.mount(Arc::new(a), None, PRIORITY_TILESET),
            Err(e) => log::warn!("tileset archive {name}: {e}"),
        }
    }

    pub fn slk(&self, path: &str) -> Table {
        match self.chain.read_string(path) {
            Ok(s) => Table::parse(&s),
            Err(e) => {
                log::warn!("{path}: {e}");
                Table::default()
            }
        }
    }

    pub fn profile(&self, paths: &[&str]) -> Profile {
        let mut p = Profile::default();
        for path in paths {
            match self.chain.read_string(path) {
                Ok(s) => p.merge(&s),
                Err(e) => log::warn!("{path}: {e}"),
            }
        }
        p
    }
}

/// Locates the game directory: the given one, else the current directory or a
/// `Warcraft III` folder beside the executable or the current directory.
pub fn find_data_dir(given: Option<&Path>) -> anyhow::Result<PathBuf> {
    if let Some(d) = given {
        return Ok(d.to_path_buf());
    }
    let mut candidates = vec![std::env::current_dir()?];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent() {
            candidates.push(p.to_path_buf());
        }
    }
    let with_sub: Vec<PathBuf> = candidates.iter().map(|c| c.join("Warcraft III")).collect();
    candidates.extend(with_sub);
    for c in &candidates {
        if open_optional_exists(c, "War3.mpq") {
            return Ok(c.clone());
        }
    }
    bail!("could not find the Warcraft III data files; pass --datadir")
}

fn open_optional_exists(dir: &Path, name: &str) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| {
        rd.filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
    })
}

/// The milliseconds since the computer started, as GetTickCount gives them, which the
/// original's game setup takes for its seed (read: the seeds of 15 of the original's
/// replays, games played alone, World Editor test games, and LAN games it hosted, each
/// the machine's milliseconds since boot from 17 to 425 seconds before its file was
/// written; provisional: the moment and the function).  Where the uptime is not known,
/// the time of day's.
pub fn tick_count() -> u32 {
    let uptime = std::fs::read_to_string("/proc/uptime").ok().and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok());
    match uptime {
        Some(s) => (s * 1000.0) as u64 as u32,
        None => std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u32),
    }
}
