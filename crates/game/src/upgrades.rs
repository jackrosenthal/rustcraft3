//! Research effects: each UpgradeData upgrade has up to four effects (codes from
//! UpgradeEffectMetaData) worth `base + mod * (level - 1)` at a level, applied to the
//! unit types whose UnitBalance `upgrades` list names it.

use crate::collections::HashMap;

use crate::objects::{Id, id_from_str};
use crate::world::World;
use crate::codes;

/// What a player's research adds to one unit type.
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct UpgradeBonus {
    /// ratd: attack dice.
    pub dice: i32,
    /// ratx: attack damage.
    pub damage: f32,
    /// rarm: armor (the unit's defUp per level when the upgrade gives no value).
    pub armor: f32,
    /// rhpx and rhpo: hit points, flat and as a fraction of the base.
    pub hp: f32,
    pub hp_pct: f32,
    /// rmnx and rman: mana, flat and as a fraction.
    pub mana: f32,
    pub mana_pct: f32,
    /// rhpr: hit point regeneration per second.
    pub hp_regen: f32,
    /// rmnr: fraction added to mana regeneration.
    pub mana_regen: f32,
    /// rmvx and rmov: movement speed, flat and as a fraction.
    pub move_speed: f32,
    pub move_pct: f32,
    /// ratr: attack range.
    pub range: f32,
    /// rats: fraction added to attack rate.
    pub attack_speed: f32,
    /// rsig: sight range.
    pub sight: f32,
    /// rspi: damage Spiked Barricades deal to melee attackers.
    pub spikes: f32,
    /// rasd: attack spill distance.
    pub spill_dist: f32,
    /// ratc: more attack targets (bounces).
    pub targets: i32,
    /// renw: the weapons enabled (weapsOn bits).
    pub weapons: Option<i32>,
    /// rlum: more lumber a trip.
    pub lumber: i32,
    /// rauv: ultravision.
    pub ultravision: bool,
    /// rart: steps along the defense types (Reinforced Defenses: large to fort).
    pub armor_type: i32,
}

/// The defense types in the engine's order (MiscGame's DamageBonus columns).
pub const DEFENSE_TYPES: [&str; 8] = ["small", "medium", "large", "fort", "normal", "hero", "divine", "none"];

/// One upgrade's value at a level, or `None` when the effect gives no value ("-").
fn value(base: &str, md: &str, level: i32) -> Option<f32> {
    let b: f32 = base.trim().parse().ok()?;
    let m: f32 = md.trim().parse().unwrap_or(0.0);
    Some(b + m * (level - 1) as f32)
}

impl World {
    /// The research bonuses of `owner` for unit type `id`, cached until research changes.
    pub fn upgrade_bonus(&self, owner: u8, id: Id) -> UpgradeBonus {
        if let Some(b) = self.upgrade_cache.borrow().get(&(owner, id)) {
            return *b;
        }
        let b = self.compute_upgrade_bonus(owner, id);
        self.upgrade_cache.borrow_mut().insert((owner, id), b);
        b
    }

