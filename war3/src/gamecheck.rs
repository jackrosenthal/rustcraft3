//! The lobby's check that everyone's games will stay in step (rustcraft3's own).  Every
//! computer of a network game runs the whole simulation, so all of them need the same
//! simulation, scripts, and data tables: one with another version of rustcraft3, or
//! another patch's archives, parts from the rest, at the first turn or later, and is
//! dropped.  The host sends each player who joins its fingerprints (`Fingerprint`) as a
//! lobby line, `/gamecheck ...`; the player's computer warns of what differs and answers
//! with its own, and the host does not start with a player whose fingerprints differ or
//! who has not answered (`lan::Lan::begin_start`), unless it says /ignorecheck.

use w3_mpq::Chain;

/// The lobby line's command, and the host's to start whatever the check says.
pub const COMMAND: &str = "gamecheck";
pub const IGNORE: &str = "ignorecheck";

/// The line's format, first in it: another one's is a different version of rustcraft3.
const FORMAT: &str = "1";

/// The scripts the simulation runs, but for the map's (whose file the lobby checks).
const SCRIPTS: &[&str] = &["Scripts\\common.j", "Scripts\\Blizzard.j", "Scripts\\common.ai", "Scripts\\human.ai", "Scripts\\orc.ai", "Scripts\\undead.ai", "Scripts\\elf.ai"];

/// The tables the simulation reads, with `w3_game::objects::PROFILE_FILES`.
const TABLES: &[&str] = &[
    "Units\\UnitData.slk",
    "Units\\UnitUI.slk",
    "Units\\UnitBalance.slk",
    "Units\\UnitAbilities.slk",
    "Units\\UnitWeapons.slk",
    "Units\\UnitMetaData.slk",
    "Units\\ItemData.slk",
    "Units\\AbilityData.slk",
    "Units\\AbilityMetaData.slk",
    "Units\\AbilityBuffData.slk",
    "Units\\AbilityBuffMetaData.slk",
    "Units\\UpgradeData.slk",
    "Units\\UpgradeMetaData.slk",
    "Units\\DestructableData.slk",
    "Units\\DestructableMetaData.slk",
    "Units\\MiscData.txt",
    "Units\\MiscGame.txt",
    "UI\\MiscData.txt",
    "Doodads\\Doodads.slk",
    "Doodads\\DoodadMetaData.slk",
    "TerrainArt\\Terrain.slk",
];

/// What one computer plays network games with.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Fingerprint {
    /// The simulation's sources (build.rs).
    pub program: String,
    /// --tower-clone-bug, which changes the simulation.
    pub clone_bug: bool,
    pub scripts: u32,
    pub tables: u32,
    /// The version, for people to read: it is not compared.
    pub build: String,
}

/// Files' hash, each with its name and whether it is there.
fn hash<'a>(chain: &Chain, files: impl Iterator<Item = &'a str>, h: &mut crc32fast::Hasher) {
    for name in files {
        h.update(name.as_bytes());
        match chain.read(name) {
            Ok(b) => {
                h.update(&(b.len() as u32).to_le_bytes());
                h.update(&b);
            }
            Err(_) => h.update(&u32::MAX.to_le_bytes()),
        }
    }
}

impl Fingerprint {
    /// This program's, with the game's files as `chain` gives them once each of `sets`
    /// has mounted a rule set a map may use.
    pub fn new(chain: &Chain, sets: &[&dyn Fn()]) -> Fingerprint {
        let (mut scripts, mut tables) = (crc32fast::Hasher::new(), crc32fast::Hasher::new());
        // (The *Strings.txt files are the language's, which players may differ in.)
        let profiles = w3_game::objects::PROFILE_FILES.iter().copied().filter(|f| !f.ends_with("Strings.txt"));
        for mount in sets {
            mount();
            hash(chain, SCRIPTS.iter().copied(), &mut scripts);
            hash(chain, TABLES.iter().copied().chain(profiles.clone()), &mut tables);
        }
        Fingerprint {
            program: env!("WAR3_SIM_HASH").to_string(),
            clone_bug: w3_game::structupgrade::tower_clone_bug(),
            scripts: scripts.finalize(),
            tables: tables.finalize(),
            build: concat!(env!("CARGO_PKG_VERSION"), env!("WAR3_GIT_HASH")).to_string(),
        }
    }

