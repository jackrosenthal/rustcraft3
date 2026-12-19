//! Spell targets: an ability level's allowed targets (AbilityData targs) against what a
//! target is (its targType classes and its type classifications), with the command
//! error for a target that is not allowed.

use crate::codes;
use crate::objects::Id;

/// ALLIANCE_SHARED_SPELLS.
const ALLIANCE_SHARED_SPELLS: usize = 4;
use crate::types::*;
use crate::world::World;

/// Target classes, and the errors for a target of a class that is not allowed: when
/// only one class is allowed, and when several are.
const CLASSES: [(&str, &str, &str); 9] = [
    ("air", "Targetair", "Noair"),
    ("ground", "Targetground", "Noground"),
    ("structure", "Targetstructure", "Nostructure"),
    ("ward", "Targetward", "Noward"),
    ("tree", "Targettree", "Notree"),
    ("debris", "Targetunit", "Nodebris"),
    ("wall", "Targetunit", "Nowall"),
    ("bridge", "Targetbridge", "Nobridge"),
    ("item", "Targetitem", "Noitem"),
];

/// Unit-targeted abilities that take a unit immune to magic (`World::cast_target_error`).
const PIERCES_IMMUNITY: [&str; 22] = [
    codes::ability::HEAL,
    codes::ability::HEAL_CREEP_NORMAL,
    codes::ability::HARVEST,
    codes::ability::HARVEST_LUMBER,
    codes::ability::WISP_HARVEST,
    codes::ability::REPAIR_ORC,
    codes::ability::RESTORATION,
    codes::ability::RENEW,
    codes::ability::LOAD,
    codes::ability::CHAOS_CARGO_LOAD,
    codes::ability::MEAT_LOAD,
    codes::ability::SACRIFICE_ACOLYTE,
    codes::ability::ENTANGLE,
    codes::ability::SPY,
    codes::ability::SENTINEL,
    codes::ability::CANNIBALIZE,
    codes::ability::RAISE_DEAD,
    codes::ability::DEVOUR,
    codes::ability::ENSNARE,
    codes::ability::WEB,
    codes::ability::PIT_LORD_DOOM,
    codes::ability::ANCESTRAL_SPIRIT,
];

/// A target flag's other names, as the original reads them (FUN_6f6a9350's table at
/// 0x6fce61b8: each flag by its first four letters too, and the plurals the editor
/// writes), with the name used here.
const FLAG_NAMES: [(&str, &str); 20] = [
    ("aliv", "alive"),
    ("alli", "ally"),
    ("allies", "ally"),
    ("deco", "decoration"),
    ("debr", "debris"),
    ("enem", "enemy"),
    ("enemies", "enemy"),
    ("grou", "ground"),
    ("frie", "friend"),
    ("invulnerable", "invu"),
    ("mech", "mechanical"),
    ("neut", "neutral"),
    ("nonh", "nonhero"),
    ("nots", "notself"),
    ("orga", "organic"),
    ("play", "player"),
    ("stru", "structure"),
    ("tote", "ward"),
    ("totem", "ward"),
    ("vulnerable", "vuln"),
];

/// A target flag as named here: lower-cased, its other names (`FLAG_NAMES`) taken for
/// it.
pub(crate) fn flag_name(s: &str) -> String {
    let s = s.trim().to_ascii_lowercase();
    FLAG_NAMES.iter().find(|(other, _)| *other == s).map_or(s, |(_, name)| name.to_string())
}

/// Unit-targeted abilities that reach magic-immune units: the physical ones (Devour,
/// Ensnare, Web), Replenish and Absorb Mana (measured: an Obsidian Statue tops up a
/// Destroyer's mana), the corpse and work orders.
const REACH_IMMUNE: [&str; 14] = [
    codes::ability::DEVOUR,
    codes::ability::CARGO_HOLD_DEVOUR,
    codes::ability::ENSNARE,
    codes::ability::WEB,
    codes::ability::ITEM_WEB,
    codes::ability::REPLENISH_LIFE,
    codes::ability::REPLENISH_MANA,
    codes::ability::REPLENISH_LIFE_AND_MANA,
    codes::ability::ABSORB_MANA,
    codes::ability::CANNIBALIZE,
    codes::ability::REPAIR_ORC,
    codes::ability::RENEW,
    codes::ability::RESTORATION,
    codes::ability::TAUNT,
];

