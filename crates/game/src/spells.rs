//! Spell effects by ability code, with field meanings from AbilityMetaData: channeled
//! waves, ground effects, lines, chains, summons, corpses, and buffs.

use w3_jass::Vm;

use crate::objects::{Id, id_from_str};
use crate::types::*;
use crate::world::World;
use crate::codes;

/// Codes whose effect keeps the caster channeling.
pub fn channeled(code: &str) -> bool {
    matches!(code, codes::ability::ARCH_MAGE_BLIZZARD | codes::ability::PIT_LORD_RAIN_OF_FIRE | codes::ability::PRIESTESS_STARFALL | codes::ability::KEEPER_TRANQUILITY | codes::ability::LICH_DEATH_AND_DECAY | codes::ability::BLOOD_MAGE_SIPHON_MANA | codes::ability::SHADOW_HUNTER_VOODOOO | codes::ability::FARSEER_EARTHQUAKE | codes::ability::BEAST_MASTER_STAMPEDE | codes::ability::FIRELORD_VOLCANO | codes::ability::ARCH_MAGE_MASS_TELEPORT)
}

impl World {
    fn d(&self, a: Id, field: &str, lvl: u32) -> f32 {
        self.data(a, field, lvl)
    }

    fn buff_of(&self, a: Id, lvl: u32) -> Id {
        let id = id_from_str(self.objects.abilities.get(a).map(|o| o.level_str("BuffID", lvl)).unwrap_or_default().split(',').next().unwrap_or("").trim());
        if id == [0; 4] {
            return crate::ability::default_buff(self.ability_code_str(a)).map_or(id, id_from_str);
        }
        id
    }

    pub(crate) fn duration_for(&self, a: Id, lvl: u32, target: u32) -> f32 {
        if self.hero_duration(target) { self.d(a, "HeroDur", lvl) } else { self.d(a, "Dur", lvl) }
    }

    fn owner_of(&self, h: u32) -> u8 {
        self.unit(h).map_or(0, |u| u.owner)
    }

    pub(crate) fn units_in_pub(&self, x: f32, y: f32, r: f32) -> Vec<u32> {
        self.units_in(x, y, r)
    }

    pub(crate) fn allies_in_pub(&self, owner: u8, x: f32, y: f32, r: f32) -> Vec<u32> {
        self.allies_in(owner, x, y, r)
    }

