//! Passive unit abilities: detection (True Sight, Magic Sentry, Detector), Permanent
//! Invisibility, Ultravision, Hardened Skin, Spiked Barricades, Pulverize, Slow
//! Poison, Corrosive Breath, and Kaboom.

use w3_jass::Vm;

use crate::objects::{Id, id_from_str};
use crate::types::*;
use crate::world::World;
use crate::codes;

/// Abilities that reveal invisible units within their cast range.
const DETECTORS: [&str; 4] = [codes::ability::DETECT_SHADE, codes::ability::DETECT_MAGIC_SENTINEL, codes::ability::DETECTOR, codes::ability::DETECT_GYROCOPTER];

/// The stacking poisons: each ability's caster's stack info buff (the engine's own code)
/// and the shared strike's buff it makes when its data names none (CAbilitySlowPoison
/// vf211 `FUN_6f623170` with CBuffSlowPoisonStackInfo vf213 `FUN_6f6236e0`;
/// CAbilityPoisonAttack vf211 `FUN_6f622ee0`).
pub(crate) const STACKING_POISONS: [(&str, &Id, &Id); 2] = [
    (codes::ability::SLOW_POISON, codes::buff::id::SLOW_POISON_STACK_INFO, codes::buff::id::SLOW_POISON_BSSD),
    (codes::ability::POISON_ATTACK, codes::buff::id::POISON_ATTACK_STACK_INFO, codes::buff::id::POISON_BPSD),
];

impl World {
    fn passive(&self, h: u32, code: &str) -> Option<(Id, u32)> {
        let u = self.unit(h)?;
        u.abilities.iter().find(|(a, _)| self.ability_code(*a) == code && self.ability_enabled(u.owner, *a)).map(|&(a, l)| (a, l.max(1) as u32))
    }

    /// Permanent Invisibility (Apiv).
    pub fn permanently_invisible(&self, u: &Unit) -> bool {
        // Permanent Invisibility, and the Shade's Ghost.
        u.abilities.iter().any(|(a, _)| matches!(self.ability_code(*a).as_str(), codes::ability::PERMANENT_INVISIBILITY | codes::ability::GHOST)) || self.mine_armed(u)
    }

    /// Whether `player` (or a player sharing vision with it) has a detector in range of
    /// unit `h`.
    pub fn detected_by(&self, h: u32, player: u8) -> bool {
        let Some(t) = self.unit(h) else { return false };
        // Reveal and Flare areas.
        let sees = |p: u8| p == player || self.players.get(p as usize).is_some_and(|o| o.alliances[player as usize % PLAYER_COUNT][crate::fog::ALLIANCE_SHARED_VISION]);
        if self.detect_areas.iter().any(|&(p, x, y, r, until)| until > self.time && sees(p) && (t.x - x).hypot(t.y - y) <= r) {
            return true;
        }
        self.unit_order.iter().filter_map(|&d| self.unit(d)).any(|d| {
            if d.dead || d.hidden {
                return false;
            }
            let ours = d.owner == player || self.players.get(d.owner as usize).is_some_and(|o| o.alliances[player as usize % PLAYER_COUNT][crate::fog::ALLIANCE_SHARED_VISION]);
            ours && d.abilities.iter().any(|&(a, l)| DETECTORS.contains(&self.ability_code(a).as_str()) && self.ability_enabled(d.owner, a) && (d.x - t.x).hypot(d.y - t.y) <= self.data(a, "Rng", l.max(1) as u32))
        })
    }

    /// Ultravision (Ault): day sight at night.
    pub fn ultravision(&self, u: &Unit) -> bool {
        u.abilities.iter().any(|(a, _)| self.ability_code(*a) == codes::ability::ULTRAVISION) || self.upgrade_bonus(u.owner, u.type_id).ultravision
    }

    /// Hardened Skin (Assk): a DataA% chance to take DataC less damage, but at least
    /// DataB, from ranged (DataD) and melee (DataE) attacks.
    pub fn hardened_skin(&mut self, target: u32, melee: bool, dmg: f32) -> f32 {
        let Some((a, l)) = self.passive(target, codes::ability::HARDENED_SKIN) else { return dmg };
        let applies = if melee { self.data(a, "DataE", l) != 0.0 } else { self.data(a, "DataD", l) != 0.0 };
        if !applies || !self.prd_roll(target, a, self.data(a, "DataA", l)) {
            return dmg;
        }
        (dmg - self.data(a, "DataC", l)).max(self.data(a, "DataB", l).min(dmg))
    }

    /// Spiked Barricades (Aspi): melee attackers of the structure take the owner's
    /// research rspi damage.
    pub fn spiked_barricades(&self, target: u32) -> f32 {
        let Some(t) = self.unit(target) else { return 0.0 };
        if self.passive(target, codes::ability::SPIKED_BARRICADES).is_none() {
            return 0.0;
        }
        self.upgrade_bonus(t.owner, t.type_id).spikes
    }