    /// The lobby line that says it.
    pub fn line(&self) -> String {
        format!("/{COMMAND} {FORMAT} {} {} {:08x} {:08x} {}", self.program, self.clone_bug as u8, self.scripts, self.tables, self.build)
    }

    /// What `args`, a line's after its command, says; one that does not read is of
    /// another version, and differs from any.
    pub fn read(args: &str) -> Fingerprint {
        let read = || {
            let mut words = args.splitn(6, ' ');
            if words.next()? != FORMAT {
                return None;
            }
            Some(Fingerprint {
                program: words.next()?.to_string(),
                clone_bug: words.next()? == "1",
                scripts: u32::from_str_radix(words.next()?, 16).ok()?,
                tables: u32::from_str_radix(words.next()?, 16).ok()?,
                build: words.next().unwrap_or_default().chars().filter(|c| !c.is_control() && *c != '|').take(40).collect(),
            })
        };
        read().unwrap_or_else(|| Fingerprint { build: "unknown".into(), ..Default::default() })
    }

    /// What of this computer's differs from `other`'s, for people to read; empty when
    /// their games stay in step.
    pub fn differences(&self, other: &Fingerprint) -> Vec<String> {
        let mut out = Vec::new();
        if self.program != other.program {
            out.push(format!("rustcraft3 version ({} here, {} there)", self.build, other.build));
        }
        if self.clone_bug != other.clone_bug {
            out.push("--tower-clone-bug option".to_string());
        }
        if self.scripts != other.scripts {
            out.push("game scripts".to_string());
        }
        if self.tables != other.tables {
            out.push("game data".to_string());
        }
        // The archives hold both: they are what to put right.
        if self.scripts != other.scripts || self.tables != other.tables {
            out.push("so the .mpq files are not the same (War3Patch.mpq must be 1.27b's)".to_string());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn print() -> Fingerprint {
        Fingerprint { program: "00aa".into(), clone_bug: false, scripts: 0x12, tables: 0xfedc_ba98, build: "0.1.0 (abc1234-dirty)".into() }
    }

    #[test]
    fn a_line_reads_back_as_it_was_said() {
        let p = print();
        let line = p.line();
        assert_eq!(Fingerprint::read(crate::chatsound::command(&line, COMMAND).unwrap()), p);
        // A lobby line is short enough for the original's chat box too.
        assert!(line.len() < 120, "{line}");
    }

    #[test]
    fn only_what_changes_the_game_differs() {
        let p = print();
        assert!(p.differences(&Fingerprint { build: "another".into(), ..p.clone() }).is_empty());
        for other in [
            Fingerprint { program: "00ab".into(), ..p.clone() },
            Fingerprint { clone_bug: true, ..p.clone() },
            Fingerprint { scripts: 0, ..p.clone() },
            Fingerprint { tables: 0, ..p.clone() },
            Fingerprint::read("2 a line of a later version"),
            Fingerprint::read(""),
        ] {
            assert!(!p.differences(&other).is_empty(), "{other:?}");
        }
    }

    #[test]
    fn a_missing_file_and_changed_contents_are_told() {
        let of = |files: &[(&str, &str)]| {
            let c = Chain::new();
            let files: Vec<(String, Vec<u8>)> = files.iter().map(|(n, b)| (n.to_string(), b.as_bytes().to_vec())).collect();
            c.mount(std::sync::Arc::new(w3_mpq::Archive::from_bytes("test", w3_mpq::writer::write_archive(&files)).unwrap()), None, 0);
            Fingerprint::new(&c, &[&|| ()])
        };
        let (data, script, names) = (("Units\\UnitData.slk", "data"), ("Scripts\\common.j", "script"), ("Units\\HumanUnitStrings.txt", "names"));
        let whole = of(&[data, script, names]);
        assert_eq!(whole, of(&[data, script, names]));
        assert_ne!(whole.tables, of(&[script, names]).tables);
        assert_ne!(whole.tables, of(&[("Units\\UnitData.slk", "atad"), script, names]).tables);
        assert_ne!(whole.scripts, of(&[data, ("Scripts\\common.j", "tpircs"), names]).scripts);
        // The language's text is each player's own.
        assert_eq!(whole, of(&[data, script, ("Units\\HumanUnitStrings.txt", "Namen")]));
    }
}