    fn compute_upgrade_bonus(&self, owner: u8, id: Id) -> UpgradeBonus {
        let mut b = UpgradeBonus::default();
        let Some(o) = self.objects.units.get(id) else { return b };
        let Some(p) = self.players.get(owner as usize) else { return b };
        for up in o.list("upgrades") {
            let up = id_from_str(up.trim());
            let level = p.tech_researched.get(&up).copied().unwrap_or(0);
            if level <= 0 {
                continue;
            }
            let Some(u) = self.objects.upgrades.get(up) else { continue };
            for k in 1..=4 {
                let effect = u.str(&format!("effect{k}"));
                let v = value(&u.str(&format!("base{k}")), &u.str(&format!("mod{k}")), level);
                match effect.as_str() {
                    codes::upgrade::ATTACK_DICE => b.dice += v.unwrap_or(0.0) as i32,
                    codes::upgrade::ATTACK_DAMAGE => b.damage += v.unwrap_or(0.0),
                    codes::upgrade::ARMOR => b.armor += v.unwrap_or(o.real("defUp") * level as f32),
                    codes::upgrade::HIT_POINTS => b.hp += v.unwrap_or(0.0),
                    codes::upgrade::HIT_POINTS_PERCENT => b.hp_pct += v.unwrap_or(0.0),
                    codes::upgrade::MANA => b.mana += v.unwrap_or(0.0),
                    codes::upgrade::MANA_PERCENT => b.mana_pct += v.unwrap_or(0.0),
                    codes::upgrade::HIT_POINT_REGENERATION => b.hp_regen += v.unwrap_or(0.0),
                    codes::upgrade::MANA_REGENERATION => b.mana_regen += v.unwrap_or(0.0),
                    codes::upgrade::MOVE_SPEED => b.move_speed += v.unwrap_or(0.0),
                    codes::upgrade::MOVE_SPEED_PERCENT => b.move_pct += v.unwrap_or(0.0),
                    codes::upgrade::ATTACK_RANGE => b.range += v.unwrap_or(0.0),
                    codes::upgrade::ATTACK_SPEED => b.attack_speed += v.unwrap_or(0.0),
                    codes::upgrade::SIGHT => b.sight += v.unwrap_or(0.0),
                    codes::upgrade::SPIKES => b.spikes += v.unwrap_or(0.0),
                    codes::upgrade::SPILL_DISTANCE => b.spill_dist += v.unwrap_or(0.0),
                    codes::upgrade::ATTACK_TARGETS => b.targets += v.unwrap_or(0.0) as i32,
                    codes::upgrade::WEAPONS_ENABLED => b.weapons = v.map(|m| m as i32),
                    codes::upgrade::LUMBER_HARVESTED => b.lumber += v.unwrap_or(0.0) as i32,
                    codes::upgrade::ULTRAVISION => b.ultravision = true,
                    codes::upgrade::ARMOR_TYPE => b.armor_type += v.unwrap_or(0.0) as i32,
                    _ => {}
                }
            }
        }
        b
    }

    /// raud and rrai: what research adds to a unit's ability with code `code` (Improved
    /// War Drums to War Drums' damage factor, Skeletal Longevity to Raise Dead's
    /// duration).
    pub fn upgrade_ability_bonus(&self, owner: u8, id: Id, effect: &str, code: &str) -> f32 {
        let Some(o) = self.objects.units.get(id) else { return 0.0 };
        let Some(p) = self.players.get(owner as usize) else { return 0.0 };
        let mut n = 0.0;
        for up in o.list("upgrades") {
            let up = id_from_str(up.trim());
            let level = p.tech_researched.get(&up).copied().unwrap_or(0);
            let Some(u) = self.objects.upgrades.get(up).filter(|_| level > 0) else { continue };
            for k in 1..=4 {
                let c = u.str(&format!("code{k}"));
                if u.str(&format!("effect{k}")) == effect && (c.trim().is_empty() || c.trim() == "-" || c.trim().eq_ignore_ascii_case(code)) {
                    n += value(&u.str(&format!("base{k}")), &u.str(&format!("mod{k}")), level).unwrap_or(0.0);
                }
            }
        }
        n
    }

    /// A unit's defense type: its form's, or its type's moved along by research (rart).
    pub fn defense_type(&self, u: &crate::types::Unit) -> String {
        let base = u.extra.defense.clone().unwrap_or_else(|| self.objects.units.get(u.type_id).map(|o| o.str("defType").to_ascii_lowercase()).unwrap_or_default());
        let step = self.upgrade_bonus(u.owner, u.type_id).armor_type;
        if step == 0 {
            return base;
        }
        let i = DEFENSE_TYPES.iter().position(|t| *t == base).unwrap_or(7) as i32;
        DEFENSE_TYPES[(i + step).clamp(0, 7) as usize].to_string()
    }