    /// Frost Attack's slow (ability `a` at level `l`), touching the unit with a hit of
    /// nothing first.
    fn frost_laid(&mut self, vm: &mut Vm, h: u32, target: u32, a: Id, l: u32) {
        self.spell_damage(vm, h, target, 0.0);
        let buff = self.objects.abilities.get(a).map(|o| o.level_str("BuffID", l)).unwrap_or_default();
        let id = id_from_str(buff.split(',').next().unwrap_or("").trim());
        let dur = if self.hero_duration(target) { self.data(a, "HeroDur", l) } else { self.data(a, "Dur", l) };
        let (mv, at) = (self.misc_f32("FrostMoveSpeedDecrease", 0.5), self.misc_f32("FrostAttackSpeedDecrease", 0.25));
        self.apply_buff(target, Buff { id, ability: a, level: l, caster: h, remaining: dur, move_factor: -mv, attack_factor: -at, ..Default::default() });
    }

    /// Every unit in a splash's reach takes the attacker's frost too, after its damage and
    /// where the splash's part is none (CMissileFrostBreath vf51 `FUN_6f5ae3a0`,
    /// CArtilleryFrostBreath vf52 `FUN_6f5ae1c0`: the splash's own strike, then the
    /// ability's targets asked, then its buff).  A poison is a plain missile's alone.
    pub(crate) fn frost_on_splash(&mut self, vm: &mut Vm, h: u32, target: u32, weapon_type: &str) {
        if !(weapon_type.starts_with("msplash") || weapon_type == "artillery") || self.unit(target).is_none_or(|t| t.dead || t.is_building) {
            return;
        }
        let Some((owner, abilities)) = self.unit(h).map(|u| (u.owner, u.abilities.clone())) else { return };
        for (a, l) in abilities {
            if matches!(self.ability_code(a).as_str(), codes::ability::FROST_ATTACK | codes::ability::FROST_BREATH) && self.ability_enabled(owner, a) && self.cast_target_error(h, a, target).is_none() {
                // (The walker's speed falls at once, as the target's: `World::attack_impact`.)
                let before = (self.current_move_speed(target), self.buff_mods(target).0 < 1.0 - 1e-6);
                self.frost_laid(vm, h, target, a, l.max(1) as u32);
                if let Some(at) = self.landing_clock.filter(|_| self.current_move_speed(target) < before.0) {
                    self.slowed_among_steps(target, at, before.1);
                }
            }
        }
    }

    /// Poisons, as the attack lands: Slow Poison (DataB slower movement, DataC slower
    /// attacks), and Poison and Venom, from the unit or a held item (DataB slower
    /// attacks, DataC slower movement), each DataA once a second for Dur, the first at
    /// once; each touches the target with a hit of nothing first (measured: a Dryad's
    /// arrow and an envenomed Wind Rider's spear each show a damage event of 0, then
    /// the attack's, then 4 of poison each second from the next moment).
    pub(crate) fn poison_on_hit(&mut self, vm: &mut Vm, h: u32, target: u32) {
        let Some(u) = self.unit(h) else { return };
        let Some(building) = self.unit(target).filter(|t| !t.dead).map(|t| t.is_building) else { return };
        let owner = u.owner;
        let mut abilities = u.abilities.clone();
        for item in u.inventory.clone() {
            if let Some(t) = self.item(item).map(|i| i.type_id) {
                abilities.extend(self.item_abilities(t).into_iter().map(|a| (a, 1)));
            }
        }
        for (a, l) in abilities {
            let code = self.ability_code(a);
            if !self.ability_enabled(owner, a) {
                continue;
            }
            let l = l.max(1) as u32;
            // Liquid Fire likewise: burning structures take DataA a second and attack
            // slower (measured: a farm hit at 0.98 seconds takes 0, the hit, and 8 at
            // 0.99, 1.99, and 2.99, its Dur 3).
            if code == codes::ability::LIQUID_FIRE && building {
                self.spell_damage(vm, h, target, 0.0);
                let buff = self.objects.abilities.get(a).map(|o| o.level_str("BuffID", l)).unwrap_or_default();
                let id = id_from_str(buff.split(',').next().unwrap_or("").trim());
                let d = |k: &str| self.data(a, k, l);
                let b = Buff { id, ability: a, level: l, caster: h, remaining: d("Dur"), dps: d("DataA"), dps_every: 1.0, dps_next: 0.0, attack_factor: -d("DataC"), no_repair: d("DataD") == 0.0, ..Default::default() };
                self.apply_buff(target, b);
                continue;
            }
            if building {
                continue;
            }
            // Frost Attack: its slow as the attack lands, touching the target with a hit
            // of nothing first (measured: a Nerubian Tower's every strike shows 0 then its
            // damage).
            if matches!(code.as_str(), codes::ability::FROST_ATTACK | codes::ability::FROST_BREATH) {
                self.frost_laid(vm, h, target, a, l);
                continue;
            }
            if !matches!(code.as_str(), codes::ability::SLOW_POISON | codes::ability::POISON_ATTACK | codes::ability::VENOM_SPEARS | codes::ability::ORB_OF_VENOM_POISON_ATTACK) {
                continue;
            }
            self.spell_damage(vm, h, target, 0.0);
            let buff = self.objects.abilities.get(a).map(|o| o.level_str("BuffID", l)).unwrap_or_default();
            let id = id_from_str(buff.split(',').next().unwrap_or("").trim());
            let dur = if self.hero_duration(target) { self.data(a, "HeroDur", l) } else { self.data(a, "Dur", l) };
            // A stacking type (DataD's low three bits) puts the caster's stack info on the
            // target instead, refreshed by its later hits, which strikes through one buff
            // all its casters share (`poison_stacks`; measured: a Plague Tower's first hit
            // puts Bssi and Bssd on its target, not Bspo).
            let stacking = STACKING_POISONS.iter().find(|p| p.0 == code).filter(|_| self.data(a, "DataD", l) as i32 & 7 != 0);
            if let Some(&(_, info, _)) = stacking {
                let dot = self.poison_dot(a, l, info);
                // (Its timer restarted, its end from the landing.)
                let ends = Some(self.landing_clock.unwrap_or_else(|| self.bullet_clock(self.time_exact)) + dur as f64);
                let known = self.unit_mut(target).and_then(|t| t.buffs.iter_mut().find(|b| &b.id == info && b.caster == h)).map(|b| {
                    b.remaining = dur;
                    b.ends_at = ends;
                }).is_some();
                if !known {
                    self.apply_buff(target, Buff { id: *info, ability: a, level: l, caster: h, remaining: dur, ..Default::default() });
                }
                self.poison_stacks(target, info, dot);
                continue;
            }
            let (b, c) = (self.data(a, "DataB", l), self.data(a, "DataC", l));
            let (move_factor, attack_factor) = if code == codes::ability::SLOW_POISON { (-b, -c) } else { (-c, -b) };
            let b = Buff { id, ability: a, level: l, caster: h, remaining: dur, dps: self.data(a, "DataA", l), dps_every: 1.0, dps_next: 0.0, move_factor, attack_factor, ..Default::default() };
            self.apply_buff(target, b);
        }
    }