    fn units_in(&self, x: f32, y: f32, r: f32) -> Vec<u32> {
        self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead && !u.hidden && (u.x - x).hypot(u.y - y) <= r)).collect()
    }

    /// The units an area spell takes: those whose collision circle reaches within `r`
    /// of a point (measured: a Blademaster's Bladestorm, Area 200, strikes a footman 228
    /// away, its collision 31, and a barracks 264 away, its 144).
    pub(crate) fn units_touching(&self, x: f32, y: f32, r: f32) -> Vec<u32> {
        self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead && !u.hidden && (u.x - x).hypot(u.y - y) <= r + u.collision)).collect()
    }

    pub(crate) fn allies_in(&self, owner: u8, x: f32, y: f32, r: f32) -> Vec<u32> {
        self.units_in(x, y, r).into_iter().filter(|&h| crate::natives::players::is_ally(self, owner, self.owner_of(h))).collect()
    }

    /// Corpses (dead non-hero, non-structure units) near a point, nearest first.
    /// Whether a dead unit's body is a corpse yet: its death (UnitData death) has played,
    /// or it was made a corpse (CreateCorpse, a Graveyard's).
    /// An Infernal lands (Inferno): DataA to those within Area, stunned for its duration.
    pub(crate) fn inferno_impact(&mut self, vm: &mut Vm, h: u32, a: Id, lvl: u32, x: f32, y: f32) {
        let owner = self.unit(h).map_or(PLAYER_NEUTRAL_AGGRESSIVE, |u| u.owner);
        let (area, buff) = (self.d(a, "Area", lvl), self.buff_of(a, lvl));
        for t in self.enemies_in(owner, x, y, area) {
            self.spell_damage(vm, h, t, self.d(a, "DataA", lvl));
            let d = self.duration_for(a, lvl, t);
            self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: d, stun: true, ..Default::default() });
        }
    }

    pub fn corpse_ready(&self, u: &Unit) -> bool {
        u.death_time == 0.0 || self.time - u.death_time >= self.objects.units.get(u.type_id).map_or(0.0, |o| o.real("death"))
    }

    /// Whether pressing the ability's button picks its corpse itself: Raise Dead and
    /// Carrion Scarabs, cast at a corpse, take the nearest from the button with no cursor
    /// (measured on 1.27: a Necromancer's R and a Crypt Lord's C cast at once on a body
    /// lying near, or say Cantfindcorpse).
    pub fn picks_corpse(&self, a: Id) -> bool {
        matches!(self.ability_code_str(a), codes::ability::RAISE_DEAD | codes::ability::CRYPT_LORD_CARRION_SCARABS)
    }

    /// The corpse the button of `a` takes for `h`: the nearest it may be cast at whose
    /// edge is within the caster's acquisition range of its edge (measured on 1.27, one
    /// footman's corpse at a time: a Crypt Lord, acquiring at 500, collision 32, takes one
    /// 503 away but not 580, although its spell reaches 900; a Necromancer, 600 and 16,
    /// one 638 away but not 735).
    pub fn button_corpse(&self, h: u32, a: Id) -> Option<u32> {
        let u = self.unit(h)?;
        let reach = u.acquire_range + u.collision;
        self.corpses_in(u.x, u.y, reach + 200.0)
            .into_iter()
            .filter(|&c| self.unit(c).is_some_and(|c| (c.x - u.x).hypot(c.y - u.y) - c.collision <= reach))
            .find(|&c| self.cast_target_error(h, a, c).is_none())
    }

    pub fn corpses_in(&self, x: f32, y: f32, r: f32) -> Vec<u32> {
        let mut c: Vec<(f32, u32)> = self
            .unit_order
            .iter()
            .copied()
            .filter_map(|h| self.unit(h).filter(|u| u.dead && !u.is_hero && !u.is_building && !u.hidden && self.corpse_ready(u)).map(|u| ((u.x - x).hypot(u.y - y), h)))
            .filter(|(d, _)| *d <= r)
            .collect();
        c.sort_by(|a, b| a.0.total_cmp(&b.0));
        c.into_iter().map(|c| c.1).collect()
    }

    /// Creates summoned units with a timed life around a point; each raises the summon
    /// event (the summoned unit triggering, the summoner as GetSummoningUnit).
    pub fn summon(&mut self, summoner: u32, owner: u8, unit: Id, n: i32, x: f32, y: f32, life: f32) -> Vec<u32> {
        let mut out = Vec::new();
        for i in 0..n.max(0) {
            let ang = i as f32 / n.max(1) as f32 * std::f32::consts::TAU;
            let r = if n > 1 { 100.0 } else { 0.0 };
            let s = crate::natives::units::create_unit(self, owner, unit, x + r * ang.cos(), y + r * ang.sin(), 270.0);
            if s != 0 {
                if let Some(u) = self.unit_mut(s) {
                    if life > 0.0 {
                        u.timed_life = Some(life);
                    }
                }
                use crate::event_ids::*;
                self.queue_unit_event(s, EVENT_PLAYER_UNIT_SUMMON, EVENT_UNIT_SUMMON, EventCtx { other_unit: summoner, ..Default::default() });
                out.push(s);
            }
        }
        out
    }

    /// Units along a line from `a` toward `b`, within a width growing from `w0` to `w1`.
    pub(crate) fn line_units_pub(&self, owner: u8, a: (f32, f32), b: (f32, f32), w0: f32, w1: f32) -> Vec<u32> {
        self.line_units(owner, a, b, w0, w1)
    }

    pub(crate) fn capped_damage_pub(&mut self, vm: &mut Vm, source: u32, targets: &[u32], each: f32, max: f32) {
        self.capped_damage(vm, source, targets, each, max)
    }

    fn line_units(&self, owner: u8, a: (f32, f32), b: (f32, f32), w0: f32, w1: f32) -> Vec<u32> {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = dx.hypot(dy).max(1.0);
        let (ux, uy) = (dx / len, dy / len);
        self.unit_order
            .iter()
            .copied()
            .filter(|&h| {
                let Some(u) = self.unit(h) else { return false };
                if u.dead || u.hidden || crate::natives::players::is_ally(self, owner, u.owner) {
                    return false;
                }
                let (px, py) = (u.x - a.0, u.y - a.1);
                let t = px * ux + py * uy;
                if !(0.0..=len).contains(&t) {
                    return false;
                }
                let side = (px * uy - py * ux).abs();
                side <= (w0 + (w1 - w0) * t / len) / 2.0 + u.collision
            })
            .collect()
    }

    /// Damage to several targets with a cap on the total: each takes `each`, or an even
    /// share of `max` when that is less.
    fn capped_damage(&mut self, vm: &mut Vm, source: u32, targets: &[u32], each: f32, max: f32) {
        if targets.is_empty() {
            return;
        }
        let per = if max > 0.0 { each.min(max / targets.len() as f32) } else { each };
        for &t in targets {
            self.spell_damage(vm, source, t, per);
        }
    }

    pub(crate) fn art_at(&mut self, a: Id, key: &str, x: f32, y: f32) {
        let m = self.profile_art(a, key);
        self.spawn_effect(&m, x, y);
    }

    /// Art at a point that plays (birth, then stand) for `secs`, then dies; its handle.
    pub(crate) fn art_for(&mut self, model: &str, x: f32, y: f32, secs: f32) -> u32 {
        if model.is_empty() {
            return 0;
        }
        let z = self.ground_z(x, y);
        let e = self.handles.insert_unseen(Obj::Effect(Effect { model: model.to_string(), x, y, z, target: None, destroyed: false, facing: 0.0 }));
        self.effect_destroys.push((e, self.time + secs.max(0.0)));
        e
    }

    /// The Effectart of an ability's effect (EfctID, an X... entry of its profile).
    pub(crate) fn efct_art(&self, a: Id, lvl: u32) -> String {
        let id = self.objects.abilities.get(a).map(|o| o.level_str("EfctID", lvl)).unwrap_or_default();
        let id = id.split(',').next().unwrap_or("").trim();
        if id.is_empty() || id == "_" {
            return String::new();
        }
        self.objects.buffs.get(id_from_str(id)).and_then(|o| o.list("Effectart").first().cloned()).unwrap_or_default()
    }

    /// The effect of a spell this module knows; false when the code is not handled here.
    pub(crate) fn spell_effect(&mut self, vm: &mut Vm, h: u32, a: Id, lvl: u32, code: &str, target: u32, (x, y): (f32, f32)) -> bool {
        let owner = self.owner_of(h);
        let area = self.d(a, "Area", lvl);
        let buff = self.buff_of(a, lvl);
        let dur = self.duration_for(a, lvl, target);
        let (cx, cy) = self.unit(h).map_or((x, y), |u| (u.x, u.y));
        let (tx, ty) = self.widget_pos(target).unwrap_or((x, y));
        match code {
            // Channeled waves.
            codes::ability::ARCH_MAGE_BLIZZARD | codes::ability::PIT_LORD_RAIN_OF_FIRE | codes::ability::PRIESTESS_STARFALL | codes::ability::KEEPER_TRANQUILITY | codes::ability::LICH_DEATH_AND_DECAY | codes::ability::BLOOD_MAGE_SIPHON_MANA | codes::ability::SHADOW_HUNTER_VOODOOO | codes::ability::FARSEER_EARTHQUAKE | codes::ability::BEAST_MASTER_STAMPEDE => {
                let waves = match code {
                    codes::ability::ARCH_MAGE_BLIZZARD | codes::ability::PIT_LORD_RAIN_OF_FIRE => self.d(a, "DataA", lvl).max(1.0) as u32,
                    _ => 0,
                };
                // Self-sustained spells last the caster's duration (HeroDur for heroes);
                // Blizzard's waves come one per Cast time.
                let cast = self.d(a, "Cast", lvl).max(0.1);
                let duration = if code == codes::ability::ARCH_MAGE_BLIZZARD || code == codes::ability::PIT_LORD_RAIN_OF_FIRE { waves as f32 * cast } else { self.duration_for(a, lvl, h) };
                let interval = match code {
                    codes::ability::ARCH_MAGE_BLIZZARD | codes::ability::PIT_LORD_RAIN_OF_FIRE => cast,
                    codes::ability::PRIESTESS_STARFALL => self.d(a, "DataB", lvl).max(0.1),
                    // Tranquility heals all the while (measured: a footman gains about 1
                    // every twentieth of a second, 20 a second, from the cast point).
                    codes::ability::KEEPER_TRANQUILITY => 0.02,
                    codes::ability::BLOOD_MAGE_SIPHON_MANA => self.d(a, "DataC", lvl).max(0.1),
                    // Stampede: DataA beasts a second.
                    codes::ability::BEAST_MASTER_STAMPEDE => 1.0 / self.d(a, "DataA", lvl).max(0.01),
                    _ => 1.0,
                };
                let (px, py) = if code == codes::ability::SHADOW_HUNTER_VOODOOO || code == codes::ability::KEEPER_TRANQUILITY || code == codes::ability::PRIESTESS_STARFALL { (cx, cy) } else { (x, y) };
                // Drain: the lightning of what it takes (LightningEffect: both, life,
                // mana).
                let link = if code == codes::ability::BLOOD_MAGE_SIPHON_MANA {
                    let (life, mana) = (self.d(a, "DataA", lvl) > 0.0, self.d(a, "DataB", lvl) > 0.0);
                    self.channel_link_nth(a, if life && mana { 0 } else if life { 1 } else { 2 }, h, target)
                } else {
                    0
                };
                // Drain's first transfer comes an interval after the cast, as in the
                // original.
                // Death and Decay's first strike a third of a second after the cast (measured:
                // 0.73 seconds after the order, the Lich's cast point 0.4).
                // Starfall's first wave an interval after the cast (measured: a knight is
                // struck at 1.88 seconds after the order, the cast point 0.5, then about
                // every 1.5 at uneven gaps).
                // Earthquake's first strike 0.48 seconds after the cast (measured: a farm
                // struck 0.80 seconds after the order, the Far Seer's cast point 0.3).
                let next = if code == codes::ability::BLOOD_MAGE_SIPHON_MANA || code == codes::ability::PRIESTESS_STARFALL { interval } else if code == codes::ability::LICH_DEATH_AND_DECAY { 0.33 } else if code == codes::ability::FARSEER_EARTHQUAKE { 0.48 } else { 0.0 };
                // Drain's buffs (BuffID: the caster's, the target's, and the caster's
                // bonus, each for both, life, and mana): what it takes or gives, the
                // bonus only from an enemy (measured: Siphon Mana on a Sorceress, Bdcm
                // and Bdbm on the Blood Mage and Bdtm on her; on a Priest of its own,
                // Bdcm and Bdtm), held while it lasts.
                let held = if code == codes::ability::BLOOD_MAGE_SIPHON_MANA {
                    let ids: Vec<Id> = self.objects.abilities.get(a).map(|o| o.level_str("BuffID", lvl)).unwrap_or_default().split(',').map(|b| id_from_str(b.trim())).collect();
                    let enemy = self.unit(target).is_some_and(|t| !crate::natives::players::is_ally(self, owner, t.owner));
                    let (life, mana) = if enemy { (self.d(a, "DataA", lvl) > 0.0, self.d(a, "DataB", lvl) > 0.0) } else { (self.d(a, "DataD", lvl) > 0.0, self.d(a, "DataE", lvl) > 0.0) };
                    let k = if life && mana { 0 } else if life { 1 } else { 2 };
                    let buff = |n: usize| ids.get(n).copied().filter(|b| b[0] != 0);
                    let bonus = enemy && (self.d(a, "DataF", lvl) > 0.0 || self.d(a, "DataH", lvl) > 0.0);
                    for b in [buff(k), buff(6 + k).filter(|_| bonus)].into_iter().flatten() {
                        self.apply_buff(h, Buff { id: b, ability: a, level: lvl, caster: h, remaining: duration + 1.0, ..Default::default() });
                    }
                    match buff(3 + k) {
                        Some(b) => {
                            self.apply_buff(target, Buff { id: b, ability: a, level: lvl, caster: h, remaining: duration + 1.0, ..Default::default() });
                            b
                        }
                        None => [0; 4],
                    }
                } else {
                    [0; 4]
                };
                // Big Bad Voodoo's caster bears its second buff while it channels
                // (measured: BOvc on the Shadow Hunter, BOvd on those about it).
                if code == codes::ability::SHADOW_HUNTER_VOODOOO {
                    let ids = self.objects.abilities.get(a).map(|o| o.level_str("BuffID", lvl)).unwrap_or_default();
                    if let Some(b) = ids.split(',').nth(1).map(|b| id_from_str(b.trim())).filter(|b| b[0] != 0) {
                        self.apply_buff(h, Buff { id: b, ability: a, level: lvl, caster: h, remaining: duration + 1.0, ..Default::default() });
                    }
                }
                if let Some(u) = self.unit_mut(h) {
                    u.channel = Some(Channel { ability: a, level: lvl, target, x: px, y: py, elapsed: 0.0, duration, interval, next, waves, link, held, lanes: 0, ai_fails: 0, strikes: Vec::new(), struck: Vec::new() });
                }
                true
            }
            // Volcano: DataB waves DataC apart, the first a second after the cast
            // (volcano.rs).
            codes::ability::FIRELORD_VOLCANO => {
                let every = self.d(a, "DataC", lvl).max(0.1);
                let duration = self.d(a, "DataB", lvl) * every;
                self.begin_volcano(h, a, lvl, x, y);
                if let Some(u) = self.unit_mut(h) {
                    u.channel = Some(Channel { ability: a, level: lvl, target: 0, x, y, elapsed: 0.0, duration, interval: every, next: 1.0, waves: 0, link: 0, held: [0; 4], lanes: 0, ai_fails: 0, strikes: Vec::new(), struck: Vec::new() });
                }
                true
            }
            // Cloud: while the caster channels, for Dur, structures within Area stop
            // their DataA attacks (2: ranged).
            codes::ability::CLOUD_OF_FOG => {
                let duration = self.d(a, "Dur", lvl);
                self.effect_at(a, lvl, x, y, duration);
                if let Some(u) = self.unit_mut(h) {
                    u.channel = Some(Channel { ability: a, level: lvl, target: 0, x, y, elapsed: 0.0, duration, interval: 0.25, next: 0.0, waves: 0, link: 0, held: [0; 4], lanes: 0, ai_fails: 0, strikes: Vec::new(), struck: Vec::new() });
                }
                true
            }
            // Aerial Shackles: the target is held and takes DataA a second while the
            // caster channels, for Dur (HeroDur on Heroes), tied by its lightning.
            codes::ability::AERIAL_SHACKLES => {
                let duration = self.duration_for(a, lvl, target);
                // BuffID: the caster's buff (Bmlc), then the target's (Bmlt).
                let buffs = self.objects.abilities.get(a).map(|o| o.level_str("BuffID", lvl)).unwrap_or_default();
                let ids: Vec<Id> = buffs.split(',').map(|b| crate::objects::id_from_str(b.trim())).collect();
                let held = ids.get(1).or(ids.first()).copied().unwrap_or([0; 4]);
                if let Some(&mine) = ids.first().filter(|_| ids.len() > 1) {
                    self.apply_buff(h, Buff { id: mine, ability: a, level: lvl, caster: h, remaining: duration, ..Default::default() });
                }
                // Its damage strikes once a second, the first at once (measured: a Gryphon
                // Rider shackled at 0.30 seconds takes 30 at 0.31 and each second after).
                self.apply_buff(target, Buff { id: held, ability: a, level: lvl, caster: h, remaining: duration, stun: true, dps: self.d(a, "DataA", lvl), dps_every: 1.0, dps_next: 0.0, ..Default::default() });
                let link = self.channel_link(a, h, target);
                if let Some(u) = self.unit_mut(h) {
                    u.channel = Some(Channel { ability: a, level: lvl, target, x, y, elapsed: 0.0, duration, interval: duration.max(0.1) + 1.0, next: duration.max(0.1) + 1.0, waves: 0, link, held, lanes: 0, ai_fails: 0, strikes: Vec::new(), struck: Vec::new() });
                }
                true
            }
            // Flame Strike: DataA every DataB seconds for HeroDur, then DataC every DataD
            // seconds until Dur.
            // Monsoon: DataA every DataB for Dur to what it allows within Area,
            // structures taking DataC of it.
            codes::ability::MONSOON => {
                let duration = self.d(a, "Dur", lvl);
                let interval = self.d(a, "DataB", lvl).max(0.05);
                self.ground_effects.push(GroundEffect { caster: h, owner, ability: a, level: lvl, x, y, elapsed: 0.0, duration, interval, next: 0.0, effect: 0 });
                self.art_at(a, "EffectArt", x, y);
                true
            }
            // Flame Strike: its warning (Effectart) at the point while the caster casts
            // on for its casting time (Cast), then the pillar (Specialart) and its
            // burning (channel_tick, update_ground_effects); an order meanwhile ends it
            // unburnt (measured: a Blood Mage told to hold position 0.36 seconds after
            // its spell went off burns nothing; left alone, its order reads flamestrike
            // until the first burn, 1.33 seconds after).
            codes::ability::BLOOD_MAGE_FLAME_STRIKE => {
                let delay = self.d(a, "Cast", lvl).max(0.0);
                let warning = self.profile_art(a, "EffectArt");
                self.art_for(&warning, x, y, delay);
                if let Some(u) = self.unit_mut(h) {
                    u.channel = Some(Channel { ability: a, level: lvl, target: 0, x, y, elapsed: 0.0, duration: delay + 0.05, interval: delay + 1.0, next: delay, waves: 0, link: 0, held: [0; 4], lanes: 0, ai_fails: 0, strikes: Vec::new(), struck: Vec::new() });
                }
                true
            }
            // Bladestorm and Immolation follow the caster.
            codes::ability::BLADE_MASTER_BLADESTORM | codes::ability::DEMON_HUNTER_IMMOLATION => {
                // (Bladestorm lasts its Dur, 7 seconds, its HeroDur 5 not read: measured,
                // a Blademaster's strikes 0.2 apart for 7 seconds.)
                let duration = if code == codes::ability::DEMON_HUNTER_IMMOLATION { f32::MAX } else { self.d(a, "Dur", lvl) };
                // Bladestorm strikes a fifth of DataA every fifth of a second, the first a
                // fifth after the order (measured: a footman takes 22 at 0.20 seconds and
                // each 0.20 after).
                let (interval, next) = if code == codes::ability::BLADE_MASTER_BLADESTORM { (0.2, 0.2) } else { (1.0, 0.0) };
                self.ground_effects.push(GroundEffect { caster: h, owner, ability: a, level: lvl, x: cx, y: cy, elapsed: 0.0, duration, interval, next, effect: 0 });
                if code == codes::ability::BLADE_MASTER_BLADESTORM {
                    self.apply_buff(h, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: duration, magic_immune: true, ..Default::default() });
                } else {
                    // Immolation's buff (BEim) burns on the Demon Hunter while it lasts,
                    // its Targetart the flames about him.
                    self.apply_buff(h, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: f32::INFINITY, ..Default::default() });
                }
                true
            }
            // Lines: Shockwave, Carrion Swarm, Impale.
            codes::ability::CHIEFTAIN_SHOCK_WAVE | codes::ability::DREADLORD_CARRION_SWARM | codes::ability::CRYPT_LORD_IMPALE => {
                let (len, w1, each, max) = match code {
                    codes::ability::CRYPT_LORD_IMPALE => (self.d(a, "DataA", lvl), area, self.d(a, "DataC", lvl), 0.0),
                    _ => (self.d(a, "DataC", lvl), self.d(a, "DataD", lvl), self.d(a, "DataA", lvl), self.d(a, "DataB", lvl)),
                };
                let (dx, dy) = (tx - cx, ty - cy);
                let l = dx.hypot(dy).max(1.0);
                let end = (cx + dx / l * len, cy + dy / l * len);
                let hit = self.line_units(owner, (cx, cy), end, area, w1.max(area));
                if code == codes::ability::CRYPT_LORD_IMPALE {
                    // The spikes run the length in DataB seconds; each unit they reach is
                    // thrown up, stunned for the air time (DataD) plus Dur, and takes the
                    // damage as it lands (measured: units 139, 346, and 569 along take it
                    // 1.01, 1.07, and 1.25 seconds after the cast).
                    let (wave, air) = (self.d(a, "DataB", lvl), self.d(a, "DataD", lvl));
                    for t in hit {
                        let (px, py) = self.unit(t).map_or((cx, cy), |u| (u.x, u.y));
                        let along = ((px - cx) * dx + (py - cy) * dy) / l;
                        let at = self.time + (along / len.max(1.0)).clamp(0.0, 1.0) * wave;
                        self.impales.push(Impale { at, caster: h, target: t, ability: a, level: lvl, buff, air, damage: each, landed: false });
                    }
                } else if code == codes::ability::CHIEFTAIN_SHOCK_WAVE {
                    // Shockwave: a wave from about 100 before the caster at its
                    // Missilespeed, reaching each of what its targets allow (ground
                    // units and structures, not flyers) as it comes within Area of the
                    // unit's edge (measured: footmen 185 and 242 away struck as it goes
                    // off, one 585 away 0.30 seconds after, a guard tower 786 away 0.50
                    // after; a flying machine beside the first untouched).
                    // (Its Area reaches past the end of its Distance too: measured, the
                    // tower 837 along an 800 wave struck.)
                    let far = (cx + dx / l * (len + area), cy + dy / l * (len + area));
                    let hit: Vec<u32> = self.line_units(owner, (cx, cy), far, area * 2.0, w1.max(area) * 2.0).into_iter().filter(|&t| self.area_target_ok(h, a, t)).collect();
                    let per = if max > 0.0 && !hit.is_empty() { each.min(max / hit.len() as f32) } else { each };
                    let speed = self.profile_art(a, "Missilespeed").trim().parse::<f32>().unwrap_or(1050.0).max(1.0);
                    for t in hit {
                        let Some(tu) = self.unit(t) else { continue };
                        let along = ((tu.x - cx) * dx + (tu.y - cy) * dy) / l;
                        let at = self.time + ((along - tu.collision - area - 100.0) / speed).max(0.0);
                        self.impales.push(Impale { at, caster: h, target: t, ability: a, level: lvl, buff: [0; 4], air: 0.0, damage: per, landed: true });
                    }
                } else {
                    self.capped_damage(vm, h, &hit, each, max);
                }
                for k in 1..=4 {
                    let f = k as f32 / 4.0;
                    self.art_at(a, "Missileart", cx + (end.0 - cx) * f, cy + (end.1 - cy) * f);
                }
                true
            }
            // Chains: Chain Lightning and Healing Wave jump to the nearest new target,
            // losing a fraction per jump.
            // Jumps come a moment apart, each with its bolt (bolts.rs).
            codes::ability::FARSEER_CHAIN_LIGHTNING | codes::ability::SHADOW_HUNTER_HEALING_WAVE => {
                let (amount, jumps) = (self.d(a, "DataA", lvl), self.d(a, "DataB", lvl).max(1.0) as usize);
                self.start_jumps(vm, a, lvl, h, target, amount, jumps, code == codes::ability::SHADOW_HUNTER_HEALING_WAVE);
                true
            }
            // Mana Burn: after DataB, drains up to DataA mana and deals as much damage.
            codes::ability::DEMON_HUNTER_MANA_BURN => {
                let (amount, delay) = (self.d(a, "DataA", lvl), self.d(a, "DataB", lvl));
                self.start_mana_burn(a, lvl, h, target, amount, delay);
                true
            }
            // Shadow Strike: DataE at once, then DataA every DataD seconds with a slow
            // (measured: a footman struck at 0.75 seconds takes 75, then 10 at 3.75 and
            // 6.75).
            codes::ability::WARDEN_SHADOW_STRIKE => {
                self.spell_damage(vm, h, target, self.d(a, "DataE", lvl));
                let every = self.d(a, "DataD", lvl).max(0.01);
                let dps = self.d(a, "DataA", lvl) / every;
                let b = Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, dps, dps_every: every, dps_next: every, move_factor: -self.d(a, "DataB", lvl), attack_factor: -self.d(a, "DataC", lvl), ..Default::default() };
                self.apply_buff(target, b);
                true
            }
            // Blink: to the point, no farther than the maximum range.
            codes::ability::WARDEN_BLINK => {
                let max = self.d(a, "DataA", lvl);
                let (dx, dy) = (x - cx, y - cy);
                let dd = dx.hypot(dy);
                let k = if dd > max && dd > 0.0 { max / dd } else { 1.0 };
                self.art_at(a, "CasterArt", cx, cy);
                if let Some(u) = self.unit_mut(h) {
                    u.x = cx + dx * k;
                    u.y = cy + dy * k;
                    u.path.clear();
                }
                self.art_at(a, "TargetArt", cx + dx * k, cy + dy * k);
                true
            }
            // Fan of Knives: damage to enemies around, capped in total and count.
            codes::ability::WARDEN_FAN_OF_KNIVES => {
                let mut t = self.enemies_in(owner, cx, cy, area);
                let n = self.d(a, "DataC", lvl) as usize;
                if n > 0 {
                    t.truncate(n);
                }
                self.capped_damage(vm, h, &t, self.d(a, "DataA", lvl), self.d(a, "DataB", lvl));
                true
            }
            // Dark Ritual and Death Pact: sacrifice a friendly unit for mana or life, the
            // target's life times DataA as mana and times DataB as life (their tooltips:
            // Dark Ritual "converts 33% of the unit's hit points into mana", DataA 0.33;
            // Death Pact 100%, DataB 1; the port had taken them as flat amounts, a
            // sacrificed ghoul giving 1 life).
            codes::ability::LICH_DARK_RITUAL | codes::ability::DEATH_KNIGHT_DEATH_PACT => {
                let life = self.unit(target).map_or(0.0, |t| t.life);
                let (to_mana, to_life) = (self.d(a, "DataA", lvl), self.d(a, "DataB", lvl));
                let (mana_gain, life_gain) = (life * to_mana, life * to_life);
                crate::natives::units::kill_unit(self, vm, target, h);
                if let Some(u) = self.unit_mut(h) {
                    u.mana = (u.mana + mana_gain).min(u.max_mana);
                    u.life = (u.life + life_gain).min(u.max_life);
                }
                true
            }
            codes::ability::DREADLORD_SLEEP => {
                self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, sleep: true, stun: true, ..Default::default() });
                true
            }
            codes::ability::BLOOD_MAGE_BANISH => {
                let b = Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, ethereal: true, move_factor: -self.d(a, "DataA", lvl), attack_factor: -self.d(a, "DataB", lvl), ..Default::default() };
                self.apply_buff(target, b);
                true
            }
            codes::ability::MOUNTAIN_KING_AVATAR => {
                let d = self.d(a, "Dur", lvl).max(self.d(a, "HeroDur", lvl));
                let b = Buff { id: buff, ability: a, level: lvl, caster: h, remaining: d, armor: self.d(a, "DataA", lvl), life_bonus: self.d(a, "DataB", lvl), damage_bonus: self.d(a, "DataC", lvl), magic_immune: true, ..Default::default() };
                let gain = b.life_bonus;
                self.apply_buff(h, b);
                if let Some(u) = self.unit_mut(h) {
                    u.max_life += gain;
                    u.life += gain;
                }
                true
            }
            codes::ability::BLADE_MASTER_WIND_WALK => {
                let d = self.d(a, "Dur", lvl).max(self.d(a, "HeroDur", lvl));
                let b = Buff { id: buff, ability: a, level: lvl, caster: h, remaining: d, invisible: true, move_factor: self.d(a, "DataB", lvl), backstab: self.d(a, "DataC", lvl), fade: self.d(a, "DataA", lvl), ..Default::default() };
                self.apply_buff(h, b);
                true
            }
            codes::ability::LICH_FROST_ARMOR | codes::ability::LICH_FROST_ARMOR_AUTOCAST => {
                let b = Buff { id: buff, ability: a, level: lvl, caster: h, remaining: self.d(a, "DataA", lvl), armor: self.d(a, "DataB", lvl), ..Default::default() };
                self.apply_buff(target, b);
                true
            }
            // Summons.
            codes::ability::FARSEER_SPIRIT_WOLF | codes::ability::ARCH_MAGE_WATER_ELEMENTAL | codes::ability::BLOOD_MAGE_PHOENIX | codes::ability::PRIESTESS_SCOUT | codes::ability::WARDEN_SPIRIT_OF_VENGEANCE | codes::ability::SHADOW_HUNTER_SERPENT_WARD_AOWD | codes::ability::SHADOW_HUNTER_SERPENT_WARD_AOSW => {
                let unit = id_from_str(self.objects.abilities.get(a).map(|o| o.level_str("UnitID", lvl)).unwrap_or_default().trim());
                let n = match code {
                    codes::ability::FARSEER_SPIRIT_WOLF => self.d(a, "DataB", lvl),
                    _ => self.d(a, "DataA", lvl),
                }
                .max(1.0) as i32;
                // Water Elemental, Spirit Wolf, and Phoenix come Area in front of their
                // caster (measured: a Water Elemental 199 ahead of an Archmage facing
                // its last target, 4 degrees off east).
                let ahead = matches!(code, codes::ability::ARCH_MAGE_WATER_ELEMENTAL | codes::ability::FARSEER_SPIRIT_WOLF | codes::ability::BLOOD_MAGE_PHOENIX);
                let (sx, sy) = if code == codes::ability::SHADOW_HUNTER_SERPENT_WARD_AOSW || code == codes::ability::SHADOW_HUNTER_SERPENT_WARD_AOWD {
                    (x, y)
                } else if ahead {
                    let f = self.unit(h).map_or(0.0, |u| u.facing).to_radians();
                    (cx + area * f.cos(), cy + area * f.sin())
                } else {
                    (cx, cy)
                };
                let life = self.d(a, "Dur", lvl);
                self.summon(h, owner, unit, n, sx, sy, life);
                true
            }
            // Force of Nature: trees in the area become treants.
            codes::ability::KEEPER_FORCE_OF_NATURE => {
                let unit = id_from_str(self.objects.abilities.get(a).map(|o| o.level_str("UnitID", lvl)).unwrap_or_default().trim());
                let n = self.d(a, "DataA", lvl).max(1.0) as usize;
                let trees: Vec<u32> = self.destructable_order.iter().copied().filter(|&t| self.is_tree_pub(t) && self.widget_pos(t).is_some_and(|p| (p.0 - x).hypot(p.1 - y) <= area)).take(n).collect();
                let life = self.d(a, "Dur", lvl);
                for t in trees {
                    let (px, py) = self.widget_pos(t).unwrap();
                    crate::natives::objects::kill_destructable_pub(self, vm, t);
                    self.summon(h, owner, unit, 1, px, py, life);
                }
                true
            }
            // Inferno: damage and a stun where it lands, then the infernal.
            // Inferno: the Infernal comes at once and lands DataC later, striking those
            // within Area for DataA and stunning them (measured: summoned 0.30 seconds after
            // the order, a footman beside struck for 50 at 1.30).
            codes::ability::DREADLORD_INFERNO => {
                let delay = self.d(a, "DataC", lvl);
                let unit = id_from_str(self.objects.abilities.get(a).map(|o| o.level_str("UnitID", lvl)).unwrap_or_default().trim());
                let life = self.d(a, "DataB", lvl);
                // It does nothing until it lands (measured: its burning first strikes at
                // 1.31 seconds).
                for infernal in self.summon(h, owner, unit, 1, x, y, life) {
                    if let Some(u) = self.unit_mut(infernal) {
                        u.paused = true;
                    }
                    self.pending_infernos.push((self.time + delay, h, a, lvl, x, y, infernal));
                }
                true
            }
            // Corpses: Animate Dead raises any, Resurrection friendly ones.
            codes::ability::DEATH_KNIGHT_ANIMATE_DEAD | codes::ability::PALADIN_RESURRECTION => {
                let n = self.d(a, "DataA", lvl).max(1.0) as usize;
                let corpses: Vec<u32> = self
                    .corpses_in(cx, cy, area.max(900.0))
                    .into_iter()
                    .filter(|&c| code == codes::ability::DEATH_KNIGHT_ANIMATE_DEAD || crate::natives::players::is_ally(self, owner, self.owner_of(c)))
                    .take(n)
                    .collect();
                let life = if code == codes::ability::DEATH_KNIGHT_ANIMATE_DEAD { self.d(a, "Dur", lvl) } else { 0.0 };
                // DataB: the raised are invulnerable, under the ability's buff (BUan).
                let invulnerable = self.d(a, "DataB", lvl) != 0.0;
                let buff = self.buff_of(a, lvl);
                for c in corpses {
                    let Some((px, py)) = self.unit(c).map(|u| (u.x, u.y)) else { continue };
                    // The unit itself comes back, whole, the caster's (measured: three
                    // footmen killed come back as themselves at 420 of 420, Resurrected
                    // or Animated, the Animated now the Death Knight's player's).
                    let r = c;
                    if let Some(u) = self.unit_mut(c) {
                        u.dead = false;
                        u.extra.decaying = false;
                        u.owner = owner;
                        u.life = u.max_life;
                        u.action = Action::Idle;
                        u.anim = "stand".into();
                        u.anim_serial = u.anim_serial.wrapping_add(1);
                        u.death_time = 0.0;
                    }
                    self.update_food();
                    if let Some(ru) = self.unit_mut(r) {
                        if life > 0.0 {
                            ru.timed_life = Some(life);
                        }
                        ru.extra.animated = invulnerable;
                    }
                    if invulnerable && buff != [0; 4] && r != 0 {
                        let remaining = if life > 0.0 { life } else { f32::INFINITY };
                        self.apply_buff(r, Buff { id: buff, ability: a, level: lvl, caster: h, remaining, invulnerable: true, ..Default::default() });
                    }
                    self.art_at(a, "TargetArt", px, py);
                }
                true
            }
            // Mass Teleport: the caster and units around it to a friendly unit.
            // Mass Teleport: the caster channels DataB seconds, then it and up to DataA of
            // its owner's units within Area go to the target (measured: a Staff of
            // Teleportation's hero arrives 3.06 seconds after it is used).
            codes::ability::ARCH_MAGE_MASS_TELEPORT => {
                let delay = self.d(a, "DataB", lvl).max(0.01);
                if let Some(u) = self.unit_mut(h) {
                    // The teleport comes when the delay is up; the channel lasts a step
                    // longer so that its last tick is not cut off.
                    u.channel = Some(Channel { ability: a, level: lvl, target, x, y, elapsed: 0.0, duration: delay + 0.05, interval: delay + 1.0, next: delay, waves: 0, link: 0, held: [0; 4], lanes: 0, ai_fails: 0, strikes: Vec::new(), struck: Vec::new() });
                }
                true
            }
            // Far Sight reveals the area for its duration.
            codes::ability::FARSEER_FAR_SIGHT => {
                let modifier = crate::fog::FogModifier { player: owner, state: crate::fog::FOG_VISIBLE, shape: crate::fog::FogShape::Circle(x, y, area), shared: true, after_units: false, active: true };
                let m = self.handles.insert(Obj::FogModifier(modifier));
                self.timed_removals.push((m, self.time + self.d(a, "Dur", lvl).max(1.0)));
                true
            }
            // Reveal (the Town Hall's, AIta): the area shows, and its invisible units, for
            // Dur.
            codes::ability::ITEM_DETECT_AOE => {
                let dur = self.d(a, "Dur", lvl).max(0.1);
                self.reveal_area(owner, x, y, area, dur, 0.0);
                self.effect_at(a, lvl, x, y, dur);
                true
            }
            // Flare: after DataB, the area shows, and its invisible units, for Dur.
            codes::ability::FLARE => {
                let (dur, delay) = (self.d(a, "Dur", lvl).max(0.1), self.d(a, "DataB", lvl));
                self.reveal_area(owner, x, y, area, dur, delay);
                self.effect_at(a, lvl, x, y, dur + delay);
                true
            }
            codes::ability::MILITIA => {
                self.take_up_arms(h, a, lvl);
                true
            }
            codes::ability::CONTROL_MAGIC => {
                self.control_magic(vm, h, a, lvl, target);
                true
            }
            codes::ability::SPELL_STEAL => {
                self.spell_steal(h, a, lvl, target);
                true
            }
            codes::ability::SPIRIT_LINK => {
                self.spirit_link(h, a, lvl, target);
                true
            }
            codes::ability::UNSTABLE_CONCOCTION => {
                self.unstable_concoction(vm, h, a, lvl, target);
                true
            }
            codes::ability::DEVOUR => {
                self.devour(h, a, lvl, target);
                true
            }
            codes::ability::MEAT_LOAD => {
                self.load_corpse(h, target);
                true
            }
            codes::ability::MEAT_DROP => {
                self.drop_corpses(h);
                true
            }
            // Parasite: DataA once a second for Dur, the first at once (measured: 5 at 0.44
            // seconds and each second after, for a parasite landing at 0.43), attacks
            // DataB and moves DataC slower.
            codes::ability::PARASITE => {
                let buff = self.buff_of(a, lvl);
                let dur = self.duration_for(a, lvl, target);
                self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, dps: self.d(a, "DataA", lvl), dps_every: 1.0, dps_next: 0.0, attack_factor: -self.d(a, "DataB", lvl), move_factor: -self.d(a, "DataC", lvl), ..Default::default() });
                true
            }
            // Pocket Factory: a factory (UnitID) for Dur at the point.
            codes::ability::TINKERER_SUMMON_FACTORY_LEVEL_0 => {
                let kind = crate::objects::id_from_str(self.objects.abilities.get(a).map(|o| o.level_str("UnitID", lvl)).unwrap_or_default().trim());
                let dur = self.duration_for(a, lvl, h);
                let every = self.d(a, "DataA", lvl);
                for f in self.summon(h, owner, kind, 1, x, y, dur) {
                    if let Some(u) = self.unit_mut(f) {
                        u.extra.factory = Some((a, lvl, every));
                    }
                }
                true
            }
            codes::ability::CRYPT_LORD_CARRION_SCARABS => {
                self.carrion_scarabs(h, a, lvl, target);
                true
            }
            codes::ability::BLADE_MASTER_MIRROR_IMAGE => {
                self.mirror_image(h, a, lvl);
                true
            }
            codes::ability::CRYPT_LORD_LOCUST_SWARM => {
                self.begin_swarm(h, a, lvl);
                true
            }
            codes::ability::POSSESSION_CHANNELING => {
                self.begin_possession(h, a, lvl, target);
                true
            }
            codes::ability::COUPLE_INSTANT_ARCHER_ACOI => {
                self.couple(h, a, lvl, target);
                true
            }
            codes::ability::DECOUPLE => {
                self.decouple(h, a, lvl);
                true
            }
            codes::ability::DETONATE => {
                self.detonate(vm, h, a, lvl, x, y);
                true
            }
            codes::ability::GRAB_TREE => {
                self.grab_tree(vm, h, a, lvl, target);
                true
            }
            codes::ability::EAT_TREE => {
                self.eat_tree(vm, h, a, lvl, target);
                true
            }
            codes::ability::VENGEANCE => {
                self.vengeance(h, a, lvl, target);
                true
            }
            // Mana Flare: the caster channels its flare for Dur.
            codes::ability::MANA_FLARE => {
                let duration = self.d(a, "Dur", lvl);
                let buff = self.buff_of(a, lvl);
                self.apply_buff(h, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: duration, ..Default::default() });
                if let Some(u) = self.unit_mut(h) {
                    u.channel = Some(Channel { ability: a, level: lvl, target: 0, x, y, elapsed: 0.0, duration, interval: duration + 1.0, next: duration + 1.0, waves: 0, link: 0, held: [0; 4], lanes: 0, ai_fails: 0, strikes: Vec::new(), struck: Vec::new() });
                }
                true
            }
            // Channel: the caster channels for DataA, Follow Through Time, with no effect
            // of its own (maps answer its spell events).
            codes::ability::ILLIDAN_CHANNEL => {
                let duration = self.d(a, "DataA", lvl);
                if duration > 0.0 {
                    if let Some(u) = self.unit_mut(h) {
                        u.channel = Some(Channel { ability: a, level: lvl, target, x, y, elapsed: 0.0, duration, interval: duration + 1.0, next: duration + 1.0, waves: 0, link: 0, held: [0; 4], lanes: 0, ai_fails: 0, strikes: Vec::new(), struck: Vec::new() });
                    }
                }
                true
            }
            codes::ability::CHIEFTAIN_REINCARNATION | codes::ability::DEMON_HUNTER_EVASION | codes::ability::BLADE_MASTER_CRITICAL_STRIKE | codes::ability::MOUNTAIN_KING_BASH | codes::ability::CRYPT_LORD_SPIKED_CARAPACE | codes::ability::KEEPER_THORNS_AURA | codes::ability::DREADLORD_VAMPIRIC_AURA => true,
            _ => false,
        }
    }

    /// Advances channeled spells: waves at their interval; moving, stun, or death stop
    /// them.
    pub fn update_channels(&mut self, vm: &mut Vm, dt: f32) {
        let casters: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| u.channel.is_some())).collect();
        for h in casters {
            let Some(u) = self.unit(h) else { continue };
            let Some(mut c) = u.channel.clone() else { continue };
            let stop = u.dead || !matches!(u.action, Action::Cast { ability, .. } if ability == c.ability) || self.buff_mods(h).4;
            if let Some(t) = (c.link != 0).then(|| self.channel_link_ends(h, c.target)).flatten() {
                if let Some(Obj::Lightning(l)) = self.handles.get_mut(c.link) {
                    l.from = t.0;
                    l.to = t.1;
                }
            }
            let target_gone = c.link != 0 && self.unit(c.target).is_none_or(|t| t.dead);
            if stop || target_gone {
                // An interrupted channel ends without finishing.
                self.release_channel(&c);
                self.unit_mut(h).unwrap().channel = None;
                use crate::event_ids::*;
                let ctx = EventCtx { target_unit: c.target, spell_ability: crate::objects::id_to_int(c.ability), order_x: c.x, order_y: c.y, ..Default::default() };
                self.queue_unit_event(h, EVENT_PLAYER_UNIT_SPELL_ENDCAST, EVENT_UNIT_SPELL_ENDCAST, ctx);
                continue;
            }
            c.elapsed += dt;
            c.next -= dt;
            if !c.strikes.is_empty() {
                for s in c.strikes.iter_mut() {
                    *s -= dt;
                }
                while c.strikes.first().is_some_and(|&s| s <= 0.0) {
                    c.strikes.remove(0);
                    self.blizzard_strike(vm, h, &mut c);
                }
            }
            while c.next <= 0.0 && c.elapsed <= c.duration + 1e-3 {
                self.channel_tick(vm, h, &mut c);
                c.next += c.interval;
                if c.waves > 0 {
                    c.waves -= 1;
                    if c.waves == 0 {
                        // Blizzard channels on through its last wave's second (measured:
                        // the Archmage's order is blizzard for 6.3 seconds, its cast
                        // point and six waves a second apart); the others end with
                        // their last wave.
                        if matches!(self.ability_code_str(c.ability), codes::ability::ARCH_MAGE_BLIZZARD | codes::ability::PIT_LORD_RAIN_OF_FIRE | codes::ability::ALCHEMIST_HEALING_SPRAY | codes::ability::TINKERER_CLUSTER_ROCKETS_LEVEL_0) {
                            c.next = f32::INFINITY;
                        } else {
                            c.elapsed = c.duration + 1.0;
                        }
                    }
                }
            }
            let done = c.elapsed >= c.duration;
            if done {
                self.release_channel(&c);
                if self.ability_code_str(c.ability) == codes::ability::POSSESSION_CHANNELING {
                    self.finish_possession(vm, h, c.target);
                    continue;
                }
            }
            let u = self.unit_mut(h).unwrap();
            if done {
                u.channel = None;
                u.casting = None;
                // Its order is done (measured: an Archmage's reads none once its Blizzard's
                // last wave has struck, nor after Mass Teleport, though it attacks after).
                match u.extra.resume.take() {
                    Some(r) => u.action = r,
                    None => {
                        u.action = Action::Idle;
                        u.order = Order::default();
                    }
                }
                use crate::event_ids::*;
                let ctx = EventCtx { target_unit: c.target, spell_ability: crate::objects::id_to_int(c.ability), order_x: c.x, order_y: c.y, ..Default::default() };
                self.queue_unit_event(h, EVENT_PLAYER_UNIT_SPELL_FINISH, EVENT_UNIT_SPELL_FINISH, ctx.clone());
                self.queue_unit_event(h, EVENT_PLAYER_UNIT_SPELL_ENDCAST, EVENT_UNIT_SPELL_ENDCAST, ctx);
            } else {
                u.channel = Some(c);
            }
        }
    }

    /// Mass Teleport's end: the caster and up to DataA of its owner's units within Area
    /// go to the target, or its point if it is gone.
    fn mass_teleport(&mut self, h: u32, a: Id, lvl: u32, target: u32, at: (f32, f32)) {
        let owner = self.owner_of(h);
        let area = self.d(a, "Area", lvl);
        let (cx, cy) = self.unit(h).map_or(at, |u| (u.x, u.y));
        let (tx, ty) = self.widget_pos(target).unwrap_or(at);
        let n = self.d(a, "DataA", lvl) as usize;
        let mut group: Vec<u32> = self.allies_in(owner, cx, cy, area).into_iter().filter(|&u| u != h && self.owner_of(u) == owner && self.unit(u).is_some_and(|u| !u.is_building)).take(n).collect();
        group.push(h);
        for (k, u) in group.into_iter().enumerate() {
            let ang = k as f32 * 0.9;
            let r = 40.0 * (k as f32).sqrt();
            if let Some(un) = self.unit_mut(u) {
                un.x = tx + r * ang.cos();
                un.y = ty + r * ang.sin();
                un.path.clear();
                if u != h {
                    un.action = Action::Idle;
                }
            }
        }
    }

    /// A Blizzard or Rain of Fire wave strikes: DataB to each unit in Area, a share of
    /// DataF at most when that is less, and DataD of it to structures; Rain of Fire
    /// leaves units burning DataE a second, in ticks a second apart from the strike,
    /// for Dur.  A paused unit is struck by the first wave that finds it and no other
    /// (measured: nine paused footmen take 16.7 each, DataF shared, from the first
    /// wave and nothing after; unpaused they are struck by every wave they stand in).
    fn blizzard_strike(&mut self, vm: &mut Vm, h: u32, c: &mut Channel) {
        let (a, lvl) = (c.ability, c.level);
        let area = self.d(a, "Area", lvl);
        let rain = self.ability_code_str(a) == codes::ability::PIT_LORD_RAIN_OF_FIRE;
        let targets: Vec<u32> = self
            .units_touching(c.x, c.y, area)
            .into_iter()
            .filter(|t| !(c.struck.contains(t) && self.unit(*t).is_some_and(|u| u.paused)))
            .filter(|&t| !rain || self.cast_target_error(h, a, t).is_none())
            .collect();
        let reduction = self.d(a, "DataD", lvl);
        let max = self.d(a, "DataF", lvl);
        let each = self.d(a, "DataB", lvl);
        let per = if max > 0.0 && !targets.is_empty() { each.min(max / targets.len() as f32) } else { each };
        let buff = self.buff_of(a, lvl);
        let (burn, dur) = (self.d(a, "DataE", lvl), self.d(a, "Dur", lvl));
        for t in targets {
            let k = if self.unit(t).is_some_and(|u| u.is_building) { reduction } else { 1.0 };
            self.spell_damage(vm, h, t, per * if k > 0.0 { k } else { 1.0 });
            if rain && burn > 0.0 && self.unit(t).is_some_and(|u| !u.is_building) {
                self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, dps: burn, dps_every: 1.0, dps_next: 0.0, ..Default::default() });
                // Its other buff (BNrf) goes on with it (measured: both show).
                let ids = self.objects.abilities.get(a).map(|o| o.level_str("BuffID", lvl)).unwrap_or_default();
                for other in ids.split(',').skip(1).map(|b| crate::objects::id_from_str(b.trim())).filter(|b| b[0] != 0) {
                    self.apply_buff(t, Buff { id: other, ability: a, level: lvl, caster: h, remaining: dur, ..Default::default() });
                }
            }
            if !c.struck.contains(&t) {
                c.struck.push(t);
            }
            // Blizzard marks what its waves strike (BHbz, its second buff, for a second:
            // measured, on a footman from its first strike to 0.8 seconds after the
            // last, gone 1.3 after) and shows its frost there (BHbd's Targetart).
            if !rain && self.unit(t).is_some_and(|u| !u.dead) {
                let ids = self.objects.abilities.get(a).map(|o| o.level_str("BuffID", lvl)).unwrap_or_default();
                let ids: Vec<Id> = ids.split(',').map(|b| id_from_str(b.trim())).filter(|b| b[0] != 0).collect();
                if let Some(&mark) = ids.get(1) {
                    self.apply_buff(t, Buff { id: mark, ability: a, level: lvl, caster: h, remaining: 1.0, ..Default::default() });
                }
                if let Some(frost) = ids.first().and_then(|&b| self.objects.buffs.get(b)).and_then(|o| o.list("Targetart").first().cloned()) {
                    let (tx, ty) = self.unit(t).map(|u| (u.x, u.y)).unwrap_or((c.x, c.y));
                    self.spawn_effect(&frost, tx, ty);
                }
            }
        }
    }

    fn channel_tick(&mut self, vm: &mut Vm, h: u32, c: &mut Channel) {
        // A computer's channel goes on only while its AI still likes the spot.
        if self.ai_channel_recheck(h, c) {
            return;
        }
        let (a, lvl) = (c.ability, c.level);
        let code = self.ability_code(a);
        let owner = self.owner_of(h);
        let area = self.d(a, "Area", lvl);
        match code.as_str() {
            codes::ability::ARCH_MAGE_MASS_TELEPORT => self.mass_teleport(h, a, lvl, c.target, (c.x, c.y)),
            codes::ability::ITEM_TOWN_PORTAL => self.town_portal(h, a, c.target, (c.x, c.y)),
            codes::ability::ALCHEMIST_HEALING_SPRAY | codes::ability::TINKERER_CLUSTER_ROCKETS_LEVEL_0 => self.spray_strike(vm, h, c),
            // Flame Strike's casting time is up: the fire comes (update_ground_effects).
            codes::ability::BLOOD_MAGE_FLAME_STRIKE => {
                let duration = self.d(a, "Dur", lvl);
                let interval = self.d(a, "DataB", lvl).max(0.05);
                self.ground_effects.push(GroundEffect { caster: h, owner, ability: a, level: lvl, x: c.x, y: c.y, elapsed: 0.0, duration, interval, next: 0.0, effect: 0 });
            }
            codes::ability::BEAST_MASTER_STAMPEDE => self.stampede_beast(h, c),
            codes::ability::FIRELORD_VOLCANO => self.volcano_wave(h, a),
            codes::ability::CLOUD_OF_FOG => {
                let buff = self.buff_of(a, lvl);
                let disarm = self.d(a, "DataA", lvl) as u8;
                let targs = self.objects.abilities.get(a).map(|o| o.level_str("targs", lvl).to_ascii_lowercase()).unwrap_or_default();
                for t in self.units_in(c.x, c.y, area) {
                    let ok = self.unit(t).is_some_and(|u| u.is_building || !targs.contains("structure"));
                    if ok && self.unit(t).is_some_and(|u| u.owner != owner) {
                        self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: 0.5, disarm, ..Default::default() });
                    }
                }
            }
            // Blizzard: a wave of shards over the area; friends are hit too.
            // Rain of Fire: a Blizzard wave that also leaves what it hits burning for DataE
            // a second for Dur.
            // Rain of Fire: as Blizzard, its strikes also leaving what they hit burning.
            codes::ability::PIT_LORD_RAIN_OF_FIRE => {
                c.strikes.push(0.9);
                self.art_at(a, "EffectArt", c.x, c.y);
            }
            // Blizzard: a wave's shards fall now and strike 0.9 seconds later
            // (FUN_6f4daef0's DAT_6fcd5414; measured: the first strike lands 1.2 seconds
            // after the order, the Archmage's 0.3 cast point and 0.9).
            // Its shards (DataC a wave, its effect's Effectart, a fall of 0.9 seconds
            // in its birth) land about the area, with its wave's sound (Effectsound).
            // Where they land is the art's own: not drawn from the game's generators.
            codes::ability::ARCH_MAGE_BLIZZARD => {
                c.strikes.push(0.9);
                let shard = self.efct_art(a, lvl);
                let n = self.d(a, "DataC", lvl).max(1.0) as u32;
                let seed = (self.time.to_bits() ^ h.rotate_left(7)).wrapping_mul(0x9e37_79b9);
                for k in 0..n {
                    let r1 = crate::rng::art_hash(seed, 2 * k);
                    let r2 = crate::rng::art_hash(seed, 2 * k + 1);
                    let (ang, d) = (r1 * std::f32::consts::TAU, area * r2.sqrt());
                    self.spawn_effect(&shard, c.x + d * ang.cos(), c.y + d * ang.sin());
                }
                let sound = self.objects.buffs.get(id_from_str(self.objects.abilities.get(a).map(|o| o.level_str("EfctID", lvl)).unwrap_or_default().trim())).map(|o| o.str("Effectsound")).unwrap_or_default();
                if !sound.is_empty() {
                    let z = self.ground_z(c.x, c.y);
                    self.requests.push(crate::world::Request::WorldSound { label: sound, x: c.x, y: c.y, z });
                }
            }
            codes::ability::PRIESTESS_STARFALL => {
                let reduction = self.d(a, "DataC", lvl);
                for t in self.enemies_in(owner, c.x, c.y, area) {
                    let k = if self.unit(t).is_some_and(|u| u.is_building) && reduction > 0.0 { reduction } else { 1.0 };
                    self.spell_damage(vm, h, t, self.d(a, "DataA", lvl) * k);
                }
            }
            codes::ability::KEEPER_TRANQUILITY => {
                for t in self.allies_in(owner, c.x, c.y, area) {
                    if self.unit(t).is_some_and(|u| !u.is_building) {
                        self.magic_heal(t, self.d(a, "DataA", lvl) * c.interval);
                    }
                }
            }
            // Death and Decay: a share of maximum life every second, to everything.
            codes::ability::LICH_DEATH_AND_DECAY => {
                let pct = self.d(a, "DataA", lvl);
                for t in self.units_in(c.x, c.y, area) {
                    let max = self.unit(t).map_or(0.0, |u| u.max_life);
                    self.spell_damage(vm, h, t, max * pct * c.interval);
                }
            }
            // Drain (Siphon Mana, Life Drain): each interval DataA life and DataB mana
            // from an enemy to the caster; to an ally the caster gives DataD life and
            // DataE mana a second, under DrainTransfersLife and DrainTransfersMana
            // (CAbilityDrain::vf265), paying all of it though the ally fills, and it
            // ends once the ally is full.
            codes::ability::BLOOD_MAGE_SIPHON_MANA if self.unit(c.target).is_some_and(|t| crate::natives::players::is_ally(self, owner, t.owner)) => {
                let life = if self.misc_f32("DrainTransfersLife", 1.0) != 0.0 { self.d(a, "DataD", lvl) * c.interval } else { 0.0 };
                let mana = if self.misc_f32("DrainTransfersMana", 1.0) != 0.0 { self.d(a, "DataE", lvl) * c.interval } else { 0.0 };
                let (life, mana) = self.unit(h).map_or((0.0, 0.0), |u| (life.min((u.life - 1.0).max(0.0)), mana.min(u.mana)));
                if let Some(u) = self.unit_mut(h) {
                    u.life -= life;
                    u.mana -= mana;
                }
                let mut full = true;
                if let Some(t) = self.unit_mut(c.target) {
                    t.life = (t.life + life).min(t.max_life);
                    t.mana = (t.mana + mana).min(t.max_mana);
                    full = (life == 0.0 || t.life >= t.max_life) && (mana == 0.0 || t.mana >= t.max_mana);
                }
                if full {
                    c.elapsed = c.duration + 1.0;
                }
            }
            codes::ability::BLOOD_MAGE_SIPHON_MANA => {
                let take = self.unit(c.target).map_or(0.0, |t| t.mana.min(self.d(a, "DataB", lvl)));
                // Mana alone drained, it ends as the target's runs out (measured: a
                // Sorceress siphoned to 0 at its third take, the Blood Mage's order
                // ended then, 3 of its 6 seconds left).
                if self.d(a, "DataA", lvl) <= 0.0 && self.unit(c.target).is_some_and(|t| t.mana - take <= 0.0) {
                    c.elapsed = c.duration + 1.0;
                }
                if let Some(t) = self.unit_mut(c.target) {
                    t.mana -= take;
                }
                if let Some(u) = self.unit_mut(h) {
                    u.mana = (u.mana + take).min(u.max_mana);
                }
                let life = self.d(a, "DataA", lvl);
                if life > 0.0 {
                    let before = self.unit(c.target).map_or(0.0, |t| t.life);
                    self.spell_damage(vm, h, c.target, life);
                    let taken = (before - self.unit(c.target).map_or(0.0, |t| t.life.max(0.0))).max(0.0);
                    if let Some(u) = self.unit_mut(h) {
                        u.life = (u.life + taken).min(u.max_life);
                    }
                }
            }
            // Big Bad Voodoo: allies around the caster cannot be hurt.
            codes::ability::SHADOW_HUNTER_VOODOOO => {
                let buff = self.buff_of(a, lvl);
                let (x, y) = self.unit(h).map_or((c.x, c.y), |u| (u.x, u.y));
                for t in self.allies_in(owner, x, y, area) {
                    if t != h {
                        self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: c.interval + 0.1, invulnerable: true, ..Default::default() });
                    }
                }
            }
            // Earthquake: buildings take damage; units slow.
            codes::ability::FARSEER_EARTHQUAKE => {
                let buff = self.buff_of(a, lvl);
                for t in self.enemies_in(owner, c.x, c.y, area) {
                    if self.unit(t).is_some_and(|u| u.is_building) {
                        self.spell_damage(vm, h, t, self.d(a, "DataB", lvl) * c.interval);
                    } else {
                        self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: c.interval + 0.1, move_factor: -self.d(a, "DataC", lvl), ..Default::default() });
                    }
                }
            }
            _ => {}
        }
    }

    /// Reincarnation: a hero with AOre rises where it fell after DataA seconds, when the
    /// ability was ready as it died.
    pub fn update_reincarnation(&mut self, dt: f32) {
        let heroes: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| u.dead && u.reincarnate.is_some())).collect();
        for h in heroes {
            let u = self.unit_mut(h).unwrap();
            let t = u.reincarnate.unwrap() - dt;
            if t > 0.0 {
                u.reincarnate = Some(t);
                continue;
            }
            u.reincarnate = None;
            let (x, y) = (u.x, u.y);
            let restore = u.extra.restore.take();
            let mana_before = u.mana;
            self.revive_hero(h, x, y);
            if let (Some((life, mana)), Some(u)) = (restore, self.unit_mut(h)) {
                if life > 0.0 {
                    u.life = life.min(u.max_life);
                }
                u.mana = if mana < 0.0 { mana_before.min(u.max_mana) } else { mana.min(u.max_mana) };
            } else if let Some(u) = self.unit_mut(h) {
                // Reincarnation restores all its mana (measured: a Tauren Chieftain
                // killed at 50 of 315 rises with 315).
                u.mana = u.max_mana;
            }
        }
    }

    /// Called as a unit dies: starts Reincarnation (the Tauren Chieftain's or the
    /// creeps', ACrn) if it has it ready.
    pub fn try_reincarnate(&mut self, vm: &mut Vm, h: u32) -> bool {
        let ability = self.ability_with_code(h, codes::ability::CHIEFTAIN_REINCARNATION).or_else(|| self.ability_with_code(h, codes::ability::REINCARNATION_CREEP));
        // An Ankh of Reincarnation (AIrc) in the inventory: back after DataA with DataB
        // life and DataC mana (-1 keeps it), the ankh spent; a hero's alone
        // (provisional).
        if ability.is_none() {
            if !self.unit(h).is_some_and(|u| u.is_hero) {
                return false;
            }
            let held = self.unit(h).map(|u| u.inventory.clone()).unwrap_or_default();
            for item in held {
                let Some(t) = self.item(item).map(|i| i.type_id) else { continue };
                let Some(a) = self.item_abilities(t).into_iter().find(|&a| self.ability_code_str(a) == codes::ability::ITEM_REINCARNATION) else { continue };
                let (delay, life, mana) = (self.d(a, "DataA", 1), self.d(a, "DataB", 1), self.d(a, "DataC", 1));
                // The ankh is used: its use events, as any item's (War Chasers announces
                // the rising on EVENT_PLAYER_UNIT_USE_ITEM), then it goes.
                let ctx = EventCtx { item, ..Default::default() };
                self.fire_unit_pair(vm, h, crate::event_ids::EVENT_PLAYER_UNIT_USE_ITEM, crate::event_ids::EVENT_UNIT_USE_ITEM, ctx);
                self.remove_item(item);
                let u = self.unit_mut(h).unwrap();
                u.reincarnate = Some(delay);
                u.extra.restore = Some((life, mana));
                return true;
            }
            return false;
        }
        let Some((a, lvl)) = ability else { return false };
        if self.unit(h).is_some_and(|u| u.cooldowns.get(&a).copied().unwrap_or(0.0) > 0.0) {
            return false;
        }
        let delay = self.d(a, "DataA", lvl);
        let cool = self.d(a, "Cool", lvl);
        let u = self.unit_mut(h).unwrap();
        u.cooldowns.insert(a, cool);
        u.reincarnate = Some(delay);
        true
    }

    /// Advances spells left on the ground.
    pub fn update_ground_effects(&mut self, vm: &mut Vm, dt: f32) {
        let mut effects = std::mem::take(&mut self.ground_effects);
        for e in &mut effects {
            e.elapsed += dt;
            e.next -= dt;
            // Effects that follow their caster end with it.
            let code = self.ability_code(e.ability);
            if matches!(code.as_str(), codes::ability::BLADE_MASTER_BLADESTORM | codes::ability::DEMON_HUNTER_IMMOLATION) {
                match self.unit(e.caster).filter(|u| !u.dead) {
                    Some(u) => {
                        e.x = u.x;
                        e.y = u.y;
                    }
                    None => e.elapsed = e.duration,
                }
            }
            while e.next <= 0.0 && e.elapsed < e.duration {
                e.next += e.interval;
                let area = self.d(e.ability, "Area", e.level);
                match code.as_str() {
                    // Flame Strike, from its casting time on: DataA every DataB for
                    // HeroDur, at most DataF in all each time, then DataC every DataD
                    // until Dur, to all its targets allow ("ground units", friends too),
                    // structures taking DataE of it.  Its pillar (Specialart) rises at
                    // the first, its embers (EfctID) burn the rest of the while.
                    codes::ability::BLOOD_MAGE_FLAME_STRIKE => {
                        let (a, lvl) = (e.ability, e.level);
                        // (The step's tick began an interval ago.)
                        let since = e.elapsed - (e.interval - e.next);
                        let full = self.d(a, "HeroDur", lvl);
                        // (Its Specialart lists a pillar for each level, each taller:
                        // FlameStrike1, FlameStrike2, FlameStrike; their birth is the
                        // whole of it, 7.2 seconds.  The embers die as it ends.)
                        if e.effect == 0 {
                            let pillars = self.objects.abilities.get(a).map(|o| o.list("Specialart")).unwrap_or_default();
                            let left = e.duration - e.elapsed;
                            if let Some(m) = pillars.get((lvl as usize).clamp(1, pillars.len().max(1)) - 1).cloned() {
                                self.art_for(&m, e.x, e.y, left);
                            }
                            let embers = self.efct_art(a, lvl);
                            e.effect = self.art_for(&embers, e.x, e.y, left).max(1);
                        }
                        let (damage, max) = if e.interval == self.d(a, "DataB", lvl).max(0.05) && since <= full + 1e-3 {
                            // The last full burn: the light ones follow every DataD from
                            // it (measured: the full nine 0.33 apart from 1.33 seconds
                            // after the spell, the first light one a second after the
                            // last full one, the last 10.0 after the spell).
                            if since + e.interval > full + 1e-3 {
                                let light = self.d(a, "DataD", lvl).max(0.05);
                                e.next += light - e.interval;
                                e.interval = light;
                            }
                            (self.d(a, "DataA", lvl), self.d(a, "DataF", lvl))
                        } else {
                            (self.d(a, "DataC", lvl), 0.0)
                        };
                        let targets: Vec<u32> = self.units_touching(e.x, e.y, area).into_iter().filter(|&t| self.cast_target_error(e.caster, a, t).is_none()).collect();
                        let each = if max > 0.0 && !targets.is_empty() { damage.min(max / targets.len() as f32) } else { damage };
                        let (reduction, buff) = (self.d(a, "DataE", lvl), self.buff_of(a, lvl));
                        for t in targets {
                            let k = if self.unit(t).is_some_and(|u| u.is_building) && reduction > 0.0 { reduction } else { 1.0 };
                            self.spell_damage(vm, e.caster, t, each * k);
                            // Its burning art (BHfs) on what it strikes.
                            if buff != [0; 4] && self.unit(t).is_some_and(|u| !u.dead && !u.is_building) {
                                self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: e.caster, remaining: e.interval + 0.1, ..Default::default() });
                            }
                        }
                    }
                    // Burning Oil: DataA every DataB to what it allows within Area,
                    // structures taking DataE of it, friends too; what it first burns
                    // catches fire (BuffID), DataC every DataD after for Dur (measured: a
                    // footman under a Demolisher's shell takes 6 then 6 half a second
                    // apart, then 3 a second and 2 after the first, the grunt beside it
                    // the same; the ground burns HeroDur, 1.01 seconds, with Area
                    // reaching the units' edges).
                    codes::ability::BALLS_OF_FIRE => {
                        let (a, lvl) = (e.ability, e.level);
                        let (dmg, reduction) = (self.d(a, "DataA", lvl), self.d(a, "DataE", lvl));
                        let (burn, every, dur, buff) = (self.d(a, "DataC", lvl), self.d(a, "DataD", lvl).max(0.05), self.d(a, "Dur", lvl), self.buff_of(a, lvl));
                        for t in self.units_touching(e.x, e.y, area) {
                            if self.cast_target_error(e.caster, a, t).is_some() {
                                continue;
                            }
                            let k = if self.unit(t).is_some_and(|u| u.is_building) && reduction > 0.0 { reduction } else { 1.0 };
                            self.spell_damage(vm, e.caster, t, dmg * k);
                            let burning = self.unit(t).is_some_and(|u| u.dead || u.buffs.iter().any(|b| b.ability == a && b.id == buff));
                            if !burning && burn > 0.0 {
                                self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: e.caster, remaining: dur, dps: burn / every * k, dps_every: every, dps_next: every, ..Default::default() });
                            }
                        }
                    }
                    // Monsoon: DataA every DataB to what it allows within Area, structures
                    // taking DataC of it.
                    codes::ability::MONSOON => {
                        let (dmg, reduction) = (self.d(e.ability, "DataA", e.level), self.d(e.ability, "DataC", e.level));
                        for t in self.units_in(e.x, e.y, area) {
                            if self.cast_target_error(e.caster, e.ability, t).is_some() {
                                continue;
                            }
                            let k = if self.unit(t).is_some_and(|u| u.is_building) && reduction > 0.0 { reduction } else { 1.0 };
                            self.spell_damage(vm, e.caster, t, dmg * k);
                        }
                    }
                    // Bladestorm strikes what its targets allow: ground units and
                    // structures (measured: a barracks struck with the footmen).
                    codes::ability::BLADE_MASTER_BLADESTORM => {
                        let dps = self.d(e.ability, "DataA", e.level);
                        for t in self.spell_enemies_in(e.caster, e.ability, e.x, e.y, area) {
                            self.spell_damage(vm, e.caster, t, dps * e.interval);
                        }
                    }
                    codes::ability::DEMON_HUNTER_IMMOLATION => {
                        // Immolation burns while the caster can pay its mana each second.
                        let drain = self.d(e.ability, "DataB", e.level);
                        let mana = self.unit(e.caster).map_or(0.0, |u| u.mana);
                        if mana < drain {
                            e.elapsed = e.duration;
                            let a = e.ability;
                            if let Some(u) = self.unit_mut(e.caster) {
                                u.buffs.retain(|b| b.ability != a);
                            }
                            break;
                        }
                        if let Some(u) = self.unit_mut(e.caster) {
                            u.mana -= drain;
                        }
                        // What its targets allow (enemy organic ground units: not
                        // structures, machines, or flyers), each burst with the buff's
                        // Specialart at its head.
                        let buff = self.buff_of(e.ability, e.level);
                        let (art, attach) = self.objects.buffs.get(buff).map(|o| (o.str("Specialart"), o.str("Specialattach"))).unwrap_or_default();
                        for t in self.enemies_in(e.owner, e.x, e.y, area) {
                            if self.cast_target_error(e.caster, e.ability, t).is_some() {
                                continue;
                            }
                            self.spell_damage(vm, e.caster, t, self.d(e.ability, "DataA", e.level));
                            if !art.is_empty() {
                                let fx = self.handles.insert_unseen(Obj::Effect(Effect { model: art.clone(), x: 0.0, y: 0.0, z: 0.0, target: Some((t, attach.clone())), destroyed: false, facing: 0.0 }));
                                self.effect_destroys.push((fx, self.time + 0.1));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        effects.retain(|e| e.elapsed < e.duration);
        effects.append(&mut self.ground_effects);
        self.ground_effects = effects;
        // Handles with a set lifetime (Far Sight's reveal).
        let now = self.time;
        let due: Vec<u32> = self.effect_destroys.iter().filter(|(_, t)| *t <= now).map(|(h, _)| *h).collect();
        self.effect_destroys.retain(|(_, t)| *t > now);
        for h in due {
            if let Some(Obj::Effect(e)) = self.handles.get_mut(h) {
                e.destroyed = true;
                self.dying_effects.push((h, now));
            }
        }
        let expired: Vec<u32> = self.timed_removals.iter().filter(|(_, t)| *t <= now).map(|(h, _)| *h).collect();
        self.timed_removals.retain(|(_, t)| *t > now);
        for h in expired {
            self.handles.remove(h);
        }
        let due: Vec<u32> = self.timed_activations.iter().filter(|(_, t)| *t <= now).map(|(h, _)| *h).collect();
        self.timed_activations.retain(|(_, t)| *t > now);
        for h in due {
            if let Some(Obj::FogModifier(m)) = self.handles.get_mut(h) {
                m.active = true;
            }
        }
        self.detect_areas.retain(|a| a.4 > now);
    }

    /// Shows a circle to a player, and the invisible units in it, `delay` from now for
    /// `dur`.
    pub(crate) fn reveal_area(&mut self, player: u8, x: f32, y: f32, r: f32, dur: f32, delay: f32) {
        let modifier = crate::fog::FogModifier { player, state: crate::fog::FOG_VISIBLE, shape: crate::fog::FogShape::Circle(x, y, r), shared: true, after_units: false, active: delay <= 0.0 };
        let m = self.handles.insert(Obj::FogModifier(modifier));
        if delay > 0.0 {
            self.timed_activations.push((m, self.time + delay));
        }
        self.timed_removals.push((m, self.time + delay + dur));
        self.detect_areas.push((player, x, y, r, self.time + delay + dur));
    }

    /// The ability's EfctID effect (its Effectart) at a point for a while.
    fn effect_at(&mut self, a: Id, lvl: u32, x: f32, y: f32, secs: f32) {
        let Some(id) = self.objects.abilities.get(a).map(|o| o.level_str("EfctID", lvl)).filter(|s| !s.trim().is_empty() && s.trim() != "_") else { return };
        let Some(model) = self.objects.buffs.get(crate::objects::id_from_str(id.trim())).and_then(|o| o.list("Effectart").first().cloned()).filter(|m| !m.is_empty()) else { return };
        let z = self.ground_z(x, y);
        let e = self.handles.insert_unseen(Obj::Effect(Effect { model, x, y, z, target: None, destroyed: false, facing: 0.0 }));
        self.timed_removals.push((e, self.time + secs));
    }

    /// The ability's channel lightning (its LightningEffect) from caster to target.
    fn channel_link(&mut self, a: Id, from: u32, to: u32) -> u32 {
        self.channel_link_nth(a, 0, from, to)
    }

    /// A lightning from `from` to `to` of the ability's `n`th LightningEffect.
    fn channel_link_nth(&mut self, a: Id, n: usize, from: u32, to: u32) -> u32 {
        let code = self.objects.abilities.get(a).map(|o| o.str("LightningEffect")).unwrap_or_default();
        let codes: Vec<&str> = code.split(',').map(str::trim).collect();
        let code = codes.get(n).or(codes.first()).copied().unwrap_or("").to_string();
        let Some((f, t)) = self.channel_link_ends(from, to) else { return 0 };
        if code.is_empty() {
            return 0;
        }
        let chain = self.chain.clone();
        let table = self.lightning_data.get_or_insert_with(|| chain.read_string("Splats\\LightningData.slk").map(|s| w3_formats::slk::Table::parse(&s)).unwrap_or_default());
        let n = |c: &str| table.get(&code, c).map(|v| v.as_str()).unwrap_or_default().trim().parse::<f32>().unwrap_or(255.0) / 255.0;
        let color = [n("R"), n("G"), n("B"), n("A")];
        self.handles.insert(Obj::Lightning(Lightning { code, check_visibility: false, from: f, to: t, color }))
    }

    fn channel_link_ends(&self, from: u32, to: u32) -> Option<([f32; 3], [f32; 3])> {
        let (f, t) = (self.unit(from)?, self.unit(to)?);
        let launch = self.objects.units.get(f.type_id).map_or(60.0, |o| o.real("launchZ"));
        let impact = self.objects.units.get(t.type_id).map_or(60.0, |o| o.real("impactZ"));
        Some(([f.x, f.y, self.ground_z(f.x, f.y) + f.fly_height + launch], [t.x, t.y, self.ground_z(t.x, t.y) + t.fly_height + impact]))
    }

    /// A channel's end lets its target go and takes down its lightning.
    fn release_channel(&mut self, c: &Channel) {
        if c.link != 0 {
            self.handles.remove(c.link);
        }
        // The caster's own channel buff ends too.
        if let Some(caster) = self.unit_order.iter().copied().find(|&u| self.unit(u).is_some_and(|x| x.channel.as_ref().is_some_and(|ch| ch.ability == c.ability && ch.target == c.target))) {
            if let Some(u) = self.unit_mut(caster) {
                for b in u.buffs.iter_mut().filter(|b| b.ability == c.ability) {
                    b.remaining = 0.0;
                }
            }
        }
        if c.held != [0; 4] {
            if let Some(t) = self.unit_mut(c.target) {
                for b in t.buffs.iter_mut().filter(|b| b.id == c.held) {
                    b.remaining = 0.0;
                }
            }
        }
    }
}

/// A unit caught by Impale: thrown when the wave reaches it, hurt when it lands.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Impale {
    pub at: f32,
    pub caster: u32,
    pub target: u32,
    pub ability: Id,
    pub level: u32,
    pub buff: [u8; 4],
    pub air: f32,
    pub damage: f32,
    pub landed: bool,
}

impl World {
    pub(crate) fn update_impales(&mut self, vm: &mut Vm) {
        let now = self.time;
        let due: Vec<Impale> = self.impales.iter().filter(|i| i.at <= now).cloned().collect();
        self.impales.retain(|i| i.at > now);
        for mut i in due {
            if self.unit(i.target).is_none_or(|u| u.dead) {
                continue;
            }
            if i.landed {
                self.spell_damage(vm, i.caster, i.target, i.damage);
            } else {
                let d = self.duration_for(i.ability, i.level, i.target) + i.air;
                self.apply_buff(i.target, Buff { id: i.buff, ability: i.ability, level: i.level, caster: i.caster, remaining: d, stun: true, ..Default::default() });
                i.at += i.air;
                i.landed = true;
                self.impales.push(i);
            }
        }
    }
}