    /// rlev: research that raises the level of a unit's ability with code `code`.
    pub fn upgrade_spell_levels(&self, owner: u8, id: Id, code: &str) -> i32 {
        let Some(o) = self.objects.units.get(id) else { return 0 };
        let Some(p) = self.players.get(owner as usize) else { return 0 };
        let mut n = 0;
        for up in o.list("upgrades") {
            let up = id_from_str(up.trim());
            let level = p.tech_researched.get(&up).copied().unwrap_or(0);
            let Some(u) = self.objects.upgrades.get(up).filter(|_| level > 0) else { continue };
            for k in 1..=4 {
                if u.str(&format!("effect{k}")) == codes::upgrade::ABILITY_LEVEL && u.str(&format!("code{k}")).trim().eq_ignore_ascii_case(code) {
                    n += value(&u.str(&format!("base{k}")), &u.str(&format!("mod{k}")), level).unwrap_or(1.0) as i32;
                }
            }
        }
        n
    }

    /// After research finishes: forget cached bonuses and bring every unit of the player
    /// to its new maximum life and mana.
    /// What `owner`'s research adds to the most of `id` it may have (rtma).
    pub fn research_tech_max(&self, owner: u8, id: Id) -> i32 {
        let Some(p) = self.players.get(owner as usize) else { return 0 };
        let mut sum = 0;
        for (&up, &level) in &p.tech_researched {
            if level <= 0 {
                continue;
            }
            let Some(u) = self.objects.upgrades.get(up) else { continue };
            for k in 1..=4 {
                if u.str(&format!("effect{k}")) == codes::upgrade::MAXIMUM_TRAINED && id_from_str(u.str(&format!("code{k}")).trim()) == id {
                    sum += value(&u.str(&format!("base{k}")), &u.str(&format!("mod{k}")), level).unwrap_or(0.0) as i32;
                }
            }
        }
        sum
    }