    /// A stacking poison's shared strike's buff: the stack info's +0xf4, else the
    /// engine's own for the kind (`FUN_6f6236e0`); provisionally the data's second
    /// BuffID.
    pub(crate) fn poison_dot(&self, a: Id, l: u32, info: &Id) -> Id {
        let buff = self.objects.abilities.get(a).map(|o| o.level_str("BuffID", l)).unwrap_or_default();
        let named = id_from_str(buff.split(',').nth(1).unwrap_or("").trim());
        let own = STACKING_POISONS.iter().find(|p| p.1 == info).map_or([0; 4], |p| *p.2);
        if named == [0; 4] { own } else { named }
    }

    /// A stacking poison's shared strike, by its stack infos on the target: the first
    /// makes it with all of its own strike (DataA a second, DataB and DataC its slows by
    /// the ability's kind), each later one adds the parts its stacking type stacks
    /// (DataD bits 1, 2, and 4 for DataA, DataB, and DataC) and takes them away as it
    /// runs out, and it goes with the last (CBuffSlowPoisonStackInfo vf213
    /// `FUN_6f6236e0`, vf214 `FUN_6f62de00`).  (Bit 8, passed on to the strike, is not
    /// read.)
    pub(crate) fn poison_stacks(&mut self, target: u32, info: &Id, dot: Id) {
        let Some(t) = self.unit(target) else { return };
        let infos: Vec<(Id, u32)> = t.buffs.iter().filter(|b| &b.id == info && b.remaining > 0.0).map(|b| (b.ability, b.level)).collect();
        let first = t.buffs.iter().find(|b| b.id == dot).map(|b| (b.ability, b.level, b.caster));
        let caster = t.buffs.iter().find(|b| &b.id == info && b.remaining > 0.0).map_or(0, |b| b.caster);
        // (It lasts while they do: one taken away otherwise, as by a dispel, ends it too.)
        let left = t.buffs.iter().filter(|b| &b.id == info).map(|b| b.remaining).fold(0.0f32, f32::max);
        if infos.is_empty() {
            if let Some(u) = self.unit_mut(target) {
                let effects: Vec<u32> = u.buffs.iter().filter(|b| b.id == dot).map(|b| b.effect).collect();
                u.buffs.retain(|b| b.id != dot);
                for e in effects {
                    self.remove_buff_effect(e);
                }
            }
            return;
        }
        let parts = |a: Id, l: u32| -> ([f32; 3], i32) { ([self.data(a, "DataA", l), self.data(a, "DataB", l), self.data(a, "DataC", l)], self.data(a, "DataD", l) as i32) };
        let (a0, l0, c0) = first.unwrap_or((infos[0].0, infos[0].1, caster));
        let (own, bits) = parts(a0, l0);
        let mut sum = [0.0f32; 3];
        for (k, v) in sum.iter_mut().enumerate() {
            *v = if bits & (1 << k) == 0 { own[k] } else { infos.iter().map(|&(a, l)| parts(a, l).0[k]).sum() };
        }
        // Slow Poison's DataB slows movement and DataC attacks; the poisons' the other way.
        let (move_factor, attack_factor) = if self.ability_code(a0) == codes::ability::SLOW_POISON { (-sum[1], -sum[2]) } else { (-sum[2], -sum[1]) };
        let ends = t.buffs.iter().filter(|b| &b.id == info).filter_map(|b| b.ends_at).fold(None, |a: Option<f64>, e| Some(a.map_or(e, |a| a.max(e))));
        let shared = self.unit_mut(target).and_then(|t| t.buffs.iter_mut().find(|b| b.id == dot)).map(|b| {
            b.dps = sum[0];
            b.remaining = left;
            b.ends_at = ends;
            b.move_factor = move_factor;
            b.attack_factor = attack_factor;
        });
        if shared.is_none() {
            self.apply_buff(target, Buff { id: dot, ability: a0, level: l0, caster: c0, remaining: left, dps: sum[0], dps_every: 1.0, dps_next: 0.0, move_factor, attack_factor, ..Default::default() });
        }
    }

