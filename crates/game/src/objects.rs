//! Object data: units, items, abilities, buffs, upgrades, destructables, and doodads, merged
//! from the SLK tables, the profile text files, and a map's object modifications.

use crate::collections::HashMap;

use w3_formats::profile::{Profile, split_list, unquote};
use w3_formats::slk::Table;
use w3_formats::{Error, Reader};
use w3_mpq::Chain;

/// Object ids are four-character codes.
pub type Id = [u8; 4];

pub fn id_str(id: Id) -> String {
    String::from_utf8_lossy(&id).into_owned()
}

pub fn id_from_str(s: &str) -> Id {
    let mut out = [0u8; 4];
    for (o, b) in out.iter_mut().zip(s.bytes()) {
        *o = b;
    }
    out
}

pub fn id_from_int(v: i32) -> Id {
    (v as u32).to_be_bytes()
}

pub fn id_to_int(id: Id) -> i32 {
    u32::from_be_bytes(id) as i32
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Object {
    pub id: Id,
    /// The object this one was copied from, for custom objects.
    pub base: Option<Id>,
    /// Lower-cased field name -> raw value.
    pub fields: crate::collections::FastMap<String, String>,
}

/// "-" and "_" mark empty cells in the tables.
fn is_empty_cell(v: &str) -> bool {
    v.is_empty() || v == "-" || v == "_"
}

impl Object {
    pub fn raw(&self, field: &str) -> Option<&str> {
        // (Read in the game's every step: no allocation for the lower-cased name.)
        if !field.bytes().any(|b| b.is_ascii_uppercase()) {
            return self.fields.get(field).map(String::as_str);
        }
        let mut buf = [0u8; 64];
        match buf.get_mut(..field.len()) {
            Some(b) => {
                b.copy_from_slice(field.as_bytes());
                b.make_ascii_lowercase();
                self.fields.get(std::str::from_utf8(b).ok()?).map(String::as_str)
            }
            None => self.fields.get(&field.to_ascii_lowercase()).map(String::as_str),
        }
    }

    /// The field's text, unquoted, as `str` gives it, without copying it.
    pub fn text(&self, field: &str) -> &str {
        match self.raw(field) {
            Some(v) if !is_empty_cell(v) => unquote(v),
            _ => "",
        }
    }

    pub fn str(&self, field: &str) -> String {
        self.text(field).to_string()
    }

    pub fn list(&self, field: &str) -> Vec<String> {
        match self.raw(field) {
            Some(v) if !is_empty_cell(v) => split_list(v).into_iter().filter(|s| !s.is_empty()).collect(),
            _ => Vec::new(),
        }
    }

    pub fn int(&self, field: &str) -> i32 {
        let t = self.text(field).trim();
        t.parse::<i32>()
            .or_else(|_| t.parse::<f64>().map(|f| f as i32))
            .unwrap_or_else(|_| t.eq_ignore_ascii_case("true") as i32)
    }

    pub fn real(&self, field: &str) -> f32 {
        let t = self.text(field).trim();
        engine_real(t).or_else(|| t.parse().ok()).unwrap_or(0.0)
    }

    pub fn bool(&self, field: &str) -> bool {
        self.int(field) != 0
    }

    /// A per-level field such as `Cool1` or `DataA2`; levels start at 1.
    /// `field` and the level as one name, written on the stack (no allocation).
    fn with_level<R>(field: &str, level: u32, f: impl FnOnce(&str) -> R) -> R {
        use std::io::Write;
        let mut buf = [0u8; 64];
        let mut w = &mut buf[..];
        if write!(w, "{field}{level}").is_ok() {
            let n = 64 - w.len();
            if let Ok(name) = std::str::from_utf8(&buf[..n]) {
                return f(name);
            }
        }
        f(&format!("{field}{level}"))
    }

    pub fn level_str(&self, field: &str, level: u32) -> String {
        Self::with_level(field, level, |n| self.str(n))
    }

    pub fn level_real(&self, field: &str, level: u32) -> f32 {
        Self::with_level(field, level, |n| self.real(n))
    }

    pub fn level_int(&self, field: &str, level: u32) -> i32 {
        Self::with_level(field, level, |n| self.int(n))
    }
}

/// A decimal as the engine reads its data (`efloat::parse`, `FUN_6f070de0`: its digits
/// as an integer through the engine's division, times an interpolated reciprocal that
/// truncates).  Read in the quiet test map's save: "1.05", "1.55", "0.9", "1.3", "1.5",
/// "1.6", "1.8", "0.39", "0.44", "0.4" as 1.0500001, 1.5500001, 0.90000004, 1.3000001,
/// 1.5000001, 1.6000001, 1.8000001, 0.39000002, 0.44000003, 0.40000004 (models'
/// scales, regeneration, attacks' cooldowns and points); "1.2", "1.7", "1.35", "1.1",
/// "0.3", "0.5", "0.75", "1.25", "0.25", "0.433", "0.567" as the nearest.  None for what
/// is not plain digits with a point.
pub fn engine_real(s: &str) -> Option<f32> {
    let body = s.strip_prefix('-').or_else(|| s.strip_prefix('+')).unwrap_or(s);
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    if int.is_empty() && frac.is_empty() || !int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(f32::from_bits(crate::efloat::parse(s.as_bytes())))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Unit,
    Item,
    Destructable,
    Doodad,
    Ability,
    Buff,
    Upgrade,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct ObjectTable {
    pub objects: HashMap<Id, Object>,
    /// Object-editor field id -> (field name, slk, index, repeat/data info).
    meta: HashMap<Id, Meta>,
    /// Each object's `code` field as read (`code_of`): the game asks a unit's abilities
    /// for their codes in nearly every system, every step.
    #[serde(skip)]
    codes: std::cell::RefCell<crate::collections::FastMap<Id, Id>>,
    /// The same as text (`code_str`).
    #[serde(skip)]
    code_strs: std::cell::RefCell<crate::collections::FastMap<Id, &'static str>>,
    /// Values derived from an object's fields, by the asker's slot (`cached`).
    #[serde(skip)]
    derived: std::cell::RefCell<crate::collections::FastMap<(Id, u8), i64>>,
}

/// The few distinct `code` texts, kept for the program's life (`ObjectTable::code_str`).
fn intern(s: &str) -> &'static str {
    static SEEN: std::sync::Mutex<Option<std::collections::HashSet<&'static str>>> = std::sync::Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let set = seen.get_or_insert_with(Default::default);
    if let Some(&k) = set.get(s) {
        return k;
    }
    let k: &'static str = Box::leak(s.to_string().into_boxed_str());
    set.insert(k);
    k
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Meta {
    field: String,
    slk: String,
    index: i32,
    repeat: i32,
    data: i32,
}

impl ObjectTable {
    pub fn get(&self, id: Id) -> Option<&Object> {
        self.objects.get(&id)
    }

    /// The object's `code` field as an id (all zero when it has none or no such object).
    pub fn code_of(&self, id: Id) -> Id {
        if let Some(c) = self.codes.borrow().get(&id) {
            return *c;
        }
        let code = self.objects.get(&id).map_or([0; 4], |o| id_from_str(o.text("code")));
        if self.objects.contains_key(&id) {
            self.codes.borrow_mut().insert(id, code);
        }
        code
    }

    /// The object's `code` field's text (empty when it has none or no such object), read
    /// once.
    pub fn code_str(&self, id: Id) -> &'static str {
        if let Some(&c) = self.code_strs.borrow().get(&id) {
            return c;
        }
        let code = intern(self.objects.get(&id).map_or("", |o| o.text("code")));
        if self.objects.contains_key(&id) {
            self.code_strs.borrow_mut().insert(id, code);
        }
        code
    }

    /// A value `f` derives from an object's fields (None: no such object), read once for
    /// each `slot` the asker names (the objects never change in a game).
    pub fn cached(&self, id: Id, slot: u8, f: impl FnOnce(Option<&Object>) -> i64) -> i64 {
        if let Some(&v) = self.derived.borrow().get(&(id, slot)) {
            return v;
        }
        let v = f(self.objects.get(&id));
        self.derived.borrow_mut().insert((id, slot), v);
        v
    }

    /// Forgets the codes read (the objects changed).
    pub fn changed(&self) {
        self.codes.borrow_mut().clear();
        self.code_strs.borrow_mut().clear();
        self.derived.borrow_mut().clear();
    }

    pub fn ids(&self) -> Vec<Id> {
        self.objects.keys().copied().collect()
    }

    pub fn merge_slk(&mut self, table: &Table) {
        self.codes.get_mut().clear();
        self.code_strs.get_mut().clear();
        self.derived.get_mut().clear();
        for (key, row) in &table.rows {
            let id = id_from_str(key);
            let obj = self.objects.entry(id).or_insert_with(|| Object { id, ..Default::default() });
            for (col, v) in table.columns.iter().zip(row) {
                if let Some(v) = v {
                    if col.is_empty() {
                        continue;
                    }
                    // UnitUI's internal "name" ("townhall") is distinct from the profile's
                    // display "Name"; keep it as "unitName".
                    let key = if col == "name" { "unitname".to_string() } else { col.to_ascii_lowercase() };
                    obj.fields.insert(key, v.as_str());
                }
            }
        }
    }

    fn merge_profile(&mut self, profile: &Profile, only_existing: bool) {
        self.codes.get_mut().clear();
        self.code_strs.get_mut().clear();
        self.derived.get_mut().clear();
        // Profile section names are object ids; the profile parser lower-cases them, so
        // match case-insensitively against known objects.
        let mut by_lower: HashMap<String, Vec<Id>> = HashMap::default();
        for id in self.objects.keys() {
            by_lower.entry(id_str(*id).to_ascii_lowercase()).or_default().push(*id);
        }
        for (section, keys) in &profile.sections {
            if section.len() != 4 {
                continue;
            }
            let candidates: Vec<Id> = by_lower.get(section).cloned().unwrap_or_default();
            let ids = if candidates.is_empty() && !only_existing {
                vec![id_from_str(section)]
            } else {
                candidates
            };
            for id in ids {
                let obj = self.objects.entry(id).or_insert_with(|| Object { id, ..Default::default() });
                for (k, v) in keys {
                    obj.fields.insert(k.clone(), v.clone());
                }
            }
        }
    }

    pub fn load_meta(&mut self, table: &Table) {
        for (key, _) in &table.rows {
            let get = |c: &str| table.get(key, c).map(|v| v.as_str()).unwrap_or_default();
            self.meta.insert(
                id_from_str(key),
                Meta {
                    field: get("field"),
                    slk: get("slk"),
                    index: get("index").parse().unwrap_or(-1),
                    repeat: get("repeat").parse().unwrap_or(0),
                    data: get("data").parse().unwrap_or(0),
                },
            );
        }
    }

    /// Applies a map's object modification file (`war3map.w3u` and friends).  `leveled`
    /// is true for the formats that carry level and data-column fields (abilities,
    /// doodads, upgrades).
    /// `leveled`: whether modifications carry a level and data column; doodad files
    /// (w3d) carry them from version 2 on (`None`).
    pub fn apply_mods(&mut self, data: &[u8], leveled: Option<bool>) -> Result<(), Error> {
        self.apply_mods_with(data, leveled, None)
    }

    /// As `apply_mods`, with `TRIGSTR_n` text taken from `strings` at once (a custom
    /// campaign's objects, whose strings are its war3campaign.wts, not the map's).
    pub fn apply_mods_with(&mut self, data: &[u8], leveled: Option<bool>, strings: Option<&HashMap<u32, String>>) -> Result<(), Error> {
        self.codes.get_mut().clear();
        self.code_strs.get_mut().clear();
        self.derived.get_mut().clear();
        let mut r = Reader::new(data);
        let version = r.u32()?;
        let leveled = leveled.unwrap_or(version >= 2);
        for custom in [false, true] {
            if r.remaining() < 4 {
                break;
            }
            let n = r.u32()?;
            for _ in 0..n {
                let original = r.tag()?;
                let new = r.tag()?;
                let id = if custom { new } else { original };
                let mut obj = if custom {
                    let mut o = self.objects.get(&original).cloned().unwrap_or_default();
                    o.base = Some(original);
                    o
                } else {
                    self.objects.get(&original).cloned().unwrap_or_default()
                };
                obj.id = id;
                let mods = r.u32()?;
                for _ in 0..mods {
                    // Field, value type, then (in the leveled files) level and data column.
                    let field = r.tag()?;
                    let ty = r.u32()?;
                    let (level, column) = if leveled { (r.u32()?, r.u32()?) } else { (0, 0) };
                    let value = match ty {
                        0 => r.i32()?.to_string(),
                        1 | 2 => r.f32()?.to_string(),
                        _ => {
                            let s = r.cstr()?;
                            match (strings, s.strip_prefix("TRIGSTR_").and_then(|n| n.parse::<u32>().ok())) {
                                (Some(t), Some(n)) => t.get(&n).cloned().unwrap_or(s),
                                _ => s,
                            }
                        }
                    };
                    let _end = r.u32()?;
                    // A doodad file's per-variation fields name their variation in the
                    // id's last digit (dvb2: vertB02), the metadata holding only the first.
                    let (meta, level) = match self.meta.get(&field) {
                        Some(m) => (m, level),
                        None => {
                            let digit = field[3].wrapping_sub(b'0');
                            let first = [field[0], field[1], field[2], b'1'];
                            match self.meta.get(&first).filter(|m| m.repeat > 0 && (1..=9).contains(&digit)) {
                                Some(m) => (m, digit as u32),
                                None => continue,
                            }
                        }
                    };
                    let mut name = meta.field.clone();
                    if meta.data > 0 {
                        name = format!("{name}{}", (b'A' + (column as u8).saturating_sub(1)) as char);
                    }
                    let profile_list = meta.index >= 0 && meta.slk.eq_ignore_ascii_case("Profile");
                    if meta.repeat > 0 && level > 0 && !profile_list {
                        // Doodads' variation colors are vertR01 to vertR10.
                        name = if name.starts_with("vert") { format!("{name}{level:02}") } else { format!("{name}{level}") };
                    }
                    let key = name.to_ascii_lowercase();
                    if profile_list {
                        // A single entry of a comma-separated profile list; one with
                        // levels (an ability's Tip and Ubertip, an upgrade's Name) is its
                        // level's, as the strings files list them a level each.
                        let mut items = obj.fields.get(&key).map(|v| split_list(v)).unwrap_or_default();
                        let i = meta.index as usize + if meta.repeat > 0 && level > 0 { level as usize - 1 } else { 0 };
                        if items.len() <= i {
                            items.resize(i + 1, String::new());
                        }
                        items[i] = value;
                        let quoted: Vec<String> = items.into_iter().map(|s| if s.contains(',') { format!("\"{s}\"") } else { s }).collect();
                        obj.fields.insert(key, quoted.join(","));
                    } else {
                        obj.fields.insert(key, value);
                    }
                }
                self.objects.insert(id, obj);
            }
        }
        Ok(())
    }
}

/// All object tables for a game.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct ObjectDb {
    pub units: ObjectTable,
    pub items: ObjectTable,
    pub destructables: ObjectTable,
    pub doodads: ObjectTable,
    pub abilities: ObjectTable,
    pub buffs: ObjectTable,
    pub upgrades: ObjectTable,
}