impl World {
    /// "Immunetomagic" when `target` is a magic-immune unit (Spell Immunity, Avatar,
    /// Bladestorm, Anti-magic Shell's kin) not on the caster's side and `a` a spell cast
    /// at it that such units shrug off ("That unit is immune to magic."; measured: the
    /// original's IssueTargetOrder answers false for a Banshee's Curse at a Dryad and its
    /// Possession at a Faerie Dragon, true for a Death Knight's Death Coil at his own
    /// Destroyer).  Apart from `cast_target_error`, which attacks' modifiers ask too.
    pub fn immunity_error(&self, h: u32, a: Id, target: u32) -> Option<&'static str> {
        let code = self.ability_code_str(a);
        if REACH_IMMUNE.contains(&code) || !matches!(self.targeting(a), crate::ability::Targeting::Unit | crate::ability::Targeting::UnitOrPoint) {
            return None;
        }
        let (t, owner) = (self.unit(target)?, self.unit(h)?.owner);
        // (The caster's side as `cast_target_error` reckons it: its own, and players
        // passive toward it sharing spells; a neutral's Dryad is no friend.)
        let toward = |k: usize| self.players.get(t.owner as usize).is_some_and(|p| p.alliances[owner as usize % PLAYER_COUNT][k]);
        let friend = t.owner == owner || toward(crate::natives::players::ALLIANCE_PASSIVE) && toward(ALLIANCE_SHARED_SPELLS);
        (!t.dead && !friend && self.is_magic_immune(target)).then_some("Immunetomagic")
    }

    /// Why `target` is not a valid target of ability `a` cast by `h`, as a command
    /// error key; None when it is.
    pub fn cast_target_error(&self, h: u32, a: Id, target: u32) -> Option<&'static str> {
        self.target_error(h, a, target, true)
    }

    /// Whether an area spell's targets (AbilityData targs) take a unit its own side test
    /// already chose: its classes and kinds (air or ground, organic or mechanical, Hero
    /// or not, ...), not whose it is (Thunder Clap's "ground,neutral,organic" names no
    /// enemy, yet strikes its "nearby enemy land units", leaving flyers out).
    pub(crate) fn area_target_ok(&self, h: u32, a: Id, target: u32) -> bool {
        self.target_error(h, a, target, false).is_none()
    }

    fn target_error(&self, h: u32, a: Id, target: u32, check_relations: bool) -> Option<&'static str> {
        let lvl = self.ability_level(h, a).max(1);
        let flags: Vec<String> = self
            .objects
            .abilities
            .get(a)
            .map(|o| o.level_str("targs", lvl))
            .unwrap_or_default()
            .split(',')
            .map(flag_name)
            .filter(|s| !s.is_empty() && s != "_" && s != "none")
            .collect();
        if flags.is_empty() {
            return None;
        }
        let has = |f: &str| flags.iter().any(|x| x == f);
        let caster = self.unit(h)?;
        // What the target is.
        let (classes, unit): (Vec<String>, Option<&Unit>) = match self.handles.get(target) {
            Some(Obj::Unit(u)) => {
                let t = self.objects.units.get(u.type_id).map(|o| o.str("targType")).unwrap_or_default();
                (t.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect(), Some(u))
            }
            Some(Obj::Destructable(d)) => {
                let t = self.objects.destructables.get(d.type_id).map(|o| o.str("targType")).unwrap_or_default();
                (t.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect(), None)
            }
            Some(Obj::Item(_)) => (vec!["item".to_string()], None),
            _ => return Some("Targetunit"),
        };
        let allowed: Vec<&(&str, &str, &str)> = CLASSES.iter().filter(|c| has(c.0)).collect();
        if !allowed.is_empty() && !classes.iter().any(|c| allowed.iter().any(|a| a.0 == c)) {
            if allowed.len() == 1 {
                return Some(allowed[0].1);
            }
            let class = classes.first().map(|s| s.as_str()).unwrap_or("ground");
            return Some(CLASSES.iter().find(|c| c.0 == class).map_or("Notthisunit", |c| c.2));
        }
        let Some(t) = unit else { return None };
        if self.is_locust(t) {
            return Some("Notthisunit");
        }
        if has("notself") && t.handle == h {
            return Some("Notself");
        }
        // Who the target belongs to.
        let relations = ["self", "player", "ally", "friend", "neutral", "enemy"];
        if check_relations && relations.iter().any(|r| has(r)) {
            // As the original classifies: the target's owner not passive toward the
            // caster's is an enemy; passive and sharing spells, an ally; passive
            // alone, neutral.
            let own = t.owner == caster.owner;
            let toward = |k: usize| self.players.get(t.owner as usize).is_some_and(|p| p.alliances[caster.owner as usize % PLAYER_COUNT][k]);
            let passive = toward(crate::natives::players::ALLIANCE_PASSIVE);
            let allied = !own && passive && toward(ALLIANCE_SHARED_SPELLS);
            let neutral = !own && passive && !allied;
            let ok = if t.handle == h {
                has("self")
            } else if own {
                has("player") || has("friend")
            } else if neutral {
                has("neutral")
            } else if allied {
                has("ally") || has("friend")
            } else {
                has("enemy")
            };
            if !ok {
                let only_enemy = has("enemy") && !has("player") && !has("ally") && !has("friend") && !has("self");
                let only_friend = (has("friend") || has("ally") || has("player")) && !has("enemy");
                return Some(if t.handle == h {
                    "Notself"
                } else if only_enemy {
                    "Targetenemy"
                } else if neutral {
                    "Notneutral"
                } else if own && has("ally") && !has("player") && !has("friend") {
                    "Notowned"
                } else if own || allied {
                    "Notfriendly"
                } else if has("player") && !has("ally") && !has("friend") {
                    "Targetowned"
                } else if only_friend {
                    "Targetally"
                } else {
                    "Notenemy"
                });
            }
        }
        // Control Magic takes summoned units alone (measured: refused at a Water
        // Elemental a script made).
        if check_relations && self.ability_code_str(a) == codes::ability::CONTROL_MAGIC && !self.is_summoned(t.handle) {
            return Some("Needsummoned");
        }
        // A living unit immune to magic takes no spell aimed at it, friend's or foe's
        // ("Immunetomagic"; measured: Inner Fire refused on a Spell Breaker and on a
        // Phoenix), but for the abilities that are no spells or pierce it: work,
        // carrying, corpses, Heal (measured: a Priest told to heal either heals it),
        // and Devour, Ensnare, Web, and Doom.
        if check_relations && !t.dead && self.is_magic_immune(t.handle) && !PIERCES_IMMUNITY.contains(&self.ability_code_str(a)) {
            return Some("Immunetomagic");
        }
        // Invulnerable targets only when allowed; vulnerable ones unless only
        // invulnerable ones are.
        let invulnerable = self.unit_invulnerable(t);
        if invulnerable && !has("invu") {
            return Some("Notinvulnerable");
        }
        if !invulnerable && has("invu") && !has("vuln") {
            return Some("Notthisunit");
        }
        if t.dead && !has("dead") {
            return Some("Notcorpse");
        }
        if !t.dead && has("dead") && !has("alive") {
            return Some("Targetcorpse");
        }
        // A body whose death still plays is no corpse yet (measured: Raise Dead aimed at
        // a footman killed 0.3 seconds in, its death 3.04, is refused until 3.5).
        if t.dead && has("dead") && !self.corpse_ready(t) {
            return Some("Targetcorpse");
        }
        if t.is_hero && has("nonhero") && !has("hero") {
            return Some("Nohero");
        }
        if !t.is_hero && has("hero") && !has("nonhero") {
            return Some("Targethero");
        }
        let kinds = self.objects.units.get(t.type_id).map(|o| o.str("type").to_ascii_lowercase()).unwrap_or_default();
        let kind = |k: &str| kinds.split(',').any(|x| x.trim() == k);
        let mechanical = kind("mechanical");
        if mechanical && has("organic") && !has("mechanical") {
            return Some("Notmechanical");
        }
        if !mechanical && has("mechanical") && !has("organic") {
            return Some("Targetmechanical");
        }
        if kind("ancient") && has("nonancient") && !has("ancient") {
            return Some("Notancient");
        }
        if !kind("ancient") && has("ancient") && !has("nonancient") {
            return Some("Targetancient");
        }
        if kind("sapper") && has("nonsapper") && !has("sapper") {
            return Some("Notsapper");
        }
        // Charm takes no unit above level DataA, Transmute none above DataC (their
        // tooltips: "cannot be used on Heroes or creatures above level 5").
        let max_level = match self.ability_code_str(a) {
            codes::ability::DARK_RANGER_CHARM => self.data(a, "DataA", lvl),
            codes::ability::ALCHEMIST_TRANSMUTE => self.data(a, "DataC", lvl),
            _ => 0.0,
        };
        if max_level > 0.0 && t.level as f32 > max_level {
            return Some("Notthisunit");
        }
        None
    }
}