    /// Attack passives of the attacker: Pulverize and Kaboom.  (Corrosive Breath burns
    /// nothing: measured, a farm hit by a Chimaera takes the hit alone.)
    pub fn attack_passives(&mut self, vm: &mut Vm, h: u32, target: u32) {
        let Some(u) = self.unit(h) else { return };
        let (owner, ux, uy) = (u.owner, u.x, u.y);
        let (tx, ty) = self.unit(target).map_or((ux, uy), |t| (t.x, t.y));
        // Pulverize: a DataA% chance of DataB damage to enemy ground units within DataC
        // of the attacker, half within DataD.
        if let Some((a, l)) = self.passive(h, codes::ability::PULVERIZE) {
            if self.prd_roll(h, a, self.data(a, "DataA", l)) {
                let (dmg, full, half) = (self.data(a, "DataB", l), self.data(a, "DataC", l), self.data(a, "DataD", l));
                for t in self.enemies_in(owner, ux, uy, half) {
                    let flying = self.unit(t).is_some_and(|tu| self.objects.units.get(tu.type_id).is_some_and(|o| o.str("movetp").eq_ignore_ascii_case("fly")));
                    if flying {
                        continue;
                    }
                    let d = self.unit(t).map_or(f32::MAX, |tu| (tu.x - ux).hypot(tu.y - uy));
                    self.spell_damage(vm, h, t, if d <= full { dmg } else { dmg * 0.5 });
                }
            }
        }
        // Kaboom: the attacker explodes: DataB damage within DataA, DataD within DataC,
        // structures taking DataE times as much.
        if let Some((a, l)) = self.passive(h, codes::ability::SELF_DESTRUCT) {
            self.kaboom(vm, h, a, l, tx, ty);
        }
    }

    pub fn kaboom(&mut self, vm: &mut Vm, h: u32, a: Id, l: u32, x: f32, y: f32) {
        let owner = self.unit(h).map_or(0, |u| u.owner);
        let (full_r, full, part_r, part, bld) = (self.data(a, "DataA", l), self.data(a, "DataB", l), self.data(a, "DataC", l), self.data(a, "DataD", l), self.data(a, "DataE", l));
        for t in self.enemies_in(owner, x, y, full_r.max(part_r)) {
            let (d, building) = self.unit(t).map_or((f32::MAX, false), |tu| ((tu.x - x).hypot(tu.y - y), tu.is_building));
            let dmg = if d <= full_r { full } else { part };
            self.spell_damage(vm, h, t, if building { dmg * bld } else { dmg });
        }
        crate::natives::units::kill_unit(self, vm, h, h);
    }
}