fn slk(chain: &Chain, path: &str) -> Table {
    match chain.read_string(path) {
        Ok(s) => Table::parse(&s),
        Err(_) => Table::default(),
    }
}

/// Profile files in the order game.dll lists them (file offsets 0xab4f3c-0xab5474).
/// The fields CustomKeys.txt may set (game.dll's list at 0x6fce56cc, which
/// FUN_6f350da0 hands FUN_6f3534d0 when the customkeys option is on).
pub const CUSTOM_KEY_FIELDS: [&str; 11] = ["hotkey", "unhotkey", "researchhotkey", "tip", "untip", "researchtip", "revivetip", "awakentip", "buttonpos", "unbuttonpos", "researchbuttonpos"];

/// A CustomKeys.txt, keeping only the fields it may set.
pub fn custom_keys(text: &str) -> Profile {
    let mut p = Profile::parse(text);
    for keys in p.sections.values_mut() {
        keys.retain(|k, _| CUSTOM_KEY_FIELDS.contains(&k.as_str()));
    }
    p
}

pub const PROFILE_FILES: &[&str] = &[
    "Units\\CampaignUnitStrings.txt",
    "Units\\HumanUnitStrings.txt",
    "Units\\NeutralUnitStrings.txt",
    "Units\\NightElfUnitStrings.txt",
    "Units\\OrcUnitStrings.txt",
    "Units\\UndeadUnitStrings.txt",
    "Units\\UnitGlobalStrings.txt",
    "Units\\CampaignUnitFunc.txt",
    "Units\\HumanUnitFunc.txt",
    "Units\\NeutralUnitFunc.txt",
    "Units\\NightElfUnitFunc.txt",
    "Units\\OrcUnitFunc.txt",
    "Units\\UndeadUnitFunc.txt",
    "Units\\CampaignAbilityStrings.txt",
    "Units\\CommonAbilityStrings.txt",
    "Units\\HumanAbilityStrings.txt",
    "Units\\NeutralAbilityStrings.txt",
    "Units\\NightElfAbilityStrings.txt",
    "Units\\OrcAbilityStrings.txt",
    "Units\\UndeadAbilityStrings.txt",
    "Units\\ItemAbilityStrings.txt",
    "Units\\CampaignAbilityFunc.txt",
    "Units\\CommonAbilityFunc.txt",
    "Units\\HumanAbilityFunc.txt",
    "Units\\NeutralAbilityFunc.txt",
    "Units\\NightElfAbilityFunc.txt",
    "Units\\OrcAbilityFunc.txt",
    "Units\\UndeadAbilityFunc.txt",
    "Units\\ItemAbilityFunc.txt",
    "Units\\CampaignUpgradeStrings.txt",
    "Units\\HumanUpgradeStrings.txt",
    "Units\\NightElfUpgradeStrings.txt",
    "Units\\OrcUpgradeStrings.txt",
    "Units\\UndeadUpgradeStrings.txt",
    "Units\\NeutralUpgradeStrings.txt",
    "Units\\CampaignUpgradeFunc.txt",
    "Units\\HumanUpgradeFunc.txt",
    "Units\\NightElfUpgradeFunc.txt",
    "Units\\OrcUpgradeFunc.txt",
    "Units\\UndeadUpgradeFunc.txt",
    "Units\\NeutralUpgradeFunc.txt",
    "Units\\CommandStrings.txt",
    "Units\\ItemStrings.txt",
    "Units\\CommandFunc.txt",
    "Units\\ItemFunc.txt",
];