    pub fn research_changed(&mut self, owner: u8) {
        self.upgrade_cache.borrow_mut().retain(|(p, _), _| *p != owner);
        // An upgrade's first level researched makes its objects: its own (`+Wup`), then
        // each effect's its data names (read: the hero map's undead computer's at 900
        // seconds, Unholy Strength's `ratd` born right after it).
        let mut new: Vec<Id> = self.players.get(owner as usize).map(|p| p.tech_researched.iter().filter(|&(id, &l)| l > 0 && self.objects.upgrades.get(*id).is_some() && !p.upgrade_objects.iter().any(|o| o.0 == *id)).map(|(id, _)| *id).collect()).unwrap_or_default();
        new.sort();
        for id in new {
            let me = self.tags.take(codes::class::PLAYER_UPGRADE);
            let effects: Vec<Id> = (1..=4).filter_map(|k| self.objects.upgrades.get(id).map(|o| crate::objects::id_from_str(o.str(&format!("effect{k}")).trim()))).filter(|e| e[0].is_ascii_lowercase()).collect();
            let slots = effects.iter().map(|e| self.tags.take(e)).collect();
            if let Some(p) = self.players.get_mut(owner as usize) {
                p.upgrade_objects.push((id, me, slots));
            }
        }
        let units: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| u.owner == owner)).collect();
        for h in units {
            self.apply_upgrades_keeping(h, true);
        }
    }

    /// A unit's maximum life before its owner's handicap: its type's, research's, and
    /// items' for a unit; for a hero, with its strength's.
    pub fn base_max_life(&self, h: u32) -> f32 {
        let Some(u) = self.unit(h) else { return 0.0 };
        let Some(o) = self.objects.units.get(u.type_id) else { return u.max_life };
        if u.is_hero {
            let hp_per = self.misc_f32("StrHitPointBonus", 25.0);
            let str_ = u.str_ + u.item_bonus.str_;
            // Metamorphosis' form has DataE more ("<AEme,DataE1> bonus hit points").
            let morph = u.abilities.iter().find(|&&(a, _)| self.ability_code_str(a) == codes::ability::DEMON_HUNTER_METAMORPHOSIS && self.objects.abilities.get(a).is_some_and(|ab| id_from_str(ab.level_str("UnitID", 1).trim()) == u.type_id)).map_or(0.0, |&(a, l)| self.data(a, "DataE", l.max(1) as u32));
            return o.real("HP") + str_.floor() * hp_per + u.item_bonus.life + u.extra.permanent_life + morph;
        }
        let b = self.upgrade_bonus(u.owner, u.type_id);
        o.real("HP") * (1.0 + b.hp_pct) + b.hp + u.item_bonus.life
    }

    /// The handicap's part of maximum life: `life` times the owner's handicap, kept whole
    /// while there is one (measured: a footman's 420 at 0.01 reads 4, and its life then
    /// keeps 3 of 4).
    pub fn handicap_life(&self, owner: u8, life: f32) -> f32 {
        let hc = self.players.get(owner as usize).map_or(1.0, |p| p.handicap);
        if hc == 1.0 { life } else { (life * hc).trunc().max(1.0) }
    }

    /// A unit's maximum life with its owner's handicap.
    pub fn handicapped_life(&self, h: u32) -> f32 {
        let owner = self.unit(h).map_or(0, |u| u.owner);
        self.handicap_life(owner, self.base_max_life(h))
    }

    /// Sets a unit's maximum life and mana from its type, research, and items, keeping
    /// the damage it has taken.
    pub fn apply_upgrades(&mut self, h: u32) {
        self.apply_upgrades_keeping(h, false);
    }

    /// As apply_upgrades; with `fraction`, life keeps its fraction of the maximum, as
    /// research and items change it (measured: a Druid of the Claw at 100 life when its
    /// adept training is researched has 117; a Paladin at 100 of 650 given a Periapt of
    /// Vitality has 123 of 800, exactly, and 100 of 650 again when it drops the periapt:
    /// rounded to whole life; mana likewise, 100 of 255 to 159 of 405 with a Pendant of
    /// Energy).  A hero's level keeps the life it has lost instead
    /// (measured: 100 of 650 to 225 of 775 at level 3).
    pub fn apply_upgrades_keeping(&mut self, h: u32, fraction: bool) {
        let Some(u) = self.unit(h) else { return };
        if u.is_hero {
            let before = (u.max_life > 0.0).then(|| u.life / u.max_life);
            let before_mana = (u.max_mana > 0.0).then(|| u.mana / u.max_mana);
            self.apply_hero_stats(h, false);
            if fraction {
                if let Some(u) = self.unit_mut(h).filter(|u| !u.dead) {
                    if let Some(f) = before {
                        u.life = (u.max_life * f).round().clamp(1.0, u.max_life);
                    }
                    if let Some(f) = before_mana {
                        u.mana = (u.max_mana * f).round().clamp(0.0, u.max_mana);
                    }
                }
            }
            return;
        }
        // Chaos (Acha): once its requirements are met, the unit becomes UnitID.
        if let Some((a, lvl)) = self.ability_with_code(h, codes::ability::CHAOS) {
            let to = id_from_str(self.objects.abilities.get(a).map(|o| o.level_str("UnitID", lvl.max(1) as u32)).unwrap_or_default().trim());
            if !u.dead && to != u.type_id && self.objects.units.get(to).is_some() && self.ability_enabled(u.owner, a) {
                self.change_type(h, to);
            }
        }
        let Some(u) = self.unit(h) else { return };
        let b = self.upgrade_bonus(u.owner, u.type_id);
        let Some(o) = self.objects.units.get(u.type_id) else { return };
        let mp = o.real("manaN");
        let max_life = self.handicapped_life(h);
        let u = self.unit_mut(h).unwrap();
        let max_mana = if mp > 0.0 { mp * (1.0 + b.mana_pct) + b.mana + u.item_bonus.mana } else { 0.0 };
        let (dl, dm) = (max_life - u.max_life, max_mana - u.max_mana);
        u.max_life = max_life;
        u.max_mana = max_mana;
        if !u.dead && fraction && max_life - dl > 0.0 {
            u.life = (u.life * max_life / (max_life - dl)).round().clamp(1.0, u.max_life);
            let old_mana = max_mana - dm;
            u.mana = if old_mana > 0.0 { (u.mana * max_mana / old_mana).round() } else { u.mana + dm.max(0.0) }.clamp(0.0, u.max_mana);
        } else if !u.dead {
            u.life = (u.life + dl.max(0.0)).min(u.max_life);
            u.mana = (u.mana + dm.max(0.0)).clamp(0.0, u.max_mana);
        }
    }
}

pub type UpgradeCache = std::cell::RefCell<HashMap<(u8, Id), UpgradeBonus>>;