impl World {
    /// Wander (CAbilityWander): an idle wanderer waits 5 to 10 seconds (vf189, the main
    /// generator), then walks to a point up to 250 away on each axis (vf190).
    /// `before_steps`: those falling due before the tick's first movement step, given
    /// before it; else the rest, given after it (with the tick's logic).
    pub fn update_wander(&mut self, before_steps: bool) {
        if !before_steps {
            let units: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead && !u.hidden && !u.paused && matches!(u.action, Action::Idle))).collect();
            for h in units {
                // A walk ended: its order's objects go (`Tags::move_done`).
                let serial = self.unit(h).map_or(0, |u| u.extra.walk_serial);
                if let Some(slots) = self.unit_mut(h).map(|u| std::mem::take(&mut u.extra.order_tags)).filter(|s| s.len() == 18 || s.len() == 17) {
                    self.tags.move_done(&slots, serial);
                }
            }
        }
        let mut due: Vec<(usize, u32, u32)> = self.agent_dues().into_iter().filter(|e| (e.0 == 0) == before_steps).collect();
        due.sort_by(|a, b| f32::from_bits(a.1).total_cmp(&f32::from_bits(b.1)));
        // Those after the first step go among the steps (`World::step_walkers`).
        if !before_steps {
            self.wander_due = due;
            return;
        }
        let next = self.step_ticks.first().copied();
        self.issue_wanders(&due, next);
    }

    /// The events on the agent queue falling due in this tick, each with the steps it
    /// falls after: the wanderers' orders and the workers' times in a mine or at a
    /// tree.
    pub(crate) fn agent_dues(&mut self) -> Vec<(usize, u32, u32)> {
        let units: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead && !u.hidden && !u.paused && matches!(u.action, Action::Idle))).collect();
        let mut due: Vec<(usize, u32, u32)> = Vec::new();
        for h in units {
            if self.ability_with_code(h, codes::ability::WANDER).is_none() {
                continue;
            }
            // The wait is a timer on the agent queue (CAgentTimer), its due time the
            // queue's clock when started plus the wait: drawn as the game is made (the
            // clock 0), as an order begins, and as a walk ends (`World::walk_steps`;
            // read: event 0xd0178, and 0xd0148 leaving the unit no order).  It falls in
            // the main tick whose next clock first reaches it, and among the steps by
            // its time (`World::plan_steps`; read: 0x100609's due 43.090098 fired at the
            // next turn's first tick, 43.089535; two due 19.868235 and 19.871306 at the
            // same tick, 19.867666).  The port checks it only while the unit stands;
            // whether the timer firing mid-walk gives an order is not yet followed.
            let at = match self.unit(h).and_then(|u| u.extra.wander_at) {
                Some(t) => t,
                None => self.rng.real(5.0, 10.0).to_bits(),
            };
            self.unit_mut(h).unwrap().extra.wander_at = Some(at);
            if self.agent_tick(at).is_none() {
                continue;
            }
            // Its walk starts with the first step after it, in the next tick when none
            // is left in this one.
            log::trace!("wander due {h:#x} {:.6} step {} tick {:?} of steps' ticks {:?}", f32::from_bits(at), self.steps_before(at), self.agent_tick(at), self.step_ticks);
            due.push((self.steps_before(at), at, h));
        }
        // A gold run's mine timer falls due on the agent queue as a wait does, its walk
        // home starting with the first step after it (read: a peon's first step home
        // 34 steps after it went in, its timer 1 second).
        // So does a worker's tree falling under its chop.
        let runners: Vec<(u32, u32)> = self
            .unit_order
            .iter()
            .flat_map(|&h| {
                let r = self.unit(h).and_then(|u| u.extra.gold_run.as_ref());
                let at = r.and_then(|r| match r.phase {
                    crate::goldrun::Phase::InMine(at) | crate::goldrun::Phase::Chopping(at) => Some(at),
                    _ => None,
                });
                let fell = r.filter(|r| matches!(r.phase, crate::goldrun::Phase::Chopping(_))).and_then(|r| r.fells_at);
                fell.map(|f| (h, f)).into_iter().chain(at.map(|a| (h, a)))
            })
            .collect();
        for (h, at) in runners {
            if self.agent_tick(at).is_none() {
                continue;
            }
            let k = self.steps_before(at);
            log::debug!("gold run {h} mine timer due {:.6} step {k} of agent clocks {:?}", f32::from_bits(at), self.step_agent.iter().map(|&c| f32::from_bits(c)).collect::<Vec<_>>());
            due.push((k, at, h));
        }
        due
    }

    /// The events falling due after step `k` in its main tick, given after its walkers
    /// move and before its end: their objects made then, and the eight of each order
    /// freed after the step's walk ends' (read: turn 1748, a wanderer's order due
    /// 174.503616, after step 174.503433 in its tick, made before that step's arrival
    /// freed its tree, its eight after).  Returns their objects to free.
    pub(crate) fn issue_after_step(&mut self, late: &[(usize, u32, u32)], k: usize) -> Vec<u32> {
        let tick = self.step_ticks.get(k).copied();
        let before = std::mem::take(&mut self.tags.issued);
        self.issue_wanders(late, tick);
        std::mem::replace(&mut self.tags.issued, before)
    }

    /// Gives the orders due together, in order, their issues' objects freed after each
    /// main tick's (`Tags::flush_issued`; read: two orders fired at the same tick,
    /// 19.867666, freed theirs together after both; two fired three ticks apart each
    /// after its own).  Those of the tick of the step that follows wait for that step
    /// (read: an order at a turn's first step's tick, its eight freed after the path
    /// that step frees).
    pub(crate) fn issue_wanders(&mut self, due: &[(usize, u32, u32)], next_step: Option<i64>) {
        let mut last = None;
        for &(k, at, h) in due {
            let t = self.agent_tick(at);
            // The computers' threads due before its main tick run first (read: Twisted
            // Meadows' human computer's build order from its thread due 18.1, main tick
            // 3620, before a wanderer's order due at 3621, both before the turn's first
            // step).
            if let Some(t) = t {
                self.ai_threads_to(((t - 1) as f64 * 0.005) as f32, Some(t));
            }
            // The timed releases falling due before it go first (read: the objects of a
            // change between day and night three seconds before, due 683.2, freed before
            // a wanderer's order due 683.2195, both before the turn's second step).
            let abs = self.kept_abs(at);
            self.tags.free_timed(abs);
            // Listeners on mana falling in main ticks up to this one come first.
            if let Some(t) = t {
                self.fire_mana_listeners(Some(t));
            }
            if last.is_some_and(|l| l != t) {
                self.tags.flush_issued();
            }
            last = Some(t);
            let phase = self.unit(h).and_then(|u| u.extra.gold_run.as_ref()).map(|r| r.phase);
            let falls = self.unit(h).and_then(|u| u.extra.gold_run.as_ref()).is_some_and(|r| r.fells_at == Some(at));
            if falls {
                self.tree_falls(h);
            } else if matches!(phase, Some(crate::goldrun::Phase::InMine(_))) {
                self.leave_gold_mine(h, k);
            } else if matches!(phase, Some(crate::goldrun::Phase::Chopping(_))) {
                self.leave_tree(h, k);
            } else {
                self.issue_wander(k, at, h);
            }
        }
        if last.flatten().is_none_or(|t| Some(t) != next_step) {
            self.tags.flush_issued();
        }
    }


    /// Whether a unit draws its first wait as it is made.
    pub(crate) fn wanders_at_start(&self, u: &crate::types::Unit) -> bool {
        !u.dead && !u.hidden && !u.paused && matches!(u.action, Action::Idle) && u.extra.wander_at.is_none()
    }

    /// The wanderers' first waits not yet drawn, as the game is made (each draws as it
    /// is made, `create_unit_exact`; read: the original's first keepalive has the main
    /// generator past them, the setup's last draws).
    pub fn draw_first_wander_waits(&mut self) {
        let units: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| self.wanders_at_start(u))).collect();
        for h in units {
            if self.ability_with_code(h, codes::ability::WANDER).is_some() {
                let w = self.rng.real(5.0, 10.0);
                let n = self.tags.start_timer("5aa910");
                self.keep_wander_timer(h, n, 0.0, w);
                if let Some(u) = self.unit_mut(h) {
                    u.extra.wander_at = Some(w.to_bits());
                }
            }
        }
    }

    /// A wanderer's timer kept for saves: its count, start, and wait.
    pub(crate) fn keep_wander_timer(&mut self, h: u32, n: u32, at: f32, wait: f32) {
        if let Some(u) = self.unit_mut(h) {
            u.extra.wander_timer = Some((n, at, wait));
        }
    }

    /// A wanderer's order given at its time (`update_wander`): the walk to its point, its
    /// next wait drawn.
    pub(crate) fn issue_wander(&mut self, k: usize, at: u32, h: u32) {
        let next = self.rng.real(5.0, 10.0);
        let n = self.tags.start_timer("5aa910");
        self.keep_wander_timer(h, n, f32::from_bits(at), next);
        // The point: on each axis, x first, a draw of stream 8 times 500 less 250, added
        // to the unit's place, by the engine's arithmetic (CAbilityWander vf190,
        // FUN_6f59af20; its constants read from the running original: 250 and 500; read:
        // a pig's goal 54.040680 in cells, not the 54.04065 of rounded arithmetic).
        use crate::efloat as ef;
        let r = &mut self.rand_data.streams[8];
        let off = |r: f32| ef::sub(ef::mul(500f32.to_bits(), r.to_bits()), 250f32.to_bits());
        let dx = off(r.real(0.0, 1.0));
        let dy = off(r.real(0.0, 1.0));
        // The next wait counts from this one's time, the agent queue's clock as it
        // fires (read: 5.035873 as a first wait of 5.035860 fell due).
        let u = self.unit_mut(h).unwrap();
        u.extra.wander_at = Some(crate::efloat::add(at, next.to_bits()));
        // One given before the tick's first step walks in it (traced: a pig given at
        // 7.6012 searched and moved in the step at 7.62).
        u.extra.walk_from = Some(k);
        let (x, y) = (f32::from_bits(ef::add(u.x.to_bits(), dx)), f32::from_bits(ef::add(u.y.to_bits(), dy)));
        log::debug!("wander: {h:#x} {} from ({:.1},{:.1}) to ({x:.1},{y:.1}) before step {k} at {:.6}, next {next:.4}", crate::objects::id_str(u.type_id), u.x, u.y, f32::from_bits(at));
        u.action = Action::Move { x, y };
        u.path.clear();
        u.repath_timer = 0.0;
        let serial = self.tags.born;
        let slots = self.tags.move_issued();
        if let Some(u) = self.unit_mut(h) {
            u.extra.order_tags = slots;
            u.extra.walk_serial = serial;
        }
    }
}

