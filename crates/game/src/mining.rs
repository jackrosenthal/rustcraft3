//! Undead and Night Elf gathering: haunted gold mines (built on a gold mine, isBuildOn
//! over canBuildOn) mined by acolytes standing in a ring around them (Abgm, Aaha);
//! entangled gold mines (Aent) that wisps enter (Aegm, Aenc); and wisps gathering
//! lumber beside a tree without felling it (Awha).  Each miner earns the mine's gold
//! per interval once every interval times the mine's miner capacity (measured in the
//! original: two acolytes or two wisps earn 4 gold a second, five earn 10).

use w3_jass::Vm;

use crate::objects::Id;
use crate::types::*;
use crate::world::{Request, World};
use crate::codes;

/// Engine text tags for gathered resources (UI\MiscData.txt Gold/LumberText*, heights
/// from UI\MiscUI.txt): "+N" at the unit, rising.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub enum ResourceText {
    Gold,
    Lumber,
    Bounty,
}

impl World {
    /// Whether a structure type is built on top of another unit (a haunted gold mine).
    pub fn builds_on(&self, id: Id) -> bool {
        self.objects.units.get(id).is_some_and(|o| o.int("isBuildOn") != 0)
    }

    /// The unit a build-on structure placed near (x, y) would cover: the nearest visible
    /// living unit that can be built on (a gold mine), within 128.
    pub fn build_on_site(&self, x: f32, y: f32) -> Option<u32> {
        self.unit_order
            .iter()
            .copied()
            .filter_map(|h| {
                let u = self.unit(h)?;
                let o = self.objects.units.get(u.type_id)?;
                (!u.dead && !u.hidden && o.int("canBuildOn") != 0).then(|| ((u.x - x).hypot(u.y - y), h))
            })
            .filter(|(d, _)| *d <= 128.0)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, h)| h)
    }

    /// A structure takes over the gold mine under it: the mine hides and its gold moves
    /// to the structure.
    pub fn cover_mine(&mut self, cover: u32, mine: u32) {
        let gold = self.unit(mine).map_or(0, |m| m.resource);
        if let Some(m) = self.unit_mut(mine) {
            m.hidden = true;
        }
        if let Some(c) = self.unit_mut(cover) {
            c.extra.mine = Some(mine);
            c.resource = gold;
        }
    }

    /// A covering structure is gone: its mine returns with the gold left, or goes too
    /// when none is left.
    pub fn uncover_mine(&mut self, vm: &mut Vm, cover: u32) {
        let Some((mine, gold)) = self.unit(cover).and_then(|c| c.extra.mine.map(|m| (m, c.resource))) else { return };
        if let Some(c) = self.unit_mut(cover) {
            c.extra.mine = None;
        }
        if gold <= 0 {
            crate::natives::units::kill_unit(self, vm, mine, 0);
            return;
        }
        if let Some(m) = self.unit_mut(mine) {
            m.hidden = false;
            m.resource = gold;
        }
    }

    /// Adds gathered resources to a player, less the upkeep tax, and shows the amount
    /// added; returns it.
    pub fn gather(&mut self, owner: u8, at: u32, gold: i32, lumber: i32, z: f32) -> (i32, i32) {
        let (gold_tax, lumber_tax) = self.upkeep_tax(owner);
        let (kept_gold, kept_lumber) = (gold * (100 - gold_tax) / 100, lumber * (100 - lumber_tax) / 100);
        let p = &mut self.players[owner as usize];
        *p.state.entry(player_state::RESOURCE_GOLD).or_insert(0) += kept_gold;
        *p.state.entry(player_state::RESOURCE_LUMBER).or_insert(0) += kept_lumber;
        *p.state.entry(player_state::GOLD_GATHERED).or_insert(0) += gold;
        *p.state.entry(player_state::LUMBER_GATHERED).or_insert(0) += lumber;
        self.score_gathered(owner, (kept_gold, gold - kept_gold), (kept_lumber, lumber - kept_lumber));
        if kept_gold > 0 {
            self.resource_text(at, kept_gold, ResourceText::Gold, z);
        }
        if kept_lumber > 0 {
            self.resource_text(at, kept_lumber, ResourceText::Lumber, z);
        }
        (kept_gold, kept_lumber)
    }

    /// "+N" over a unit for its owner when that is the local player (0x6f3f6220).
    pub fn resource_text(&mut self, unit: u32, amount: i32, kind: ResourceText, z: f32) {
        let Some((x, y, owner)) = self.unit(unit).map(|u| (u.x, u.y, u.owner)) else { return };
        if owner != self.local_player {
            return;
        }
        let key = match kind {
            ResourceText::Gold => "Gold",
            ResourceText::Lumber => "Lumber",
            ResourceText::Bounty => "Bounty",
        };
        let tag = self.engine_text_tag(key, format!("+{amount}"), x, y, self.ground_z(x, y) + z);
        self.local_text_tags.push(tag);
    }

    /// Bounty for killing a unit of a player that gives it (PLAYER_STATE_GIVES_BOUNTY):
    /// its UnitBalance bountyplus plus bountydice rolls of 1 to bountysides in gold, and
    /// the lumber columns' likewise, to the killer's owner if an enemy (FUN_6f66a670,
    /// FUN_6f687490).  The dice are drawn on the random data's streams, the lumber's on
    /// 44 first (`FUN_6f69e5b0`), then the gold's on 0 (`FUN_6f687490`), each die a draw,
    /// `r × sides >> 32` and one (`FUN_6f695c70`, `FUN_6f1ec180`), not on the main
    /// generator.  The killer's owner sees "+N" over the victim, in Bounty colors, or
    /// LumberBounty's for lumber alone (FUN_6f66a6d0).
    pub fn grant_bounty(&mut self, victim: u32, killer: u32) {
        let (Some(v), Some(k)) = (self.unit(victim), self.unit(killer)) else { return };
        let (vowner, kowner, vtype, x, y) = (v.owner, k.owner, v.type_id, v.x, v.y);
        if self.players.get(vowner as usize).is_none_or(|p| p.get_state(player_state::GIVES_BOUNTY) == 0) || crate::natives::players::is_ally(self, kowner, vowner) {
            return;
        }
        let Some(o) = self.objects.units.get(vtype) else { return };
        let cols = [("bountyplus", "bountydice", "bountysides"), ("lumberbountyplus", "lumberbountydice", "lumberbountysides")];
        let fields: Vec<(i32, i32, i32)> = cols.iter().map(|(p, d, s)| (o.int(p), o.int(d), o.int(s))).collect();
        let mut roll = |stream: usize, (plus, dice, sides): (i32, i32, i32)| -> i32 {
            let mut v = plus;
            if dice > 0 && sides > 0 {
                let r = &mut self.rand_data.streams[stream];
                for _ in 0..dice {
                    v += ((r.next_u32() as u64 * sides as u64) >> 32) as i32 + 1;
                }
            }
            v.max(0)
        };
        let lumber = roll(crate::rng::stream::LUMBER_BOUNTY, fields[1]);
        let gold = roll(crate::rng::stream::BOUNTY, fields[0]);
        if gold == 0 && lumber == 0 {
            return;
        }
        if let Some(p) = self.players.get_mut(kowner as usize) {
            *p.state.entry(player_state::RESOURCE_GOLD).or_insert(0) += gold;
            *p.state.entry(player_state::RESOURCE_LUMBER).or_insert(0) += lumber;
        }
        if kowner == self.local_player {
            let (kind, amount) = if gold != 0 { ("Bounty", gold) } else { ("LumberBounty", lumber) };
            let tag = self.engine_text_tag(kind, format!("+{amount}"), x, y, self.ground_z(x, y));
            self.local_text_tags.push(tag);
        }
    }

    /// An engine text tag of one of UI\MiscData.txt's kinds (Gold, Lumber, Bounty, Miss,
    /// CriticalStrike, ShadowStrike, ManaBurn, Bash): its color, velocity, lifetime, and
    /// fade start, and its height from UI\MiscUI.txt.
    pub fn engine_text_tag(&self, kind: &str, text: String, x: f32, y: f32, z: f32) -> TextTag {
        let list = |k: &str| -> Vec<f32> { self.misc.get_list("Misc", &format!("{kind}{k}")).iter().filter_map(|v| v.trim().parse().ok()).collect() };
        let num = |k: &str, d: f32| list(k).first().copied().unwrap_or(d);
        let c = list("TextColor");
        // Colors are alpha, red, green, blue.
        let color = if c.len() == 4 { [c[1] as u8, c[2] as u8, c[3] as u8, c[0] as u8] } else { [255; 4] };
        let v = list("TextVelocity");
        let height = self.misc_f32(&format!("{kind}TextHeight"), 0.024);
        TextTag {
            text,
            height,
            x,
            y,
            z,
            unit: None,
            color,
            velocity: (v.first().copied().unwrap_or(0.0), v.get(1).copied().unwrap_or(0.0)),
            visible: true,
            suspended: false,
            permanent: false,
            age: 0.0,
            lifespan: num("TextLifetime", 2.0),
            fadepoint: num("TextFadeStart", 1.0),
            local: true,
        }
    }

    /// Text tags age; temporary ones expire at their lifespan.
    pub fn update_text_tags(&mut self, dt: f32) {
        let mut expired = Vec::new();
        self.handles.for_kind_mut(crate::types::kind::TEXT_TAG, |h, o| {
            if let Obj::TextTag(t) = o {
                if t.suspended {
                    return;
                }
                t.age += dt;
                if !t.permanent && t.age >= t.lifespan {
                    expired.push(h);
                }
            }
        });
        for h in expired {
            self.handles.remove(h);
        }
        for t in self.local_text_tags.iter_mut().filter(|t| !t.suspended) {
            t.age += dt;
        }
        self.local_text_tags.retain(|t| t.permanent || t.age < t.lifespan);
    }

    /// The ring slot positions around a haunted mine (0x6f4d7e40): min(DataC, 8) slots
    /// at DataD, the first north of it and the rest clockwise (x by the sine, y by the
    /// cosine of k turns over the count), each facing the mine; None for unwalkable ones.
    pub(crate) fn mine_slots_pub(&self, mine: u32) -> Vec<Option<(f32, f32, f32)>> {
        self.mine_slots(mine)
    }

    /// Where an acolyte stands at a slot: 16 up and right of it (`FUN_6f4b9910`, the
    /// slot's place less -16 each way given the unit's position; read: Forestwalk's
    /// undead computer's fourth acolyte, at its slot 4, (-5.94, 1.93) cells from the
    /// mine, standing at (344.556, 518.431) for (344.056, 517.931) as it left at
    /// 32.430).
    pub(crate) fn slot_stand(x: f32, y: f32) -> (f32, f32) {
        (x + 16.0, y + 16.0)
    }

    fn mine_slots(&self, mine: u32) -> Vec<Option<(f32, f32, f32)>> {
        let Some((abgm, lvl)) = self.ability_with_code(mine, codes::ability::BLIGHTED_GOLD_MINE) else { return Vec::new() };
        let Some(m) = self.unit(mine) else { return Vec::new() };
        let a = self.objects.abilities.get(abgm);
        let n = a.map_or(5, |a| a.level_real("DataC", lvl) as usize).min(8);
        let r = a.map_or(200.0, |a| a.level_real("DataD", lvl));
        (0..n)
            .map(|k| {
                let ang = k as f32 * std::f32::consts::TAU / n as f32;
                let (x, y) = (m.x + r * ang.sin(), m.y + r * ang.cos());
                let ok = self.pathing.as_ref().is_none_or(|p| p.flags_at(p.cell_of(x, y)).is_some_and(|f| f & crate::pathing::NO_WALK == 0));
                let face = (m.y - y).atan2(m.x - x).to_degrees();
                ok.then_some((x, y, face))
            })
            .collect()
    }

    /// The ring slots of a mine held by acolytes other than `h`: each standing on its
    /// slot (16 up and right of it, as `mine_payout_terms` counts them).  One gone off
    /// holds none, its slot free to another meanwhile (read: Forestwalk's undead
    /// computer's altar's acolyte, sent back to the mine at 41.095631, the newest
    /// acolyte standing on the slot it had left keeping it, the mine's count and
    /// payout unchanged).
    fn slots_held(&self, mine: u32, h: u32, slots: &[Option<(f32, f32, f32)>]) -> Vec<usize> {
        self.unit_order
            .iter()
            .filter(|&&o| o != h)
            .filter_map(|&o| {
                let u = self.unit(o).filter(|u| !u.dead && matches!(u.action, Action::Harvest { target } if target == mine))?;
                let k = u.extra.mine_slot?;
                let (sx, sy, _) = slots.get(k).copied().flatten()?;
                let (sx, sy) = Self::slot_stand(sx, sy);
                ((u.x - sx).hypot(u.y - sy) <= 8.0).then_some(k)
            })
            .collect()
    }

    /// Whether a unit can mine a haunted mine or entangled mine of its owner.
    pub fn can_mine_covered(&self, h: u32, mine: u32) -> bool {
        let (Some(u), Some(m)) = (self.unit(h), self.unit(mine)) else { return false };
        if m.dead || m.owner != u.owner || m.constructing.is_some() {
            return false;
        }
        (self.ability_with_code(h, codes::ability::ACOLYTE_HARVEST).is_some() && self.ability_with_code(mine, codes::ability::BLIGHTED_GOLD_MINE).is_some())
            || (self.ability_with_code(h, codes::ability::WISP_HARVEST).is_some() && self.ability_with_code(mine, codes::ability::ENTANGLED_GOLD_MINE).is_some())
    }

    /// A harvest that left `before` gold in a mine at `after`: its harvester's owner
    /// hears that the mine runs low, on passing LowGoldAmount, or has collapsed
    /// (FUN_6f4382c0).
    pub(crate) fn gold_warning(&mut self, worker: u32, before: i32, after: i32) {
        let low = self.misc_f32("LowGoldAmount", 1500.0) as i32;
        if after < 1 {
            self.requests.push(Request::GoldMine { worker, collapsed: true });
        } else if before > low && after <= low {
            self.requests.push(Request::GoldMine { worker, collapsed: false });
        }
    }

    /// Takes gold from a covering mine; it collapses when empty.
    fn take_gold(&mut self, vm: &mut Vm, h: u32, mine: u32, amount: i32) -> i32 {
        let left = self.unit(mine).map_or(0, |m| m.resource);
        let take = amount.min(left).max(0);
        if let Some(m) = self.unit_mut(mine) {
            m.resource -= take;
        }
        if take > 0 {
            self.gold_warning(h, left, left - take);
        }
        if self.unit(mine).is_some_and(|m| m.resource <= 0) {
            crate::natives::units::kill_unit(self, vm, mine, 0);
        }
        take
    }

    /// An acolyte at a haunted mine: to a free ring slot, then gold every interval times
    /// the slot count.
    pub(crate) fn acolyte_harvest(&mut self, _vm: &mut Vm, h: u32, mine: u32, dt: f32) {
        if !self.can_mine_covered(h, mine) {
            let u = self.unit_mut(h).unwrap();
            u.action = Action::Idle;
            u.extra.mine_slot = None;
            crate::sim::set_anim(u, "stand");
            return;
        }
        let slots = self.mine_slots(mine);
        let taken = self.slots_held(mine, h, &slots);
        // A slot kept from before (the acolyte went off to build) holds only while no
        // other acolyte has taken it meanwhile.
        let slot = match self.unit(h).and_then(|u| u.extra.mine_slot).filter(|k| !taken.contains(k)) {
            Some(k) => Some(k),
            None => {
                // The nearest free slot.
                let (ux, uy) = self.unit(h).map(|u| (u.x, u.y)).unwrap_or_default();
                (0..slots.len())
                    .filter(|k| !taken.contains(k))
                    .filter_map(|k| slots[k].map(|(x, y, _)| ((x - ux).hypot(y - uy), k)))
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, k)| k)
            }
        };
        let Some(k) = slot else {
            // The mine is full.
            let u = self.unit_mut(h).unwrap();
            u.action = Action::Idle;
            crate::sim::set_anim(u, "stand");
            return;
        };
        let Some((sx, sy, face)) = slots.get(k).copied().flatten() else { return };
        let (sx, sy) = Self::slot_stand(sx, sy);
        let first = self.unit(h).is_some_and(|u| u.extra.mine_slot != Some(k));
        if first {
            if let Some(u) = self.unit_mut(h) {
                u.extra.mine_slot = Some(k);
                u.path.clear();
                u.work_timer = -1.0;
            }
        }
        let (ux, uy) = self.unit(h).map(|u| (u.x, u.y)).unwrap();
        if (ux - sx).hypot(uy - sy) > 8.0 {
            let need = self.unit(h).is_some_and(|u| u.path.is_empty() || u.repath_timer <= 0.0);
            if need {
                self.path_to(h, (sx, sy));
            }
            let walked = self.walk(h, dt);
            self.acolyte_in_range(h, mine, (ux, uy));
            if !walked {
                return;
            }
            if let Some(u) = self.unit_mut(h) {
                u.x = sx;
                u.y = sy;
            }
        }
        self.acolyte_in_range(h, mine, (ux, uy));
        // At its slot it works; the mine pays (haunted_mine_payouts).
        let u = self.unit_mut(h).unwrap();
        crate::sim::turn(u, face, dt);
        crate::sim::set_anim(u, "stand work gold");
        u.work_timer = 0.0;
    }

    /// An AI's acolyte walking with the walkers to its mine, in range of it at step `k`:
    /// it stops, and its walk ends there once its heading is within 0.2 of the mine's
    /// bearing (`acolyte_in_range`'s objects), its path and cluster going in the next
    /// step (`Tags::walk_ended`); till then it turns toward the mine, one turn a step
    /// (`FUN_6f16e910`: in reach, its steering stops; arrived only within
    /// `DAT_6fcd53d4`, 0.2, of the bearing; read: Forestwalk's undead computer's second
    /// acolyte, in reach at 0.75 26.8 degrees off, stopped then and arrived at 0.78;
    /// the first, 5.4 degrees off, arrived as it came in reach at 0.36).
    pub(crate) fn acolyte_step_arrive(&mut self, h: u32, k: usize) -> bool {
        use crate::efloat as ef;
        let Some(u) = self.unit(h).filter(|u| u.ai_harvest_walk()) else { return false };
        let Action::Harvest { target: mine } = u.action else { return false };
        let Some(m) = self.unit(mine) else { return false };
        let range = self.ability_with_code(h, codes::ability::ACOLYTE_HARVEST).map_or(200.0, |(a, l)| self.ability_real(a, "Rng", l));
        if (u.x - m.x).hypot(u.y - m.y) - m.collision - u.collision > range {
            return false;
        }
        if let (Some(mut mv), Some(&clock), Some(origin)) = (u.extra.mover, self.step_clocks.get(k), self.pathing.as_ref().map(|p| p.origin)) {
            let f = |v: f32| v.to_bits();
            let cell = |w: f32, o: f32| ef::div(ef::sub(f(w), f(o)), f(crate::pathing::CELL));
            let to = (cell(m.x, origin[0]), cell(m.y, origin[1]));
            let turn = self.objects.units.get(u.type_id).map_or(0.5, |o| o.real("turnRate"));
            let gait = crate::motion::Gait { top: 0, grow: 0, turn: f(turn), window: 0, reach: f(0.49) };
            if mv.face(&gait, to, clock) != crate::motion::Step::Reached {
                if let Some(u) = self.unit_mut(h) {
                    u.facing = f32::from_bits(mv.heading).to_degrees();
                    u.extra.mover = Some(mv);
                }
                return true;
            }
        }
        let Some(u) = self.unit(h) else { return false };
        let order = u.extra.ai_order.clone();
        let serial = u.extra.walk_serial;
        let first = m.extra.ai_order.is_empty();
        self.tags.release(order[10]);
        self.tags.release(order[9]);
        if first {
            let rcm = self.tags.take(codes::class::CONTINUOUS_MODIFIER);
            let rtl = self.tags.take(codes::class::THRESHOLD_LISTENER);
            if let Some(m) = self.unit_mut(mine) {
                m.extra.ai_order = vec![rcm, rtl];
            }
        }
        self.tags.walk_ended([order[17], order[16]], serial);
        if let Some(u) = self.unit_mut(h) {
            u.extra.ai_order = order[3..=8].to_vec();
            u.path.clear();
            u.extra.mover = None;
        }
        // It stands at once on the nearest free ring slot, facing the mine (read:
        // single-player saves of Forestwalk's undead computer, its first acolyte walking
        // at 0.3 seconds, 4.4 cells from its slot, there at 0.4, its heading the mine's
        // bearing; the second likewise between 0.7 and 0.8).
        self.acolyte_to_slot(h, mine);
        // Its mine's payout counts it from this step (`FUN_6f4e9560`).
        let k = self.step_range.0;
        if let Some((t, _)) = self.step_abs(k) {
            self.mine_workers_changed(mine, t);
        }
        true
    }

    /// A mine's payout terms: the workers at work there, the gold of a payout, and the
    /// period with one worker (a haunted mine's Abgm DataB times DataC, the acolytes on
    /// its ring slots; an entangled mine's Aegm DataB times its capacity, the wisps
    /// inside).
    pub(crate) fn mine_payout_terms(&self, mine: u32) -> Option<(u32, i32, f32)> {
        if let Some((aegm, lvl)) = self.ability_with_code(mine, codes::ability::ENTANGLED_GOLD_MINE) {
            let capacity = self.ability_with_code(mine, codes::ability::CARGO_HOLD_GOLD_MINE).map_or(5, |(a, l)| self.objects.abilities.get(a).map_or(5.0, |o| o.level_real("DataA", l)) as u32).max(1);
            let a = self.objects.abilities.get(aegm);
            let working = self.unit(mine).map_or(0, |m| m.inside);
            return Some((working, a.map_or(10.0, |a| a.level_real("DataA", lvl)) as i32, a.map_or(1.0, |a| a.level_real("DataB", lvl)) * capacity as f32));
        }
        let (abgm, lvl) = self.ability_with_code(mine, codes::ability::BLIGHTED_GOLD_MINE)?;
        let slots = self.mine_slots(mine);
        let working = self
            .unit_order
            .iter()
            .filter(|&&o| {
                self.unit(o).is_some_and(|u| {
                    !u.dead && matches!(u.action, Action::Harvest { target } if target == mine) && u.extra.mine_slot.and_then(|k| slots.get(k).copied().flatten()).map(|(sx, sy, _)| Self::slot_stand(sx, sy)).is_some_and(|(sx, sy)| (u.x - sx).hypot(u.y - sy) <= 8.0)
                })
            })
            .count() as u32;
        let a = self.objects.abilities.get(abgm);
        Some((working, a.map_or(10.0, |a| a.level_real("DataA", lvl)) as i32, a.map_or(1.0, |a| a.level_real("DataB", lvl)) * a.map_or(5.0, |a| a.level_real("DataC", lvl)).max(1.0)))
    }

    /// The workers at a mine counted again at main clock `t`: its payout's time left is
    /// scaled to the new period, or a first period begins, from a hundredth of a second
    /// after the change (the mine's payout is a modifier's value run down at a rate of
    /// its workers over its period, `FUN_6f4e95e0` setting the rate; read: Forestwalk's
    /// undead computer's mine, its counts changed at 0.36, 0.78, 10.979, 20.758,
    /// 32.430, and 37.737 and paying at 3.080, 12.383, 21.980, 33.494, and 38.308, each
    /// as the rate changed 0.01 after the count).
    pub(crate) fn mine_workers_changed(&mut self, mine: u32, t: f64) {
        log::debug!("mine {mine:#x} workers changed at {t:.6}");
        let t = t + 0.01;
        let Some((working, _, base)) = self.mine_payout_terms(mine) else { return };
        let period = |n: u32| base as f64 / n.max(1) as f64;
        // A change with acolytes at work and gold left starts the mine's timer for its
        // event 0xd01c5 (`FUN_6f4e95e0`).
        let changed = self.unit(mine).map_or(0, |m| m.extra.payout.map_or(0, |p| p.1)) != working;
        if changed && working > 0 && self.unit(mine).is_some_and(|m| m.resource > 0) {
            self.tags.start_timer("4e95e0");
        }
        let Some(m) = self.unit_mut(mine) else { return };
        let (due, was) = m.extra.payout.unwrap_or((0.0, 0));
        m.extra.payout = match (was, working) {
            (_, 0) => None,
            (0, n) => Some((single_in_wrap(t + period(n)), n)),
            (w, n) if w != n && due > t => Some((single_in_wrap(t + (due - t) * period(n) / period(w)), n)),
            (w, n) if w != n => Some((due, n)),
            _ => m.extra.payout,
        };
    }

    /// An acolyte arrived at its haunted mine taking the nearest free ring slot.
    fn acolyte_to_slot(&mut self, h: u32, mine: u32) {
        let slots = self.mine_slots(mine);
        let taken = self.slots_held(mine, h, &slots);
        let Some((ux, uy)) = self.unit(h).map(|u| (u.x, u.y)) else { return };
        let Some((_, k)) = (0..slots.len()).filter(|k| !taken.contains(k)).filter_map(|k| slots[k].map(|(x, y, _)| ((x - ux).hypot(y - uy), k))).min_by(|a, b| a.0.total_cmp(&b.0)) else { return };
        let Some((sx, sy, face)) = slots[k] else { return };
        let (sx, sy) = Self::slot_stand(sx, sy);
        if let Some(u) = self.unit_mut(h) {
            u.x = sx;
            u.y = sy;
            u.facing = face.rem_euclid(360.0);
            u.extra.mine_slot = Some(k);
            u.extra.cell_at = None;
            u.work_timer = -1.0;
        }
    }

    /// An AI's harvest order's walk ends as its acolyte comes within its harvest's range
    /// (Aaha's Rng, 200) of the mine, between their collision circles: its last two
    /// target tasks go, the mine's payout makes its `` `rcm `` and `` `rtl `` (its first
    /// worker's; `FUN_6f4e9650`, `FUN_6f4e9560`), and the walk's path and cluster go as
    /// the next movement step starts: at the tick's end, or, the walk ending in the
    /// tick's last step, in the next tick (`Tags::walk_ended`); the acolyte then goes on
    /// to its ring slot (traced: Forestwalk's undead computer's third acolyte in the
    /// network game's turn 4, 288.6 from the mine's center as it began, its path after
    /// the alarm's `` `pil ``; the second's in turn 8's last step, its path in turn 9;
    /// provisional: the step, by where in the tick's move the range is crossed; an
    /// acolyte not the AI's, and the payout's objects after the first worker's).
    fn acolyte_in_range(&mut self, h: u32, mine: u32, from: (f32, f32)) {
        let Some(u) = self.unit(h) else { return };
        if u.extra.ai_order.len() != crate::ai::AI_HARVEST.len() {
            return;
        }
        let Some(m) = self.unit(mine) else { return };
        let range = self.ability_with_code(h, codes::ability::ACOLYTE_HARVEST).map_or(200.0, |(a, l)| self.ability_real(a, "Rng", l));
        if (u.x - m.x).hypot(u.y - m.y) - m.collision - u.collision > range {
            return;
        }
        let gap = |x: f32, y: f32| (x - m.x).hypot(y - m.y) - m.collision - u.collision;
        let (before, after) = (gap(from.0, from.1), gap(u.x, u.y));
        let at = if before > range && before > after { (before - range) / (before - after) } else { 0.0 };
        let steps = self.step_clocks.len().max(1);
        let last = steps > 1 && (at * steps as f32).ceil() as usize >= steps;
        let order = u.extra.ai_order.clone();
        let first = m.extra.ai_order.is_empty();
        self.tags.release(order[10]);
        self.tags.release(order[9]);
        if first {
            let rcm = self.tags.take(codes::class::CONTINUOUS_MODIFIER);
            let rtl = self.tags.take(codes::class::THRESHOLD_LISTENER);
            if let Some(m) = self.unit_mut(mine) {
                m.extra.ai_order = vec![rcm, rtl];
            }
        }
        if last {
            let serial = self.tags.live.get(&order[17]).map_or(0, |e| e.1);
            self.tags.walk_ended([order[17], order[16]], serial);
        } else {
            self.tags.tick_end.extend([order[17], order[16]]);
        }
        if let Some(u) = self.unit_mut(h) {
            u.extra.ai_order = order[3..=8].to_vec();
        }
    }

    /// Haunted mines pay their owners DataA gold at a time, as one timer per mine whose
    /// period is DataB times DataC over the acolytes at work there, the time left
    /// scaled when that count changes (CAbilityBlightedGoldMine, FUN_6f4e9650 and
    /// FUN_6f4e9560; measured: three acolytes bring 10 gold every 1.67 seconds,
    /// evenly spaced, the first 1.75 seconds after they reach the mine).  An entangled
    /// mine pays the same way, its Aegm's DataA every DataB times its capacity (Aenc's
    /// DataA) over the wisps inside (measured: NightElfX04's five wisps bring 10 gold,
    /// 7 after upkeep, every second, evenly).
    pub(crate) fn haunted_mine_payouts(&mut self, vm: &mut Vm, dt: f32) {
        // (Before this tick's steps: those reach the rest, `World::mine_payouts_to`.)
        let end = self.tick_abs(0).unwrap_or(self.time as f64);
        self.haunted_mine_payouts_until(vm, dt, end);
    }

    /// The payouts due by the main clock at this tick's main tick `tick`, as the
    /// movement steps reach it (read: Forestwalk's undead computer's mine paying in
    /// turn 31 after the day's objects freed at its second step).
    pub(crate) fn mine_payouts_to(&mut self, vm: &mut Vm, tick: Option<i64>) {
        let n = self.tick_clocks.1.len();
        let i = match tick {
            Some(t) => (t - self.tick_clocks.0).clamp(0, n as i64 - 1).max(0) as usize,
            None => n.saturating_sub(1),
        };
        if let Some(end) = self.tick_abs(i) {
            log::trace!("payouts to tick {:?}: ticks from {} of {}, end {end:.6}, first {:?}, last {:?}", tick, self.tick_clocks.0, n, self.tick_abs(0), self.tick_abs(n.saturating_sub(1)));
            self.haunted_mine_payouts_until(vm, 0.0, end);
        }
    }

    /// The payouts due by a tick's last main tick, the one the next tick's clocks
    /// begin with too, after what the tick released goes (`Tags::free_due`; read:
    /// Forestwalk's undead computer's mine, due 33.494152, past turn 335's
    /// next-to-last main tick, 33.489811, and by its last, 33.494808, paying in turn
    /// 335 after the frees of the acolyte trained in it, its old `` `rtl `` the free
    /// list's top).
    pub(crate) fn last_tick_payouts(&mut self, vm: &mut Vm) {
        let last = self.tick_clocks.1.len().checked_sub(1).map(|i| self.tick_clocks.0 + i as i64);
        self.paying_last = true;
        self.mine_payouts_to(vm, last);
        self.paying_last = false;
    }

    fn haunted_mine_payouts_until(&mut self, vm: &mut Vm, dt: f32, end: f64) {
        let mines: Vec<u32> = self
            .unit_order
            .iter()
            .copied()
            // (Mines are structures: other units are not asked for their abilities.)
            .filter(|&h| self.unit(h).is_some_and(|u| !u.dead && u.is_building && u.constructing.is_none()) && (self.ability_with_code(h, codes::ability::BLIGHTED_GOLD_MINE).is_some() || self.ability_with_code(h, codes::ability::ENTANGLED_GOLD_MINE).is_some()))
            .collect();
        // Due on the main clock: a change of workers not seen at a step counts from the
        // tick's start; a payout falls in the tick whose last main tick reaches it.
        let start = self.tick_abs(0).unwrap_or(self.time as f64 - dt as f64);
        for mine in mines {
            let Some((working, per, base)) = self.mine_payout_terms(mine) else { continue };
            let period = |n: u32| base as f64 / n.max(1) as f64;
            if self.unit(mine).and_then(|m| m.extra.payout).map_or(0, |p| p.1) != working {
                self.mine_workers_changed(mine, start);
            }
            let Some((mut due, working)) = self.unit(mine).and_then(|m| m.extra.payout) else { continue };
            let mut paid_from = due;
            let owner = self.unit(mine).map_or(0, |m| m.owner);
            let mut pays = 0;
            // The next period runs from the pair made as it pays, the clock then a
            // ten-thousandth on (read: the mine's payouts 2.500101 apart with two
            // workers, 1.666765 with three, 1.250099 with four), in the engine's
            // arithmetic within the clock's wrap (read: a night elf start's entangled
            // mine's 64 payouts to 110 seconds, each the last plus 0.0001 plus the
            // period by `FUN_6f06fbb0`'s add, which drops the low bits: double precision
            // had run 0.000107 early by 64 seconds).
            while due <= end {
                log::debug!("mine {mine:#x} pays at {due:.6} (to {end:.6})");
                pays += 1;
                paid_from = due;
                let base = (due / 300.0).floor() * 300.0;
                let rel = ((due - base) as f32).to_bits();
                let next = crate::efloat::add(crate::efloat::add(rel, 1e-4f32.to_bits()), (period(working) as f32).to_bits());
                due = base + f32::from_bits(next) as f64;
            }
            if let Some(m) = self.unit_mut(mine) {
                m.extra.payout = Some((due, working));
            }
            let per = if self.slow_chopping(owner) { 1 } else { per };
            // (Its old pair goes by events a ten-thousandth apart after it pays: paying
            // so near a tick's last main tick that they fall past it, they go in the
            // next tick; read, a night elf start's entangled mine paying at 109.952751,
            // the tick's last main tick 109.952782, its old pair freed in the next turn,
            // where at 104.952461 by 104.955528 it went in the same.)
            let late = self.paying_last && paid_from + 2e-4 > end;
            for _ in 0..pays {
                let left = self.unit(mine).map_or(0, |m| m.resource);
                let got = self.take_gold(vm, mine, mine, per);
                if got > 0 {
                    self.gather(owner, mine, got, 0, 0.0);
                }
                // With gold left after it, a haunted mine's next payout is a new modifier
                // and threshold listener, the old ones then freed (`FUN_6f4efa20`,
                // `FUN_6f4e9650`, event 0xd01c4; read: Forestwalk's undead computer's
                // mine paying at 3.1 seconds, its pair made at its first acolyte's
                // arrival freed after the new one's).
                // (An entangled mine's likewise: read, a night elf start's, over LAN with
                // the original.)
                let pair = self.unit(mine).map(|m| m.extra.ai_order.clone()).unwrap_or_default();
                if left > per && pair.len() == 2 {
                    let rcm = self.tags.take(codes::class::CONTINUOUS_MODIFIER);
                    let rtl = self.tags.take(codes::class::THRESHOLD_LISTENER);
                    // (Paying after a tick's last step, the old pair goes in the next
                    // tick's first: read, a night elf start's entangled mine paying at
                    // 109.952751, the tick's last main tick 109.952782, its old pair
                    // freed in the next turn, over LAN with the original.)
                    if late {
                        self.tags.release_by_step(pair[0]);
                        self.tags.release_by_step(pair[1]);
                    } else {
                        self.tags.release(pair[0]);
                        self.tags.release(pair[1]);
                    }
                    if let Some(m) = self.unit_mut(mine) {
                        m.extra.ai_order = vec![rcm, rtl];
                    }
                }
            }
        }
    }

    /// A wisp: into its entangled mine for gold, or beside a tree for lumber.
    pub(crate) fn wisp_harvest(&mut self, _vm: &mut Vm, h: u32, target: u32, dt: f32) {
        if self.unit(target).is_some() {
            self.wisp_mine(h, target, dt);
        } else {
            self.wisp_lumber(h, target, dt);
        }
    }

    fn wisp_mine(&mut self, h: u32, mine: u32, dt: f32) {
        if !self.can_mine_covered(h, mine) {
            self.leave_mine(h);
            let u = self.unit_mut(h).unwrap();
            u.action = Action::Idle;
            crate::sim::set_anim(u, "stand");
            return;
        }
        let capacity = self.ability_with_code(mine, codes::ability::CARGO_HOLD_GOLD_MINE).map_or(5, |(a, l)| self.objects.abilities.get(a).map_or(5.0, |o| o.level_real("DataA", l)) as u32).max(1);
        // Inside, it waits; the mine pays (haunted_mine_payouts).
        if self.unit(h).is_some_and(|u| u.inside != mine) {
            if !self.approach(h, mine, 8.0, dt) {
                return;
            }
            if self.unit(mine).is_some_and(|m| m.inside >= capacity) {
                let u = self.unit_mut(h).unwrap();
                u.action = Action::Idle;
                crate::sim::set_anim(u, "stand");
                return;
            }
            if let Some(m) = self.unit_mut(mine) {
                m.inside += 1;
            }
            let u = self.unit_mut(h).unwrap();
            u.inside = mine;
            u.hidden = true;
            self.mine_work_anim(mine);
        }
    }

    /// The entangled mine shows how many wisps are inside ("stand work first" .. "fifth").
    pub(crate) fn mine_work_anim(&mut self, mine: u32) {
        const N: [&str; 5] = ["first", "second", "third", "fourth", "fifth"];
        if self.ability_with_code(mine, codes::ability::ENTANGLED_GOLD_MINE).is_none() {
            return;
        }
        if let Some(m) = self.unit_mut(mine) {
            let name = match m.inside {
                0 => "stand".to_string(),
                n => format!("stand work {}", N[(n as usize - 1).min(4)]),
            };
            crate::sim::set_anim(m, &name);
        }
    }

    /// A wisp beside a tree: DataA lumber every Dur seconds, the tree unharmed; the
    /// amount shows 100 above it (0x6f5af880).
    fn wisp_lumber(&mut self, h: u32, tree: u32, dt: f32) {
        let Some((awha, lvl)) = self.ability_with_code(h, codes::ability::WISP_HARVEST) else { return };
        if !self.is_tree_pub(tree) {
            let u = self.unit_mut(h).unwrap();
            u.action = Action::Idle;
            crate::sim::set_anim(u, "stand");
            return;
        }
        let tp = self.widget_pos(tree).unwrap_or_default();
        let inside = self.unit(h).is_some_and(|u| u.x == tp.0 && u.y == tp.1);
        if !inside {
            // To the tree, or as near as the ground lets it, then into the tree itself
            // (measured: NightElfX04's wisps gather standing at their trees' very
            // centers, one from 121 away where the trees about it let it no nearer).
            let near = self.approach(h, tree, 64.0, dt) || self.unit(h).is_some_and(|u| u.path.is_empty()) && self.edge_distance(tree, self.unit(h).unwrap().x, self.unit(h).unwrap().y).is_some_and(|d| d <= 128.0);
            if !near {
                // No way to the tree: take the nearest one instead.
                if self.unit(h).is_some_and(|u| u.path.is_empty()) {
                    if let Some(t) = self.nearest_tree_pub(h, 900.0).filter(|&t| t != tree) {
                        self.unit_mut(h).unwrap().action = Action::Harvest { target: t };
                    }
                }
                return;
            }
            let u = self.unit_mut(h).unwrap();
            let (dx, dy) = (tp.0 - u.x, tp.1 - u.y);
            let d = dx.hypot(dy);
            let step = u.move_speed * dt;
            if d > step {
                u.x += dx / d * step;
                u.y += dy / d * step;
                u.facing = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                crate::sim::set_anim(u, "walk");
                return;
            }
            u.x = tp.0;
            u.y = tp.1;
        }
        let a = self.objects.abilities.get(awha);
        let per = a.map_or(5.0, |a| a.level_real("DataA", lvl)) as i32;
        let interval = a.map_or(8.0, |a| a.level_real("Dur", lvl)).max(0.1);
        let u = self.unit_mut(h).unwrap();
        crate::sim::set_anim(u, "stand work");
        if u.harvest_source != tree {
            u.harvest_source = tree;
            u.work_timer = interval;
        }
        u.work_timer -= dt;
        if u.work_timer > 0.0 {
            return;
        }
        u.work_timer += interval;
        let owner = u.owner;
        self.gather(owner, h, 0, per, 100.0);
    }

    /// Entangle Gold Mine (Aent): a gold mine becomes the caster's entangled mine
    /// (UnitID), which takes it over.
    /// The entangled mine grows over its build time unless the order was the instant one
    /// (measured: Orc04's night elf computers entangle their mines at once, and their
    /// wisps go in 60 seconds later, egol's bldtm; NightElfX04's entangleinstant leaves
    /// a finished mine).
    pub fn entangle(&mut self, caster: u32, mine: u32, instant: bool) {
        let Some((aent, lvl)) = self.ability_with_code(caster, codes::ability::ENTANGLE) else { return };
        let Some(owner) = self.unit(caster).map(|u| u.owner) else { return };
        if !self.unit(mine).is_some_and(|m| !m.dead && !m.hidden) || self.ability_with_code(mine, codes::ability::GOLD_MINE).is_none() {
            return;
        }
        let id = crate::objects::id_from_str(self.objects.abilities.get(aent).map(|o| o.level_str("UnitID", lvl)).unwrap_or_default().trim());
        let (x, y, facing) = self.unit(mine).map(|m| (m.x, m.y, m.facing)).unwrap();
        // Where the mine stands, though its preventPlace would move it off the mine's
        // own unbuildable ground (measured: NightElfX04's entangleinstant on its mine
        // at 11136,3328 leaves the entangled mine there, in the script's rect about it,
        // where ours stood at 11008,2816 and its wisps, sent by that rect, mined nothing).
        // The mine's footprint goes first, its three regions freed in order (traced: a
        // night elf start's over LAN with the original, the entangled mine's first three
        // objects taking their slots, the last freed first).
        if let Some(footprint) = self.unit_mut(mine).map(|m| std::mem::take(&mut m.extra.footprint_slots)) {
            for s in footprint {
                self.tags.release(s);
            }
        }
        let e = crate::natives::units::create_unit_exact(self, owner, id, x, y, facing);
        if e != 0 {
            self.cover_mine(e, mine);
            if !instant {
                if let Some(u) = self.unit_mut(e) {
                    u.constructing = Some(u.build_time);
                    u.life = u.max_life * 0.1;
                    crate::sim::restart_anim(u, "birth");
                }
            }
        }
    }

    /// A finished haunted mine marks its slots with its Effectart (UndeadMineCircle).
    pub fn update_mines(&mut self) {
        let mines: Vec<u32> = self
            .unit_order
            .iter()
            .copied()
            .filter(|&h| self.unit(h).is_some_and(|u| u.constructing.is_none() && (u.dead != u.extra.slot_effects.is_empty())))
            .filter(|&h| self.ability_with_code(h, codes::ability::BLIGHTED_GOLD_MINE).is_some())
            .collect();
        for h in mines {
            if self.unit(h).is_some_and(|u| u.dead) {
                for e in std::mem::take(&mut self.unit_mut(h).unwrap().extra.slot_effects) {
                    if let Some(Obj::Effect(x)) = self.handles.get_mut(e) {
                        x.destroyed = true;
                    }
                }
                continue;
            }
            let (a, _) = self.ability_with_code(h, codes::ability::BLIGHTED_GOLD_MINE).unwrap();
            let model = self.profile_art(a, "Effectart");
            let mut effects = Vec::new();
            let (mx, my) = self.unit(h).map(|u| (u.x, u.y)).unwrap_or_default();
            for (x, y, _) in self.mine_slots(h).into_iter().flatten() {
                // Each marker faces away from the mine, its tail toward it.
                let z = self.ground_z(x, y);
                let facing = (y - my).atan2(x - mx).to_degrees();
                effects.push(self.handles.insert_unseen(Obj::Effect(Effect { model: model.clone(), x, y, z, target: None, destroyed: false, facing })));
            }
            if let Some(u) = self.unit_mut(h) {
                u.extra.slot_effects = effects;
            }
        }
    }

    /// A moon well's pool (CAbilityManaBattery, Ambt): its Effectart for the owner's race
    /// (human, orc, undead, night elf, demon) over the finished structure, risen above
    /// the ground by its mana fraction of DataD (0x6f64d2f0).
    pub fn update_moon_wells(&mut self) {
        let wells: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.ability_with_code(h, codes::ability::MANA_BATTERY).is_some()).collect();
        for h in wells {
            let Some(u) = self.unit(h) else { continue };
            let (x, y, dead, building, frac, pool, owner) = (u.x, u.y, u.dead, u.constructing.is_some(), if u.max_mana > 0.0 { u.mana / u.max_mana } else { 0.0 }, u.extra.slot_effects.first().copied(), u.owner);
            if dead || building {
                if let (true, Some(e)) = (dead, pool) {
                    if let Some(Obj::Effect(x)) = self.handles.get_mut(e) {
                        x.destroyed = true;
                    }
                    self.unit_mut(h).unwrap().extra.slot_effects.clear();
                }
                continue;
            }
            let (a, lvl) = self.ability_with_code(h, codes::ability::MANA_BATTERY).unwrap();
            let height = self.objects.abilities.get(a).map_or(0.0, |o| o.level_real("DataD", lvl));
            let z = self.ground_z(x, y) + frac * height;
            match pool {
                Some(e) => {
                    if let Some(Obj::Effect(x)) = self.handles.get_mut(e) {
                        x.z = z;
                    }
                }
                None => {
                    let race = self.players.get(owner as usize).map_or(4, |p| p.race);
                    let index = match race {
                        1 => 0,
                        2 => 1,
                        3 => 2,
                        4 => 3,
                        _ => 4,
                    };
                    let model = self.profile_art(a, "Effectart");
                    let model = model.split(',').nth(index).or_else(|| model.split(',').next()).unwrap_or_default().trim().to_string();
                    let e = self.handles.insert_unseen(Obj::Effect(Effect { model, x, y, z, target: None, destroyed: false, facing: 0.0 }));
                    self.unit_mut(h).unwrap().extra.slot_effects = vec![e];
                }
            }
        }
    }
}

/// A main clock time as the engine holds it: a single within the clock's wrap of 300
/// seconds.
fn single_in_wrap(t: f64) -> f64 {
    let base = (t / 300.0).floor() * 300.0;
    base + ((t - base) as f32) as f64
}