impl ObjectDb {
    pub fn load(chain: &Chain) -> ObjectDb {
        let mut profile = Profile::default();
        for f in PROFILE_FILES {
            if let Ok(s) = chain.read_string(f) {
                profile.merge(&s);
            }
        }
        // A map's war3map.wts-resolved overrides arrive later through apply_mods.
        let mut db = ObjectDb::default();
        for t in ["Units\\UnitData.slk", "Units\\UnitUI.slk", "Units\\UnitBalance.slk", "Units\\UnitAbilities.slk", "Units\\UnitWeapons.slk"] {
            db.units.merge_slk(&slk(chain, t));
        }
        db.items.merge_slk(&slk(chain, "Units\\ItemData.slk"));
        db.destructables.merge_slk(&slk(chain, "Units\\DestructableData.slk"));
        db.doodads.merge_slk(&slk(chain, "Doodads\\Doodads.slk"));
        db.abilities.merge_slk(&slk(chain, "Units\\AbilityData.slk"));
        db.buffs.merge_slk(&slk(chain, "Units\\AbilityBuffData.slk"));
        db.upgrades.merge_slk(&slk(chain, "Units\\UpgradeData.slk"));
        for t in [&mut db.units, &mut db.items, &mut db.abilities, &mut db.buffs, &mut db.upgrades] {
            t.merge_profile(&profile, true);
        }
        // Dependency groups that requirements name (TALT, TWN1 to TWN9): ItemFunc and
        // ItemStrings sections with a DependencyOr list and no object of their own.
        for (section, keys) in &profile.sections {
            if section.len() != 4 || !keys.keys().any(|k| k.eq_ignore_ascii_case("DependencyOr")) {
                continue;
            }
            let id = id_from_str(&section.to_ascii_uppercase());
            if db.units.get(id).is_some() || db.items.get(id).is_some() {
                continue;
            }
            let obj = db.items.objects.entry(id).or_insert_with(|| Object { id, ..Default::default() });
            for (k, v) in keys {
                obj.fields.insert(k.clone(), v.clone());
            }
        }
        let unit_meta = slk(chain, "Units\\UnitMetaData.slk");
        db.units.load_meta(&unit_meta);
        db.items.load_meta(&unit_meta);
        db.abilities.load_meta(&slk(chain, "Units\\AbilityMetaData.slk"));
        db.buffs.load_meta(&slk(chain, "Units\\AbilityBuffMetaData.slk"));
        db.upgrades.load_meta(&slk(chain, "Units\\UpgradeMetaData.slk"));
        db.destructables.load_meta(&slk(chain, "Units\\DestructableMetaData.slk"));
        db.doodads.load_meta(&slk(chain, "Doodads\\DoodadMetaData.slk"));
        db
    }