impl World {
    /// Abilities that only attach art to their unit (Sphere's BloodElfBall at "sprite
    /// first", "second", and "third"; the Tree of Life upgrades'): each Targetart at its
    /// Targetattach, TargetattachN.
    pub fn attach_ability_art(&mut self, h: u32) {
        let Some(u) = self.unit(h) else { return };
        let mut out = Vec::new();
        for &(a, _) in &u.abilities {
            if !matches!(self.ability_code(a).as_str(), codes::ability::SPHERE | codes::ability::TREE_OF_LIFE_FOR_ATTACHING_ART) {
                continue;
            }
            let Some(o) = self.objects.abilities.get(a) else { continue };
            let models = o.list("Targetart");
            let n = o.str("Targetattachcount").trim().parse::<usize>().unwrap_or(1).max(1);
            for k in 0..n {
                let key = if k == 0 { "Targetattach".to_string() } else { format!("Targetattach{k}") };
                let attach = o.str(&key);
                let model = models.get(k).or(models.first()).cloned().unwrap_or_default();
                if !model.is_empty() {
                    out.push((model, attach));
                }
            }
        }
        let mut handles = Vec::new();
        for (model, attach) in out {
            handles.push(self.handles.insert_unseen(Obj::Effect(Effect { model, x: 0.0, y: 0.0, z: 0.0, target: Some((h, attach)), destroyed: false, facing: 0.0 })));
        }
        if let Some(u) = self.unit_mut(h) {
            u.extra.art = handles;
        }
    }

