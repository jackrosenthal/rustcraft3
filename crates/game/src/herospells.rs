//! Hero spells of the Frozen Throne and neutral heroes, from their AbilityData fields as
//! AbilityMetaData names them: Acid Bomb, Breath of Fire, Charm, Cluster Rockets, Dark
//! Conversion, Drunken Haze, Doom, Dark Portal, Storm Earth and Fire, Finger of Death,
//! Forked Lightning, Healing Spray, Howl of Terror, Summon Lava Spawn, Mana Shield, Rain
//! of Chaos, the Beast Master's summons, Silence, Soul Burn, Transmute, Tornado, and Hex.

use w3_jass::Vm;

use crate::objects::{Id, id_from_str};
use crate::types::*;
use crate::world::World;
use crate::codes;

/// Healing Spray's and Cluster Rockets' first strike after the cast point, and how long
/// the channel holds past its last interval (measured: see `hero_spell_effect`).
const SPRAY_FIRST: f32 = 0.7;
const SPRAY_TAIL: f32 = 0.45;

impl World {
    fn lstr(&self, a: Id, field: &str, lvl: u32) -> String {
        self.objects.abilities.get(a).map(|o| o.level_str(field, lvl)).unwrap_or_default().trim().to_string()
    }

    fn buff0(&self, a: Id, lvl: u32) -> Id {
        id_from_str(self.lstr(a, "BuffID", lvl).split(',').next().unwrap_or("").trim())
    }

    /// Dark Conversion takes only units of its DataA race (commoner).
    pub(crate) fn converts_race(&self, a: Id, lvl: u32, target: u32) -> bool {
        let race = self.lstr(a, "DataA", lvl).to_ascii_lowercase();
        race.is_empty() || race == "-" || self.unit(target).and_then(|u| self.objects.units.get(u.type_id)).is_some_and(|o| o.text("race").eq_ignore_ascii_case(&race))
    }