    /// Lays a player's custom keys (see `custom_keys`) over the objects' strings.
    pub fn apply_custom_keys(&mut self, keys: &Profile) {
        for t in [&mut self.units, &mut self.items, &mut self.abilities, &mut self.buffs, &mut self.upgrades] {
            t.merge_profile(keys, true);
        }
    }

    /// Applies a custom campaign's object modification files (war3campaign.w3u and
    /// its kin, under the map's own), their strings from war3campaign.wts.
    pub fn apply_campaign(&mut self, chain: &Chain) {
        if !chain.contains("war3campaign.w3f") {
            return;
        }
        let strings: HashMap<u32, String> = chain.read_string("war3campaign.wts").map(|s| w3_formats::map::parse_wts(&s).into_iter().collect()).unwrap_or_default();
        let files: [(&str, &mut ObjectTable, Option<bool>); 7] = [
            ("war3campaign.w3u", &mut self.units, Some(false)),
            ("war3campaign.w3t", &mut self.items, Some(false)),
            ("war3campaign.w3b", &mut self.destructables, Some(false)),
            ("war3campaign.w3d", &mut self.doodads, None),
            ("war3campaign.w3a", &mut self.abilities, Some(true)),
            ("war3campaign.w3h", &mut self.buffs, Some(false)),
            ("war3campaign.w3q", &mut self.upgrades, Some(true)),
        ];
        for (name, table, leveled) in files {
            if let Ok(data) = chain.read(name) {
                if let Err(e) = table.apply_mods_with(&data, leveled, Some(&strings)) {
                    log::warn!("{name}: {e}");
                }
            }
        }
    }