    /// Spiked Barricades (Aspi) and Reinforced Burrows (Arbr) show their Targetart once
    /// the owner has researched what they stand for: spike damage (rspi) and reinforced
    /// defense (rart).  CAbilitySpiked and CAbilityReinforce share it.  A hero's aura
    /// shows its Targetart on its bearer while it lives (measured: UndeadX05's
    /// Varimathras stands in Vampiric Aura's rune ring in the original, where ours
    /// showed none).
    pub fn update_upgrade_art(&mut self) {
        let mut changes: Vec<(u32, Id, bool)> = Vec::new();
        for &h in &self.unit_order {
            let Some(u) = self.unit(h) else { continue };
            for &(a, lvl) in &u.abilities {
                let code = self.ability_code(a);
                // Magic Sentry's eye shows over a tower once its research enables it
                // (measured: HumanX02's Scout Tower, Rhse researched, wears it).
                let aura = matches!(code.as_str(), codes::ability::PALADIN_DEVOTION_AURA | codes::ability::ARCH_MAGE_BRILLIANCE_AURA | codes::ability::DEATH_KNIGHT_UNHOLY_AURA | codes::ability::CHIEFTAIN_ENDURANCE_AURA | codes::ability::PRIESTESS_TRUESHOT_AURA | codes::ability::DREADLORD_VAMPIRIC_AURA | codes::ability::KEEPER_THORNS_AURA | codes::ability::DETECT_MAGIC_SENTINEL);
                if !aura && !matches!(code.as_str(), codes::ability::SPIKED_BARRICADES | codes::ability::REINFORCED_BURROWS) {
                    continue;
                }
                let bonus = self.upgrade_bonus(u.owner, u.type_id);
                let want = !u.dead && if aura { lvl >= 1 && self.ability_enabled(u.owner, a) } else if code == codes::ability::SPIKED_BARRICADES { bonus.spikes > 0.0 } else { bonus.armor_type > 0 };
                let has = u.extra.upgrade_art.iter().any(|e| e.0 == a);
                if want != has {
                    changes.push((h, a, want));
                }
            }
            // Art of abilities it no longer has goes.
            for (a, _) in &u.extra.upgrade_art {
                if !u.abilities.iter().any(|x| x.0 == *a) {
                    changes.push((h, *a, false));
                }
            }
        }
        for (h, a, want) in changes {
            if want {
                let Some(o) = self.objects.abilities.get(a) else { continue };
                let side = if self.ability_code(a) == codes::ability::DETECT_MAGIC_SENTINEL { "Caster" } else { "Target" };
                let models = o.list(&format!("{side}art"));
                let n = o.str(&format!("{side}attachcount")).trim().parse::<usize>().unwrap_or(1).max(1);
                let mut art = Vec::new();
                for k in 0..n {
                    let key = if k == 0 { format!("{side}attach") } else { format!("{side}attach{k}") };
                    let attach = o.str(&key);
                    let model = models.get(k).or(models.first()).cloned().unwrap_or_default();
                    if !model.is_empty() {
                        art.push(self.handles.insert_unseen(Obj::Effect(Effect { model, x: 0.0, y: 0.0, z: 0.0, target: Some((h, attach)), destroyed: false, facing: 0.0 })));
                    }
                }
                if let Some(u) = self.unit_mut(h) {
                    u.extra.upgrade_art.push((a, art));
                }
            } else {
                let gone: Vec<u32> = self.unit_mut(h).map(|u| {
                    let (out, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut u.extra.upgrade_art).into_iter().partition(|e| e.0 == a);
                    u.extra.upgrade_art = keep;
                    out.into_iter().flat_map(|e| e.1).collect()
                }).unwrap_or_default();
                for e in gone {
                    if let Some(Obj::Effect(f)) = self.handles.get_mut(e) {
                        f.destroyed = true;
                    }
                }
            }
        }
    }

    /// A computer player's idle workers go to mine gold on their own, AI script or none
    /// (measured: a computer player's peasants by its town hall and a gold mine are
    /// harvesting half a second in, and one made a second in is by four, where a user's
    /// stay idle; workers with only trees about, peasant or ghoul, stay idle too;
    /// Human02's Uther, a computer slot without a script, so works the mine its intro
    /// shows, and holds it when the intro is skipped).  Looked for every quarter second.
    /// A computer with an AI script leaves its idle workers to the AI's passes (read:
    /// Twisted Meadows' human computer's peasant home idle at 36.0, ordered by its AI's
    /// pass at 36.2).
    pub fn computer_idle_workers(&mut self, dt: f32) {
        const EVERY: f32 = 0.25;
        if (self.time / EVERY).floor() == ((self.time - dt) / EVERY).floor() {
            return;
        }
        let order = crate::natives::basic::order_id("autoharvestgold");
        let idle: Vec<u32> = self
            .unit_order
            .iter()
            .copied()
            .filter(|&h| {
                self.unit(h).is_some_and(|u| {
                    !u.dead && !u.hidden && !u.paused && !u.is_building && matches!(u.action, Action::Idle) && u.order.id == 0
                        && self.players.get(u.owner as usize).is_some_and(|p| p.controller == crate::types::map_control::COMPUTER)
                        && !self.ai.contains_key(&u.owner)
                })
            })
            .filter(|&h| [codes::ability::HARVEST, codes::ability::HARVEST_LUMBER].iter().any(|c| self.ability_with_code(h, c).is_some()))
            .collect();
        for h in idle {
            self.order_unit(h, order, 0.0, 0.0, 0);
        }
    }

    /// Takes a unit's ability art away.
    pub fn detach_ability_art(&mut self, h: u32) {
        let Some(handles) = self.unit_mut(h).map(|u| std::mem::take(&mut u.extra.art)) else { return };
        for e in handles {
            if let Some(Obj::Effect(f)) = self.handles.get_mut(e) {
                f.destroyed = true;
            }
        }
    }
}