    pub(crate) fn hero_spell_effect(&mut self, vm: &mut Vm, h: u32, a: Id, lvl: u32, code: &str, target: u32, (x, y): (f32, f32)) -> bool {
        let d = |w: &World, f: &str| w.data(a, f, lvl);
        let owner = self.unit(h).map_or(0, |u| u.owner);
        let buff = self.buff0(a, lvl);
        let dur = if self.hero_duration(target) { d(self, "HeroDur") } else { d(self, "Dur") };
        let (cx, cy) = self.unit(h).map(|u| (u.x, u.y)).unwrap_or((x, y));
        let (tx, ty) = self.widget_pos(target).unwrap_or((x, y));
        let area = d(self, "Area");
        match code {
            // Acid Bomb: the target loses DataC armor and takes DataD every DataF; others
            // within Area take DataE every DataF; the first at once (measured: a footman
            // bombed at 0.83 seconds takes 5 at 0.84 and each second after).
            codes::ability::ALCHEMIST_ACID_BOMB => {
                let every = d(self, "DataF").max(0.01);
                for t in self.enemies_in(owner, tx, ty, area) {
                    let dps = if t == target { d(self, "DataD") } else { d(self, "DataE") } / every;
                    let armor = if t == target { -d(self, "DataC") } else { 0.0 };
                    let dur = if self.hero_duration(t) { d(self, "HeroDur") } else { d(self, "Dur") };
                    self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, dps, dps_every: every, dps_next: 0.0, armor, ..Default::default() });
                }
            }
            // Breath of Fire: a cone DataC long widening from Area to DataD; DataA each up to
            // DataB in all.  Those under Drunken Haze catch fire: DataE once a second for
            // Dur, the first at once (measured: a footman not hazed takes 65 and no more;
            // one hazed takes 65 at 1.90 seconds, then 7 at 1.91 and each second to 5.91).
            codes::ability::BREWMASTER_BREATH_OF_FIRE => {
                let len = d(self, "DataC");
                let dir = (x - cx, y - cy);
                let n = dir.0.hypot(dir.1).max(1.0);
                let end = (cx + dir.0 / n * len, cy + dir.1 / n * len);
                // The cone's half width grows from Area to DataD along its length, a
                // unit's collision beyond (measured under Wine: of paused footmen before
                // a level 1 breath, one 197 along and 189 aside is struck, ones 133 along
                // and 221 aside and 197 along and 253 aside are not).
                let targets = self.line_units_pub(owner, (cx, cy), end, area * 2.0, d(self, "DataD") * 2.0);
                self.capped_damage_pub(vm, h, &targets, d(self, "DataA"), d(self, "DataB"));
                // Its wave (Missileart) rolls out the cone's length.
                self.throw_bottles(h, a, 1, end.0, end.1, 0.0);
                for t in targets {
                    let hazed = self.unit(t).is_some_and(|u| u.buffs.iter().any(|b| self.ability_code_str(b.ability) == codes::ability::BREWMASTER_DRUNKEN_HAZE));
                    if hazed {
                        self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, dps: d(self, "DataE"), dps_every: 1.0, dps_next: 0.0, ..Default::default() });
                    }
                }
            }
            // Charm and Dark Conversion: the target becomes the caster's (Dark Conversion
            // also turns it into UnitID).
            codes::ability::DARK_RANGER_CHARM => {
                if let Some(u) = self.unit_mut(target).filter(|u| !u.is_hero) {
                    u.owner = owner;
                    u.action = Action::Idle;
                }
            }
            // Soul Preservation (CAbilitySoulPreservation, CBuffSoulPreservation): the
            // target is held, untouchable, for Dur (HeroDur); then it is the caster's
            // (update_buffs).
            codes::ability::MALGANIS_SOUL_PRESERVATION => {
                if self.unit(target).is_some_and(|u| !u.is_hero) {
                    let dur = self.duration_for(a, lvl, target);
                    self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, stun: true, invulnerable: true, magic_immune: true, ..Default::default() });
                    if let Some(u) = self.unit_mut(target) {
                        u.action = Action::Idle;
                    }
                }
            }
            // Dark Conversion (CAbilityDarkConversion, CBuffDarkConversion): the target
            // sleeps under the buff for Dur (HeroDur); when it ends with the target alive
            // the target becomes UnitID for the caster (update_buffs).
            codes::ability::MALGANIS_DARK_CONVERSION => {
                if self.unit(target).is_some_and(|u| !u.is_hero) && self.converts_race(a, lvl, target) {
                    let dur = self.duration_for(a, lvl, target);
                    self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, stun: true, ..Default::default() });
                    if let Some(u) = self.unit_mut(target) {
                        u.action = Action::Idle;
                    }
                }
            }
            // Cluster Rockets and Healing Spray are channeled: DataC rockets (bottles,
            // Missileart) are thrown at the area, and from SPRAY_FIRST after the cast
            // point, every DataB, what it allows within Area takes DataA (`spray_strike`):
            // the rockets' DataF / DataB strikes (four of 8.75: the tooltip's "up to 35"),
            // the spray's DataF waves.  The channel lasts SPRAY_TAIL past the last
            // interval.  (Measured under Wine: a Tinker's strikes on a footman come 0.7,
            // 0.95, 1.2 and 1.45 s after its mana is spent, its order clusterrockets for
            // 2.15 s; an Alchemist's heals 0.7, 1.7 and 2.7 s after, its order healingspray
            // for 4.15 s.)
            codes::ability::TINKERER_CLUSTER_ROCKETS_LEVEL_0 | codes::ability::ALCHEMIST_HEALING_SPRAY => {
                let interval = d(self, "DataB").max(0.05);
                let waves = if code == codes::ability::ALCHEMIST_HEALING_SPRAY { d(self, "DataF") } else { (d(self, "DataF") / interval + 1e-3).floor() }.max(1.0) as u32;
                self.throw_bottles(h, a, d(self, "DataC") as usize, x, y, area);
                let duration = SPRAY_FIRST + waves as f32 * interval + SPRAY_TAIL;
                if let Some(u) = self.unit_mut(h) {
                    u.channel = Some(Channel { ability: a, level: lvl, target: 0, x, y, elapsed: 0.0, duration, interval, next: SPRAY_FIRST, waves, link: 0, held: [0; 4], lanes: 0, ai_fails: 0, strikes: Vec::new(), struck: Vec::new() });
                }
            }
            // Drunken Haze: within Area, DataB more misses and DataC slower movement.
            codes::ability::BREWMASTER_DRUNKEN_HAZE => {
                for t in self.enemies_in(owner, tx, ty, area) {
                    let dur = if self.hero_duration(t) { d(self, "HeroDur") } else { d(self, "Dur") };
                    self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, miss_chance: d(self, "DataB"), move_factor: -d(self, "DataC"), attack_factor: -d(self, "DataD"), ..Default::default() });
                }
            }
            // Doom: DataA a second, silenced, until death; then DataB of UnitID rise for
            // DataC (see on_death_buffs).
            codes::ability::PIT_LORD_DOOM => self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: f32::INFINITY, dps: d(self, "DataA"), silence: true, ..Default::default() }),
            // Dark Portal: between DataB and DataC of the DataA types come through.
            codes::ability::DARK_PORTAL => {
                let types: Vec<Id> = self.lstr(a, "DataA", lvl).split(',').map(|s| id_from_str(s.trim())).filter(|i| i[0] != 0).collect();
                let (lo, hi) = (d(self, "DataB") as i32, d(self, "DataC") as i32);
                let n = self.rng.int(lo, hi.max(lo));
                for k in 0..n {
                    let t = types[(k as usize) % types.len().max(1)];
                    self.summon(h, owner, t, 1, x, y, 0.0);
                }
            }
            // Storm, Earth and Fire: the hero splits into the DataA spirits for Dur.
            codes::ability::BREWMASTER_STORM_EARTH_AND_FIRE => {
                let types: Vec<Id> = self.lstr(a, "DataA", lvl).split(',').map(|s| id_from_str(s.trim())).filter(|i| i[0] != 0).collect();
                let life = d(self, "Dur");
                // Each stands Area from the hero, the first north of it and the others a
                // third of a turn on (measured: 128 away at 90, -30 and 210 degrees).
                let mut spirits = Vec::new();
                for (k, t) in types.into_iter().enumerate() {
                    let ang = (90.0 - 120.0 * k as f32).to_radians();
                    spirits.extend(self.summon(h, owner, t, 1, cx + area * ang.cos(), cy + area * ang.sin(), life));
                }
                if let Some(u) = self.unit_mut(h) {
                    u.hidden = true;
                    u.action = Action::Idle;
                    u.extra.split = Some((life, spirits));
                }
            }
            // Finger of Death: DataC damage.
            codes::ability::FINGER_OF_DEATH => {
                self.ability_bolt(a, true, h, target);
                self.spell_damage(vm, h, target, d(self, "DataC"))
            }
            // Forked Lightning: DataA to at most DataB in a cone DataC long ending DataD wide.
            codes::ability::SEA_WITCH_FORKED_LIGHTNING => {
                let len = d(self, "DataC");
                let dir = (tx - cx, ty - cy);
                let n = dir.0.hypot(dir.1).max(1.0);
                let end = (cx + dir.0 / n * len, cy + dir.1 / n * len);
                let mut targets = self.line_units_pub(owner, (cx, cy), end, area * 2.0, d(self, "DataD") * 2.0);
                targets.retain(|&t| t != target);
                targets.insert(0, target);
                targets.truncate(d(self, "DataB").max(1.0) as usize);
                for t in targets {
                    self.ability_bolt(a, true, h, t);
                    self.spell_damage(vm, h, t, d(self, "DataA"));
                }
            }
            // Howl of Terror: enemies within Area deal DataA less damage.
            codes::ability::PIT_LORD_HOWL_OF_TERROR => {
                for t in self.enemies_in(owner, cx, cy, area) {
                    let dur = if self.hero_duration(t) { d(self, "HeroDur") } else { d(self, "Dur") };
                    self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, damage_factor: -d(self, "DataA"), ..Default::default() });
                }
            }
            // The Beast Master's and Firelord's summons: DataA of UnitID for Dur (a Lava
            // Spawn splits as it fights: `lava_spawn_hit`).
            codes::ability::BEAST_MASTER_SUMMON_BEAR | codes::ability::BEAST_MASTER_SUMMON_QUILBEAST | codes::ability::BEAST_MASTER_SUMMON_HAWK | codes::ability::FIRELORD_SUMMON_LAVA_SPAWN => {
                let unit = id_from_str(&self.lstr(a, "UnitID", lvl));
                let n = d(self, "DataA").max(1.0) as i32;
                for s in self.summon(h, owner, unit, n, cx, cy, d(self, "Dur")) {
                    if code == codes::ability::FIRELORD_SUMMON_LAVA_SPAWN {
                        if let Some(u) = self.unit_mut(s) {
                            u.extra.lava = Some((a, lvl, 0, 0, None));
                        }
                    }
                }
            }
            // Mana Shield (manashieldon; manashieldoff ends it, `toggle_off_order`): DataB
            // of the damage taken comes off mana instead, DataA damage a point of mana.
            codes::ability::SEA_WITCH_MANA_SHIELD => {
                if !self.unit(h).is_some_and(|u| u.buffs.iter().any(|b| b.ability == a)) {
                    self.apply_buff(h, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: f32::INFINITY, mana_shield: (d(self, "DataA"), d(self, "DataB")), ..Default::default() });
                }
            }
            // Rain of Chaos: DataB units of the DataA ability's UnitID land within Area.
            codes::ability::RAIN_OF_CHAOS => {
                let inf = id_from_str(&self.lstr(a, "DataA", lvl));
                let unit = id_from_str(self.objects.abilities.get(inf).map(|o| o.level_str("UnitID", 1)).unwrap_or_default().trim());
                let life = self.objects.abilities.get(inf).map_or(0.0, |o| o.level_real("Dur", 1));
                for _ in 0..d(self, "DataB") as i32 {
                    let ang = self.rng.int(0, 359) as f32;
                    let r = self.rng.int(0, area as i32) as f32;
                    let (px, py) = (x + r * ang.to_radians().cos(), y + r * ang.to_radians().sin());
                    self.summon(h, owner, unit, 1, px, py, life);
                }
            }
            // Silence: no spells within Area for Dur.
            codes::ability::DARK_RANGER_SILENCE => {
                for t in self.enemies_in(owner, x, y, area) {
                    let dur = if self.hero_duration(t) { d(self, "HeroDur") } else { d(self, "Dur") };
                    self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, silence: true, ..Default::default() });
                }
            }
            // Soul Burn: DataA every DataB, DataC less damage, silenced.
            // Soul Burn strikes once a second, the first at once (measured: 7.14 at 0.68
            // seconds, 1.68, and on to 11.68).
            codes::ability::FIRELORD_SOUL_BURN => self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, dps: d(self, "DataA") / d(self, "DataB").max(0.01), dps_every: 1.0, dps_next: 0.0, damage_factor: -d(self, "DataC"), silence: true, ..Default::default() }),
            // Transmute: a unit up to level DataC dies for DataA of its gold cost.
            codes::ability::ALCHEMIST_TRANSMUTE => {
                let Some(u) = self.unit(target).filter(|u| !u.is_hero && u.level <= d(self, "DataC") as i32) else { return true };
                let gold = self.objects.units.get(u.type_id).map_or(0.0, |o| o.real("goldcost")) * d(self, "DataA");
                *self.players[owner as usize].state.entry(player_state::RESOURCE_GOLD).or_insert(0) += gold as i32;
                crate::natives::units::kill_unit(self, vm, target, h);
            }
            // Tornado: UnitID at the point for Dur.
            codes::ability::SEA_WITCH_TORNADO => {
                let unit = id_from_str(&self.lstr(a, "UnitID", lvl));
                self.summon(h, owner, unit, 1, x, y, d(self, "Dur"));
            }
            // Hex: the target becomes one of the critters for its movement (DataB ground,
            // DataC air, DataD amphibious, DataE water) for Dur.
            codes::ability::SHADOW_HUNTER_HEX => {
                let field = match self.move_kind(target) {
                    crate::pathing::Move::Fly => "DataC",
                    crate::pathing::Move::Amphibious => "DataD",
                    crate::pathing::Move::Float => "DataE",
                    _ => "DataB",
                };
                let list: Vec<Id> = self.lstr(a, field, lvl).split(',').map(|s| id_from_str(s.trim())).filter(|i| i[0] != 0).collect();
                if list.is_empty() {
                    return true;
                }
                let to = list[self.rng.int(0, list.len() as i32 - 1) as usize];
                // As Polymorph: the unit stays what it was, shown as the critter.
                let speed = self.objects.units.get(to).map_or(0.0, |o| o.real("spd"));
                self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, shown_as: Some(to), move_set: speed, disarm: 3, silence: true, ..Default::default() });
            }
            _ => return false,
        }
        true
    }

    /// A strike of Healing Spray or Cluster Rockets (see `hero_spell_effect`): each target
    /// the ability allows within Area takes DataA, at most DataD in all, structures DataE
    /// of it; the healed show BNhs till the next wave (none after the last, as measured), the thrown bottles of the next
    /// wave in the air; the rockets stun from their first strike to their last (measured:
    /// the footman's BNcs from the first strike to the fourth).
    pub(crate) fn spray_strike(&mut self, vm: &mut Vm, h: u32, c: &mut Channel) {
        let (a, lvl) = (c.ability, c.level);
        let heal = self.ability_code_str(a) == codes::ability::ALCHEMIST_HEALING_SPRAY;
        let d = |w: &World, f: &str| w.data(a, f, lvl);
        let area = d(self, "Area");
        let targets: Vec<u32> = self.units_in_pub(c.x, c.y, area).into_iter().filter(|&t| self.cast_target_error(h, a, t).is_none()).collect();
        let (each, max, building) = (d(self, "DataA"), d(self, "DataD"), d(self, "DataE"));
        let each = if max > 0.0 && !targets.is_empty() { each.min(max / targets.len() as f32) } else { each };
        let buff = self.buff0(a, lvl);
        // (`waves` counts this one still.)
        let left = c.waves.saturating_sub(1) as f32 * c.interval;
        for t in targets {
            if heal {
                self.magic_heal(t, each);
                if c.waves > 1 {
                    self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: c.interval, ..Default::default() });
                }
                continue;
            }
            let k = if self.unit(t).is_some_and(|u| u.is_building) && building > 0.0 { building } else { 1.0 };
            self.spell_damage(vm, h, t, each * k);
            if left > 0.0 {
                self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: left, stun: true, ..Default::default() });
            }
        }
        if heal && c.waves > 1 {
            self.throw_bottles(h, a, d(self, "DataC") as usize, c.x, c.y, area);
        }
        // The last strike lets the stunned go, a paused one too (measured: a paused
        // footman's BNcs gone with the fourth strike; a paused unit's buffs otherwise
        // hold, `update_buffs`).
        if !heal && c.waves <= 1 {
            let held: Vec<u32> = self.unit_order.iter().copied().filter(|&t| self.unit(t).is_some_and(|u| u.buffs.iter().any(|b| b.ability == a && b.caster == h))).collect();
            for t in held {
                let Some(u) = self.unit_mut(t) else { continue };
                let effects: Vec<u32> = u.buffs.iter().filter(|b| b.ability == a && b.caster == h).map(|b| b.effect).collect();
                u.buffs.retain(|b| !(b.ability == a && b.caster == h));
                for e in effects {
                    self.remove_buff_effect(e);
                }
            }
        }
    }

    /// A Lava Spawn's attack: after DataC of them it stops for DataB, held and its
    /// summoned time standing still, then splits (`update_lava_spawns`).  (Measured
    /// under Wine: a level 3 spawn on a paused Pit Lord strikes 15 times 1.5 s apart,
    /// stands 5 s, and a second spawn appears; each splits again after 15 more.)
    pub(crate) fn lava_spawn_hit(&mut self, h: u32) {
        let Some((a, lvl, generation, hits, None)) = self.unit(h).and_then(|u| u.extra.lava) else { return };
        let hits = hits + 1;
        let (need, generations, delay) = (self.data(a, "DataC", lvl).max(1.0) as u32, self.data(a, "DataF", lvl) as u32, self.data(a, "DataB", lvl));
        // (One of the last generation splits no more: provisional, the limit's reading;
        // the first and second generations were seen to split.)
        let splits = hits >= need && generation + 1 < generations.max(1);
        let Some(u) = self.unit_mut(h) else { return };
        u.extra.lava = Some((a, lvl, generation, if splits { 0 } else { hits }, splits.then_some(delay)));
        if splits {
            u.extra.timed_life_paused = true;
            self.apply_buff(h, Buff { ability: a, level: lvl, caster: h, remaining: delay, stun: true, ..Default::default() });
        }
    }

    /// Lava Spawns waiting to split: when the wait is up, the spawn's summoned time
    /// grows by DataE and a new spawn of its type, one generation on, stands beside it
    /// with as much time left (measured: the first spawn, split twice, and its three
    /// offspring all lapse between 106 and 108 s, the first summoned at 2.5 s for 70).
    pub fn update_lava_spawns(&mut self, dt: f32) {
        let waiting: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead && matches!(u.extra.lava, Some((.., Some(_)))))).collect();
        for h in waiting {
            let Some((a, lvl, generation, hits, Some(left))) = self.unit(h).and_then(|u| u.extra.lava) else { continue };
            let left = left - dt;
            if left > 1e-4 {
                self.unit_mut(h).unwrap().extra.lava = Some((a, lvl, generation, hits, Some(left)));
                continue;
            }
            let more = self.data(a, "DataE", lvl);
            let Some(u) = self.unit_mut(h) else { continue };
            u.extra.lava = Some((a, lvl, generation + 1, hits, None));
            u.extra.timed_life_paused = false;
            if let Some(t) = u.timed_life.as_mut() {
                *t += more;
            }
            let (owner, ty, x, y, life) = (u.owner, u.type_id, u.x, u.y, u.timed_life.unwrap_or(0.0));
            for s in self.summon(h, owner, ty, 1, x + 48.0, y, life.max(0.1)) {
                if let Some(n) = self.unit_mut(s) {
                    n.extra.lava = Some((a, lvl, generation + 1, 0, None));
                }
            }
        }
    }

    /// Throws `n` of an ability's missiles (Missileart, Missilespeed, Missilearc) from
    /// the caster at points spread over a circle of `area` around a point, for show:
    /// Healing Spray's bottles, Cluster Rockets' rockets.  Returns how long the flight
    /// to the middle takes.  (The spread is fixed, not drawn: the original's draws are
    /// not read.)
    pub(crate) fn throw_bottles(&mut self, h: u32, a: Id, n: usize, x: f32, y: f32, area: f32) -> f32 {
        let Some((sx, sy)) = self.unit(h).map(|u| (u.x, u.y)) else { return 0.0 };
        let model = self.profile_art(a, "Missileart");
        let speed = self.profile_art(a, "Missilespeed").trim().parse().unwrap_or(1000.0f32).max(1.0);
        let arc = self.profile_art(a, "Missilearc").trim().parse().unwrap_or(0.0);
        let z = self.ground_z(sx, sy) + 60.0;
        for k in 0..n {
            // Golden-angle steps, out to the edge.
            let (ang, r) = (k as f32 * 2.399_963, area * ((k as f32 + 0.5) / n.max(1) as f32).sqrt());
            let at = (x + r * ang.cos(), y + r * ang.sin());
            if model.is_empty() {
                break;
            }
            self.missiles.push(crate::sim::Missile { id: 0, source: h, target: 0, model: model.clone(), x: sx, y: sy, z, speed, arc, damage: 0.0, attack_type: String::new(), start: (sx, sy), spell: None, weapon: None, impact: Some(at), bounces: 0, hit: Vec::new(), stampede: None, rock: None, reflected: false, bullet: None });
        }
        (x - sx).hypot(y - sy) / speed
    }

    /// Storm, Earth and Fire ends: the hero returns where a spirit stands; with all
    /// three dead before their time it dies ("If any of them survive until the end of
    /// their summoned timer, the Brewmaster is reborn").
    pub fn update_splits(&mut self, vm: &mut Vm, dt: f32) {
        let split: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| u.extra.split.is_some())).collect();
        for h in split {
            let (left, spirits) = self.unit(h).and_then(|u| u.extra.split.clone()).unwrap();
            let alive: Vec<u32> = spirits.iter().copied().filter(|&s| self.unit(s).is_some_and(|u| !u.dead)).collect();
            // (A spirit whose summoned time ran out this step, the split's own, survived.)
            let lasted: Vec<u32> = spirits.iter().copied().filter(|&s| self.unit(s).is_some_and(|u| !u.dead || u.timed_life.is_some_and(|t| t <= 0.0))).collect();
            let left = left - dt;
            if left > 0.0 && !alive.is_empty() {
                self.unit_mut(h).unwrap().extra.split = Some((left, spirits));
                continue;
            }
            // (All dead, the hero falls where the last of them fell: measured, the
            // Brewmaster's corpse where the third spirit killed stood.)
            let at = lasted.first().or(spirits.last()).and_then(|&s| self.unit(s).map(|u| (u.x, u.y)));
            let reborn = !lasted.is_empty();
            for s in alive {
                crate::natives::units::remove_unit(self, s);
            }
            if let Some(u) = self.unit_mut(h) {
                u.extra.split = None;
                u.hidden = false;
                if let Some((x, y)) = at {
                    u.x = x;
                    u.y = y;
                }
            }
            if !reborn {
                crate::natives::units::kill_unit(self, vm, h, 0);
            }
        }
    }
}