    /// Applies the map's object modification files, if present, their `TRIGSTR_n` text
    /// from the map's war3map.wts (as the original shows a custom unit's name, tip, and
    /// tooltip, and GetUnitName gives its name).
    pub fn apply_map(&mut self, chain: &Chain) {
        let strings: HashMap<u32, String> = chain.read_string("war3map.wts").map(|s| w3_formats::map::parse_wts(&s).into_iter().collect()).unwrap_or_default();
        let files: [(&str, &mut ObjectTable, Option<bool>); 7] = [
            ("war3map.w3u", &mut self.units, Some(false)),
            ("war3map.w3t", &mut self.items, Some(false)),
            ("war3map.w3b", &mut self.destructables, Some(false)),
            ("war3map.w3d", &mut self.doodads, None),
            ("war3map.w3a", &mut self.abilities, Some(true)),
            ("war3map.w3h", &mut self.buffs, Some(false)),
            ("war3map.w3q", &mut self.upgrades, Some(true)),
        ];
        for (name, table, leveled) in files {
            if let Ok(data) = chain.read(name) {
                if let Err(e) = table.apply_mods_with(&data, leveled, Some(&strings)) {
                    log::warn!("{name}: {e}");
                }
            }
        }
    }

    pub fn table(&self, kind: Kind) -> &ObjectTable {
        match kind {
            Kind::Unit => &self.units,
            Kind::Item => &self.items,
            Kind::Destructable => &self.destructables,
            Kind::Doodad => &self.doodads,
            Kind::Ability => &self.abilities,
            Kind::Buff => &self.buffs,
            Kind::Upgrade => &self.upgrades,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_keys_set_only_their_fields_of_known_objects() {
        let mut db = ObjectDb::default();
        let mut o = Object { id: *crate::codes::ability::id::ARCH_MAGE_BLIZZARD, ..Default::default() };
        o.fields.insert("hotkey".into(), "B".into());
        o.fields.insert("art".into(), "a.blp".into());
        db.abilities.objects.insert(*crate::codes::ability::id::ARCH_MAGE_BLIZZARD, o);
        let keys = custom_keys("\u{feff}[AHbz]\r\nHotkey=Q\r\nArt=b.blp\r\nResearchhotkey=W\r\n[Zzzz]\r\nHotkey=Z\r\n");
        db.apply_custom_keys(&keys);
        let a = &db.abilities.objects[crate::codes::ability::id::ARCH_MAGE_BLIZZARD];
        assert_eq!(a.fields["hotkey"], "Q");
        assert_eq!(a.fields["researchhotkey"], "W");
        assert_eq!(a.fields["art"], "a.blp");
        assert!(!db.abilities.objects.contains_key(b"Zzzz"));
    }
}