impl World {
    /// The tornado's own abilities.  Tornado Wander (Atwa): a new point within Area of
    /// where it appeared every Dur.  Tornado Damage (Atdg): structures it allows take,
    /// once a second, DataA within Area, DataC within DataB, and DataE within DataD.  Tornado
    /// Spin (Atsp): ground enemies within Area are thrown up for Dur (HeroDur on Heroes),
    /// each at most once every DataB.
    pub fn update_tornadoes(&mut self, vm: &mut Vm, dt: f32) {
        let tornadoes: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead) && (self.ability_with_code(h, codes::ability::TORNADO_WANDER).is_some() || self.ability_with_code(h, codes::ability::TORNADO_DAMAGE).is_some() || self.ability_with_code(h, codes::ability::TORNADO_SPIN).is_some())).collect();
        for h in tornadoes {
            let Some(u) = self.unit(h) else { continue };
            let (x, y) = (u.x, u.y);
            if u.extra.home.is_none() {
                self.unit_mut(h).unwrap().extra.home = Some((x, y));
            }
            let (hx, hy) = self.unit(h).and_then(|u| u.extra.home).unwrap_or((x, y));
            if let Some((a, lvl)) = self.ability_with_code(h, codes::ability::TORNADO_WANDER) {
                let lvl = lvl.max(1) as u32;
                let left = self.unit(h).and_then(|u| u.cooldowns.get(&a).copied()).unwrap_or(0.0);
                if left <= 0.0 {
                    let r = self.data(a, "Area", lvl);
                    let (ang, d) = (self.rng.real(0.0, std::f32::consts::TAU), self.rng.real(0.0, r));
                    let every = self.data(a, "Dur", lvl).max(0.1);
                    let u = self.unit_mut(h).unwrap();
                    u.action = Action::Move { x: hx + d * ang.cos(), y: hy + d * ang.sin() };
                    u.path.clear();
                    u.cooldowns.insert(a, every);
                } else {
                    self.unit_mut(h).unwrap().cooldowns.insert(a, left);
                }
            }
            if let Some((a, lvl)) = self.ability_with_code(h, codes::ability::TORNADO_DAMAGE) {
                let lvl = lvl.max(1) as u32;
                let d = |k: &str| self.data(a, k, lvl);
                let (area, dps, mid_r, mid, small_r, small) = (d("Area"), d("DataA"), d("DataB"), d("DataC"), d("DataD"), d("DataE"));
                // A second's worth once a second, the first a second after it appears
                // (measured: a farm 300 from a new tornado takes 7 at 1.00 seconds and
                // each second after).
                let Some(u) = self.unit_mut(h) else { continue };
                let left = u.extra.pulse_in.unwrap_or(1.0) - dt;
                u.extra.pulse_in = Some(if left > 0.0 { left } else { left + 1.0 });
                if left > 0.0 {
                    continue;
                }
                for t in self.units_in_pub(x, y, area) {
                    if t == h || self.cast_target_error(h, a, t).is_some() {
                        continue;
                    }
                    let dist = self.unit(t).map_or(f32::MAX, |u| (u.x - x).hypot(u.y - y));
                    let rate = if small_r > 0.0 && dist <= small_r { small } else if dist <= mid_r { mid } else { dps };
                    self.spell_damage(vm, h, t, rate);
                }
            }
            if let Some((a, lvl)) = self.ability_with_code(h, codes::ability::TORNADO_SPIN) {
                let lvl = lvl.max(1) as u32;
                let (area, again) = (self.data(a, "Area", lvl), self.data(a, "DataB", lvl));
                let buff = self.objects.abilities.get(a).map(|o| id_from_str(o.level_str("BuffID", lvl).split(',').next().unwrap_or("").trim())).unwrap_or([0; 4]);
                let now = self.time;
                for t in self.units_in_pub(x, y, area) {
                    if t == h || self.cast_target_error(h, a, t).is_some() || self.unit(t).is_some_and(|u| u.is_building || u.extra.spun_at > now - again) {
                        continue;
                    }
                    let dur = if self.hero_duration(t) { self.data(a, "HeroDur", lvl) } else { self.data(a, "Dur", lvl) };
                    self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, stun: true, invulnerable: true, ..Default::default() });
                    if let Some(u) = self.unit_mut(t) {
                        u.extra.spun_at = now + dur;
                    }
                }
            }
        }
    }
}

impl World {
    /// Pocket Factories: every DataA a goblin (DataB) for DataC seconds, DataD in front.
    pub fn update_factories(&mut self, dt: f32) {
        let factories: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead && u.extra.factory.is_some())).collect();
        for h in factories {
            let Some(u) = self.unit(h) else { continue };
            let Some((a, lvl, left)) = u.extra.factory else { continue };
            let (owner, x, y, facing) = (u.owner, u.x, u.y, u.facing.to_radians());
            let left = left - dt;
            if left > 0.0 {
                self.unit_mut(h).unwrap().extra.factory = Some((a, lvl, left));
                continue;
            }
            let every = self.data(a, "DataA", lvl).max(0.1);
            self.unit_mut(h).unwrap().extra.factory = Some((a, lvl, left + every));
            let kind = id_from_str(self.objects.abilities.get(a).map(|o| o.level_str("DataB", lvl)).unwrap_or_default().trim());
            let (life, off) = (self.data(a, "DataC", lvl), self.data(a, "DataD", lvl));
            self.summon(h, owner, kind, 1, x + off * facing.cos(), y + off * facing.sin(), life);
        }
    }
}
