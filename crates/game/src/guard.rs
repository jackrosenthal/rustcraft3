//! Creeps keep to their camps, and units call their friends to a fight (MiscGame):
//! a creep that has strayed GuardDistance from home and chased GuardReturnTime
//! seconds without being attacked heads home, as does one beyond MaxGuardDistance
//! after that time whatever attacks it, or one left idle away from home (measured: an
//! ogre, its camp's or one made by a script, chases a fleeing footman some 2000 from
//! home and turns back 5 to 6 seconds after passing 600).  A unit attacked calls the
//! idle friends within CallForHelp (CreepCallForHelp for creeps) to it.

use crate::types::*;
use crate::world::World;
use crate::codes;

impl World {
    pub fn update_guards(&mut self) {
        let (guard, max, wait) = (self.misc_f32("GuardDistance", 600.0), self.misc_f32("MaxGuardDistance", 1000.0), self.misc_f32("GuardReturnTime", 5.0));
        let now = self.time;
        let units: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead && !u.hidden && u.extra.home.is_some())).collect();
        for h in units {
            let u = self.unit_mut(h).unwrap();
            if u.extra.home.is_some_and(|p| p.0.is_nan()) {
                u.extra.home = Some((u.x, u.y));
            }
            let (hx, hy) = u.extra.home.unwrap();
            let d = (u.x - hx).hypot(u.y - hy);
            let u = self.unit_mut(h).unwrap();
            if u.extra.returning {
                if !matches!(u.action, Action::Move { .. }) || d < 32.0 {
                    u.extra.returning = false;
                    u.extra.strayed = None;
                }
                continue;
            }
            if d <= guard {
                u.extra.strayed = None;
                u.extra.idle_away = None;
                continue;
            }
            let strayed = *u.extra.strayed.get_or_insert(now);
            let chasing = matches!(u.action, Action::Attack { .. });
            let idle = matches!(u.action, Action::Idle);
            // One standing idle away from home waits GuardReturnTime first (measured: an
            // ogre that fled 971 from home stands there five seconds, then goes back).
            let idle_since = if idle { *u.extra.idle_away.get_or_insert(now) } else {
                u.extra.idle_away = None;
                now
            };
            let go = idle && now - idle_since >= wait || chasing && now - strayed >= wait && (d > max || now - u.extra.last_attacked >= wait);
            if go {
                u.extra.returning = true;
                u.extra.idle_away = None;
                // Its order reads "move" on the way (measured).
                u.order = Order { id: crate::natives::basic::order_id("move"), target_x: hx, target_y: hy, target: 0 };
                u.action = Action::Move { x: hx, y: hy };
                u.path.clear();
                u.repath_timer = 0.0;
                u.swing = None;
            }
        }
    }

    /// The idle armed friends of an attacked unit within call-for-help range join in;
    /// the unarmed ones run (`call_for_help_unarmed`).
    pub(crate) fn call_for_help(&mut self, target: u32, attacker: u32) {
        self.call_for_help_unarmed(target, attacker);
        let Some(t) = self.unit(target) else { return };
        let (owner, x, y) = (t.owner, t.x, t.y);
        if self.unit(attacker).is_none_or(|a| crate::natives::players::is_ally(self, owner, a.owner)) {
            return;
        }
        let key = if owner == PLAYER_NEUTRAL_AGGRESSIVE { "CreepCallForHelp" } else { "CallForHelp" };
        let range = self.misc_f32(key, 600.0);
        let friends: Vec<u32> = self
            .unit_order
            .iter()
            .copied()
            .filter(|&f| f != target)
            .filter(|&f| {
                self.unit(f).is_some_and(|u| {
                    u.owner == owner && !u.dead && !u.hidden && !u.is_building && !u.extra.returning && matches!(u.action, Action::Idle) && (u.x - x).hypot(u.y - y) <= range && !crate::sim::unit_weapons(self, u).is_empty()
                })
            })
            .collect();
        for f in friends {
            self.set_asleep(f, false);
            self.unit_mut(f).unwrap().action = Action::Attack { target: attacker };
            self.spell_ai(f, attacker, target);
        }
    }

    /// An attacked unit's friends without a weapon within CallForHelp, idle or walking (a
    /// sheep on a move order runs as well), run 500 away
    /// from the attacker on a move order, as it is hit, the blow killing it or not
    /// (measured: a footman's blow killing a sheep sends the sheep and the raccoon 200
    /// and 300 from it some 485-515 straight away from him; a peasant's first blow on a
    /// sheep sends those 450, 550, and 600 from it, not one 760 off; they had stood).
    pub(crate) fn call_for_help_unarmed(&mut self, target: u32, attacker: u32) {
        let Some(t) = self.unit(target) else { return };
        let (owner, x, y) = (t.owner, t.x, t.y);
        if self.unit(attacker).is_none_or(|a| a.owner == owner || owner != PLAYER_NEUTRAL_PASSIVE && crate::natives::players::is_ally(self, owner, a.owner)) {
            return;
        }
        let key = if owner == PLAYER_NEUTRAL_AGGRESSIVE { "CreepCallForHelp" } else { "CallForHelp" };
        let range = self.misc_f32(key, 600.0);
        let friends: Vec<u32> = self
            .unit_order
            .iter()
            .copied()
            .filter(|&f| f != target)
            .filter(|&f| {
                self.unit(f).is_some_and(|u| {
                    u.owner == owner && !u.dead && !u.hidden && !u.is_building && !u.paused && (u.x - x).hypot(u.y - y) <= range && crate::sim::unit_weapons(self, u).is_empty()
                })
            })
            .collect();
        for f in friends {
            self.flee_from_by(f, attacker, Some(500.0));
        }
    }
}

impl World {
    /// Creep sleep (CAbilityCreepSleep): at night an idle creep at its camp that may
    /// sleep falls asleep, CreepSleepTarget over its head, unless its owner has
    /// PLAYER_STATE_NO_CREEP_SLEEP; one that sleeps always (UnitAddSleepPerm) sleeps
    /// whenever idle.  Day, damage, or a friend's call wakes it.  One falling asleep
    /// shows it (its effect) after a random wait (`fall_asleep`).
    pub fn update_creep_sleep(&mut self, dt: f32) {
        let showing: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| u.extra.sleeping && u.extra.sleep_show_wait.is_some())).collect();
        for h in showing {
            let u = self.unit_mut(h).unwrap();
            let left = u.extra.sleep_show_wait.unwrap_or(0.0) - dt;
            if left > 0.0 {
                u.extra.sleep_show_wait = Some(left);
            } else {
                u.extra.sleep_show_wait = None;
                self.show_asleep(h);
            }
        }
        let night = self.is_night();
        let units: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead && !u.hidden && (u.extra.can_sleep || u.extra.sleep_perm))).collect();
        for h in units {
            let u = self.unit(h).unwrap();
            let allowed = self.players.get(u.owner as usize).is_none_or(|p| p.get_state(player_state::NO_CREEP_SLEEP) == 0);
            let idle = matches!(u.action, Action::Idle) && !u.extra.returning && u.swing.is_none();
            let want = idle && (u.extra.sleep_perm || night && allowed);
            if want && !u.extra.sleeping {
                self.fall_asleep(h);
            } else if u.extra.sleeping && !u.extra.sleep_perm && !(night && allowed) {
                self.set_asleep(h, false);
            }
        }
    }

    /// Night, when creeps sleep: the engine's day and night, which change 0.01 past
    /// dawn and dusk (`time_of_day_moved`).
    pub(crate) fn is_night(&self) -> bool {
        !self.daytime
    }

    /// A newly made creep that may sleep falls asleep if it is night (the original's
    /// creep sleep checks as it starts; units made as the map starts, at midnight before
    /// the melee setup's 8:00, fall asleep and wake with the day).
    pub(crate) fn creep_made(&mut self, h: u32) {
        let Some(u) = self.unit(h) else { return };
        let allowed = self.players.get(u.owner as usize).is_none_or(|p| p.get_state(player_state::NO_CREEP_SLEEP) == 0);
        if u.extra.can_sleep && !u.extra.sleeping && self.is_night() && allowed {
            self.fall_asleep(h);
        }
    }

    /// A creep falls asleep at once and shows it after a random wait of up to three
    /// seconds, drawn on creep sleep's own generator (FUN_6f524e00, stream 37, times the
    /// 3.0 at 0x6fd3c750).
    pub(crate) fn fall_asleep(&mut self, h: u32) {
        if self.unit(h).is_none_or(|u| u.extra.sleeping) {
            return;
        }
        let wait = self.rand_data.streams[crate::rng::stream::CREEP_SLEEP].real(0.0, 3.0);
        let u = self.unit_mut(h).unwrap();
        u.extra.sleeping = true;
        u.extra.sleep_show_wait = Some(wait);
    }

    pub(crate) fn set_asleep(&mut self, h: u32, on: bool) {
        let Some(u) = self.unit_mut(h) else { return };
        if u.extra.sleeping == on {
            return;
        }
        u.extra.sleeping = on;
        u.extra.sleep_show_wait = None;
        let old = std::mem::take(&mut u.extra.sleep_effect);
        if old != 0 {
            self.handles.remove(old);
        }
        if on {
            self.show_asleep(h);
        }
    }

    /// The sleep effect over a sleeping unit's head.
    fn show_asleep(&mut self, h: u32) {
        if self.unit(h).is_some_and(|u| u.extra.sleeping && u.extra.sleep_effect == 0) {
            let art = self.objects.abilities.get(*codes::ability::id::CREEP_SLEEP).map(|o| (o.list("Casterart").first().cloned().unwrap_or_default(), o.list("Casterattach").first().cloned().unwrap_or_default()));
            if let Some((model, attach)) = art.filter(|a| !a.0.is_empty()) {
                let e = self.handles.insert_unseen(Obj::Effect(Effect { model, x: 0.0, y: 0.0, z: 0.0, target: Some((h, attach)), destroyed: false, facing: 0.0 }));
                if let Some(u) = self.unit_mut(h) {
                    u.extra.sleep_effect = e;
                }
            }
        }
    }
}

impl World {
    /// A computer player's unit hurt by an enemy may run from it instead of answering,
    /// when the player's AI lets its units (SetUnitsFlee) or its Heroes (SetHeroesFlee)
    /// flee (FUN_6f5fa400, FUN_6f607ba0).  An illusion, one disabled or moving already,
    /// or one whose acquisition range is under 100 stays; one without a weapon runs,
    /// and from an attacker without one none does.  Of their weapons' reaches at each
    /// other: an attacker not free to fight (disabled) is run from when the unit reaches
    /// farther, or when it is ensnared and not the unit's target.  The unit runs as its
    /// life falls into 600 to 610, 500 to 510, and so on to 100 to 110 (only 200 to 210
    /// and 100 to 110 for a unit reaching 200 or less hurt by one reaching 200 or more);
    /// a unit not a Hero below 150; a Hero in 400 to 410 or 300 to 310, from a Hero
    /// reaching under 200 that it outreaches past 200, below 200, or below a third of
    /// its most.  It runs 300 straight away (a Hero that low, or from an attacker
    /// without a weapon), or else the attacker's reach and 100 more (FUN_6f5fc350),
    /// ordered to move.  Measured: a computer's ghoul struck to 103 and to 47 in a
    /// creep camp is ordered to move, and comes back.
    pub(crate) fn ai_flees(&mut self, h: u32, attacker: u32) -> bool {
        let (Some(u), Some(a)) = (self.unit(h), self.unit(attacker)) else { return false };
        if u.dead || u.is_building || u.paused || u.extra.illusion.is_some() || crate::natives::players::is_ally(self, u.owner, a.owner) {
            return false;
        }
        let Some(st) = self.ai.get(&u.owner) else { return false };
        let flag = if u.is_hero { "heroes_flee" } else { "units_flee" };
        if !st.flags.get(flag).copied().unwrap_or(false) || u.order.id == crate::natives::basic::order_id("move") || self.buff_mods(h).4 {
            return false;
        }
        let mine = crate::sim::unit_weapons(self, u);
        let theirs = crate::sim::unit_weapons(self, a);
        let reach = |ws: &[(u8, crate::sim::Weapon)], from: &Unit, to: &Unit| ws.iter().find(|(_, w)| crate::sim::can_target(self, w, from, to)).map_or(0.0, |(_, w)| w.range);
        let (mine_r, theirs_r) = (reach(&mine, u, a), reach(&theirs, a, u));
        let life = u.life;
        let run = if mine.is_empty() {
            true
        } else if u.acquire_range < 100.0 || theirs.is_empty() {
            false
        } else {
            let attacker_free = !a.paused && !self.buff_mods(attacker).4;
            let ensnared = a.buffs.iter().any(|b| b.id == *codes::buff::id::ENSNARE_BENS);
            let targeting = matches!(u.action, Action::Attack { target } if target == attacker);
            let band = |n: f32| life >= n && life <= n + 10.0;
            let bands: &[f32] = if theirs_r >= 200.0 && mine_r <= 200.0 { &[200.0, 100.0] } else { &[600.0, 500.0, 400.0, 300.0, 200.0, 100.0] };
            if !attacker_free && (mine_r > theirs_r || (!targeting && ensnared)) {
                true
            } else if bands.iter().any(|&n| band(n)) {
                true
            } else if !u.is_hero {
                life < 150.0
            } else {
                band(400.0) || band(300.0) || (a.is_hero && a.extra.illusion.is_none() && theirs_r < 200.0 && mine_r > 200.0) || life < 200.0 || life < u.max_life / 3.0
            }
        };
        if !run {
            return false;
        }
        let low_hero = u.is_hero && (life < 200.0 || life < u.max_life / 3.0);
        let dist = if low_hero || theirs.is_empty() { 300.0 } else { theirs_r + 100.0 };
        let (dx, dy) = (u.x - a.x, u.y - a.y);
        let d = dx.hypot(dy);
        let (nx, ny) = if d > 0.001 { (dx / d, dy / d) } else { (u.facing.to_radians().cos(), u.facing.to_radians().sin()) };
        let (fx, fy) = self.clamp_to_map(u.x + nx * dist, u.y + ny * dist);
        let u = self.unit_mut(h).unwrap();
        u.action = Action::Move { x: fx, y: fy };
        u.order = Order { id: crate::natives::basic::order_id("move"), target_x: fx, target_y: fy, target: 0 };
        u.path.clear();
        u.swing = None;
        true
    }
}

impl World {
    /// The time of day moved from `old` to `new` (the clock, or SetFloatGameState): its
    /// events that became true fire, and at a change between day and night every unit
    /// takes it, the last made first, and sleeping creeps wake with the day.  Measured
    /// in the original's tags: each time-of-day event fired runs its trigger and makes a
    /// timer; the change makes two timers for day, one for night; then each unit a
    /// timer (`rcm), and a creep that wakes one for each spell it casts (Ensnare a
    /// region too), after its own.
    /// A set time passes an event of the time of day's listener: one for equal when the
    /// time passes its value (forward, through midnight too), the others when they
    /// become true.
    fn time_event_passed(op: i32, value: f32, old: f32, new: f32) -> bool {
        const EQUAL: i32 = 2;
        if op == EQUAL {
            return if old <= new { old < value && value <= new } else { value > old || value <= new };
        }
        crate::world::compare(op, new, value) && !crate::world::compare(op, old, value)
    }

    /// As the time runs each event is a listener on it (`FUN_6f27a110`): those for
    /// less than or at most fire their triggers as it falls past their values, those
    /// for at least or greater than as it rises past, one for equal as it rises past,
    /// replaced by one the other way before its trigger runs, and as it falls past,
    /// replaced only (`FUN_6f27c5c0`).  Through midnight the time rises to the day's
    /// end and falls back from there (its FloatModifier set back, event 0x80262), where
    /// the night's listener of the change between day and night, on its falling below
    /// dusk, is replaced by one on its rising past dawn, it still being night.  The
    /// listeners passed fire the latest made first; the old listeners and the
    /// triggers' executions go at the tick's end, in the order let go (read: at dusk the
    /// Night trigger's `+tex`, then the Dusk event's `` `rtl `` and `+tex`; at midnight
    /// the change's `` `rtl ``, Dusk's and Dawn's, then Day's and Night's `+tex`).
    fn time_listeners_crossed(&mut self, vm: &mut w3_jass::Vm, old: f32, new: f32) {
        use crate::types::EventKind;
        let hours = self.misc_f32("DayHours", 24.0);
        let wrapped = new < old;
        let rises = |v: f32| if wrapped { (old < v && v <= hours) || v <= new } else { old < v && v <= new };
        let falls = |v: f32| wrapped && new < v && v < hours;
        // (listener's making: re-made ones by when, the rest by their registration; what
        // it does)
        let mut passed: Vec<((u8, u64), Option<(u32, bool, bool)>)> = Vec::new();
        for &e in &self.events {
            let Some(crate::types::Obj::Event(r)) = self.handles.get(e) else { continue };
            let EventKind::GameState { state: 2, op, value } = r.kind else { continue };
            let (remake, trigger) = match op {
                2 => (rises(value) || falls(value), rises(value)),
                0 | 1 => (false, falls(value)),
                3 | 4 => (false, rises(value)),
                _ => (false, false),
            };
            if remake || trigger {
                let made = self.tags.listener_made.get(&e).map_or((0, e as u64), |&b| (1, b));
                passed.push((made, Some((e, remake, trigger))));
            }
        }
        let (dusk, eps) = (self.misc_f32("Dusk", 18.0), 0.01);
        if !self.daytime && falls(dusk - eps) {
            passed.push(((1, self.tags.day_listener_made), None));
        }
        if passed.is_empty() {
            return;
        }
        passed.sort_by(|a, b| b.0.cmp(&a.0));
        // (The orders' objects waiting for the tick's end keep their place.)
        let waiting = std::mem::take(&mut self.tags.issued);
        for (_, what) in passed {
            match what {
                Some((e, remake, trigger)) => {
                    if remake {
                        let s = self.tags.take(codes::class::THRESHOLD_LISTENER);
                        self.tags.listener_made.insert(e, self.tags.born as u64);
                        if let Some(old) = self.tags.event_timers.insert(e, s) {
                            self.tags.game_key_freed(old);
                            self.tags.issued.push(old);
                        }
                    }
                    if trigger {
                        self.exec_at_tick_end = true;
                        self.fire_registrations_pub(vm, crate::types::EventCtx::default(), vec![e]);
                        self.exec_at_tick_end = false;
                    }
                }
                None => {
                    let s = self.tags.take(codes::class::THRESHOLD_LISTENER);
                    self.tags.day_listener_made = self.tags.born as u64;
                    if let Some(old) = self.tags.day_timer.replace(s) {
                        self.tags.game_key_freed(old);
                        self.tags.issued.push(old);
                    }
                    if let Some(old) = self.tags.day_timer_2.take() {
                        self.tags.game_key_freed(old);
                        self.tags.issued.push(old);
                    }
                }
            }
        }
        self.tags.flush_issued();
        self.tags.issued = waiting;
    }

    /// A set time passes the events' listeners, the latest made first (as the clock's,
    /// provisional for a set): one for equal is replaced by one the other way, the old
    /// one released (traced), and runs its trigger only if the time is its value, to
    /// 0.001 (`FUN_6f27c5c0`, `DAT_6fcd53a0`); the others run their triggers and stay
    /// (read: setting the time from night to 8 replaces Blizzard.j's dawn event's
    /// listener, equal to 6, without running its trigger, and runs its day trigger,
    /// greater than or equal to 6, its listeners kept: the quiet test map's save).
    pub(crate) fn time_of_day_moved(&mut self, vm: &mut w3_jass::Vm, old: f32, new: f32, set: bool) {
        use crate::types::EventKind;
        if set {
            const EQUAL: i32 = 2;
            let mut passed: Vec<((u8, u64), u32, bool)> = Vec::new();
            for &e in &self.events {
                let Some(crate::types::Obj::Event(r)) = self.handles.get(e) else { continue };
                let EventKind::GameState { state: 2, op, value } = r.kind else { continue };
                if Self::time_event_passed(op, value, old, new) {
                    let made = self.tags.listener_made.get(&e).map_or((0, e as u64), |&b| (1, b));
                    passed.push((made, e, op == EQUAL));
                }
            }
            passed.sort_by(|a, b| b.0.cmp(&a.0));
            // (Each takes a count of the property module's: the trigger run, `FUN_6f298250`,
            // and an equal one's callback, `FUN_6f27c820`, before its listener remade;
            // traced on the quiet test map's melee setup.)
            for (_, e, equal) in passed {
                let runs = if equal {
                    self.tags.prop_count += 1;
                    let s = self.tags.take(codes::class::THRESHOLD_LISTENER);
                    self.tags.listener_made.insert(e, self.tags.born as u64);
                    if let Some(old) = self.tags.event_timers.insert(e, s) {
                        self.tags.game_key_freed(old);
                        self.tags.doom(old);
                    }
                    matches!(self.handles.get(e), Some(crate::types::Obj::Event(r)) if matches!(r.kind, EventKind::GameState { value, .. } if (new - value).abs() < 0.001))
                } else {
                    true
                };
                if runs {
                    self.fire_registrations_pub(vm, crate::types::EventCtx::default(), vec![e]);
                }
            }
        } else {
            self.time_listeners_crossed(vm, old, new);
        }
        // Day and night change on listeners of their own, 0.01 past dawn and dusk
        // (`FUN_6f283c80`): by day, night comes as the time passes Dusk and 0.01 or
        // falls below Dawn less 0.01; by night, day comes as it passes Dawn and 0.01 or
        // falls below Dusk less 0.01 (read: the change at main clock 200.199966, the
        // dusk triggers at 200.0).
        let (dawn, dusk, eps) = (self.misc_f32("Dawn", 6.0), self.misc_f32("Dusk", 18.0), 0.01);
        let day = if self.daytime { !(new >= dusk + eps || new < dawn - eps) } else { new >= dawn + eps && new < dusk - eps };
        if day == self.daytime {
            return;
        }
        self.daytime = day;
        // The change's timers; the engine's day timer before them is released (traced:
        // slot 0x287 at Booty Bay's first day; which new one takes its place is not yet
        // measured, the first here).
        // (A count of the property module's first, `FUN_6f2891b0`.)
        self.tags.bump_prop(1, "dayc");
        let first = self.tags.take(codes::class::THRESHOLD_LISTENER);
        self.tags.day_listener_made = self.tags.born as u64;
        let second = day.then(|| self.tags.take(codes::class::THRESHOLD_LISTENER));
        // Both of the last change's go as it ends, before the step's walk ends (read:
        // the first dawn's two at nightfall; the night's at dawn, before a walk end's
        // tree in that step).
        let old: Vec<u32> = [self.tags.day_timer.replace(first), std::mem::replace(&mut self.tags.day_timer_2, second)].into_iter().flatten().collect();
        for &s in &old {
            self.tags.game_key_freed(s);
        }
        // Dead ones too, while their corpses remain (measured: a creep killed by script).
        let units: Vec<u32> = self.unit_order.iter().rev().copied().filter(|&h| self.unit(h).is_some()).collect();
        // The objects of the creeps falling asleep, freed after the last change's
        // listeners (read: Twisted Meadows' first nightfall, before the tree of a walk
        // that ended in the turn's last step).
        let mut slept: Vec<u32> = Vec::new();
        // Each unit's object of the change lasts three seconds of the main clock (traced:
        // queued with an event 3.0 seconds on, freed in the turn after, in the order
        // made).
        let now = self.time_of_day_clock;
        let mut old_life: Vec<u32> = Vec::new();
        for h in units {
            let s = self.tags.take(codes::class::CONTINUOUS_MODIFIER);
            self.tags.doom_at(now + 3.0, s);
            let birth = self.tags.live.get(&s).map_or(0, |e| e.1);
            if let Some(u) = self.unit_mut(h) {
                u.extra.day_rcm = Some(s);
                u.extra.day_ref = Some((s, birth));
                u.extra.sight_stamp = Some((now + 3.0) as f32);
            }
            self.regeneration_at_change(h, day, &mut old_life);
            let Some(u) = self.unit(h).filter(|u| !u.dead) else { continue };
            // With the night an idle melder not hidden begins to meld, fading out over
            // Shadowmeld's DataB: its timer and a listener, made after its object of the
            // change, freed as the fade ends, when it hides (`FUN_6f51d0a0` on event
            // 0xd01d6, `FUN_6f5067b0`; read: Echo Isles' Murloc Nightcrawlers at the
            // first nightfall, each pair right after its object; provisional: the fade's
            // length, as the day's).
            if !day && !u.hidden {
                if let Some((a, lvl)) = self.ability_with_code(h, codes::ability::SHADOW_MELD) {
                    let idle = matches!(u.action, Action::Idle | Action::Hold) && u.swing.is_none() && u.casting.is_none();
                    let hidden = u.buffs.iter().any(|b| b.ability == a);
                    if idle && !hidden && u.extra.meld_fade_until.is_none() {
                        let fade = self.data(a, "DataB", lvl);
                        let mut slots = Vec::new();
                        for c in [codes::class::CONTINUOUS_MODIFIER, codes::class::THRESHOLD_LISTENER] {
                            let s = self.tags.take(c);
                            self.tags.doom_at(now + fade as f64, s);
                            slots.push(s);
                        }
                        let t = self.time;
                        if let Some(u) = self.unit_mut(h) {
                            u.extra.fade_slots = slots;
                            u.extra.meld_fade_until = Some(t + fade);
                        }
                    }
                }
            }
            let Some(u) = self.unit(h).filter(|u| !u.dead) else { continue };
            // With the night an idle creep that may sleep falls asleep at once
            // (measured: a creep made by day, after a night set by script, wakes making
            // its spells' timers when the day is set again).
            if !day {
                let allowed = self.players.get(u.owner as usize).is_none_or(|p| p.get_state(player_state::NO_CREEP_SLEEP) == 0);
                let idle = matches!(u.action, Action::Idle) && !u.extra.returning && u.swing.is_none();
                if u.extra.can_sleep && !u.hidden && allowed && idle && !u.extra.sleeping {
                    // Its spells' listeners go as it sleeps, the last first, Ensnare's
                    // in-range object after the listener made before it (read: at
                    // nightfall, after every unit's object of the change).
                    let (listeners, pil) = self.unit_mut(h).map(|u| (std::mem::take(&mut u.extra.mana_listeners), u.extra.ensnare_pil.take())).unwrap_or_default();
                    // (Its spells name them no longer: their slots freed may be taken by
                    // others' objects.)
                    if let Some(u) = self.unit_mut(h) {
                        u.extra.spell_owners.retain(|o| !listeners.iter().any(|l| l.1 == o.0));
                        u.extra.spell_timers.retain(|&s| !listeners.iter().any(|l| l.1 == s));
                    }
                    for (_, s) in listeners.iter().rev() {
                        slept.push(*s);
                        if let Some((_, p)) = pil.filter(|&(r, _)| r == *s) {
                            slept.push(p);
                        }
                    }
                    if let Some((r, p)) = pil.filter(|&(r, _)| !listeners.iter().any(|l| l.1 == r)) {
                        let _ = r;
                        slept.push(p);
                    }
                    // A flyer's detection object goes too (provisional: its place after
                    // the listeners, read only as a whelp is made asleep).
                    if let Some(p) = self.unit_mut(h).and_then(|u| u.extra.flyer_pil.take()) {
                        slept.push(p);
                        if let Some(u) = self.unit_mut(h) {
                            u.extra.flyer_sleeping = true;
                        }
                    }
                    self.fall_asleep(h);
                }
                continue;
            }
            // A melded unit's meld ends with the day: it fades in over Shadowmeld's DataB,
            // its timer and a listener made as the day's object of it, freed together
            // as the fade ends (`FUN_6f508ae0`, `FUN_6f509170`, `FUN_6f694b20`; read:
            // Forestwalk's Satyr Shadowdancers at the first dawn, freed 2.5 seconds on).
            if let Some((a, lvl)) = self.ability_with_code(h, codes::ability::SHADOW_MELD) {
                // Each meld ending starts its fade's timer, whether or not the fade makes
                // its objects (`FUN_6f509170`, event 0xd01be; read: Forestwalk's nine
                // satyrs at the first dawn).
                self.tags.start_timer("509170");
                let Some(u) = self.unit(h) else { continue };
                let idle = matches!(u.action, Action::Idle | Action::Hold) && u.swing.is_none() && u.casting.is_none();
                let melded = u.buffs.iter().any(|b| b.ability == a) || (u.extra.meld_active_since.is_none() && !u.extra.meld_acting && idle);
                if melded {
                    let fade = self.data(a, "DataB", lvl) as f64;
                    let mut slots = Vec::new();
                    for c in [codes::class::CONTINUOUS_MODIFIER, codes::class::THRESHOLD_LISTENER] {
                        let s = self.tags.take(c);
                        self.tags.doom_at(now + fade, s);
                        slots.push(s);
                    }
                    let t = self.time;
                    if let Some(u) = self.unit_mut(h) {
                        u.extra.fade_slots = slots;
                        u.buffs.retain(|b| b.ability != a);
                        u.extra.meld_acting = true;
                        u.extra.meld_active_since = Some(t);
                    }
                }
            }
            let Some(u) = self.unit(h) else { continue };
            if !u.extra.sleeping || u.extra.sleep_perm {
                continue;
            }
            let spells: Vec<crate::objects::Id> = u.abilities.iter().map(|(a, _)| *a).collect();
            // Waking starts timers: each auto-target spell's (CAbilityAutoTargetSpell
            // vf267: Heal, Inner Fire, Repair, ...), its autocast one's (vf270), then its
            // attack's (`FUN_6f49d220`; traced: the quiet test map's creeps at the melee
            // setup's 8:00, the last made first, a High Priest's Heal and Inner Fire).
            let armed = self.objects.units.get(u.type_id).is_some_and(|o| o.int("weapsOn") != 0);
            // (Its type's autocast ability, as its making gave it an order: `tag_unit`.)
            let auto = self.objects.units.get(u.type_id).map(|o| crate::objects::id_from_str(o.text("auto").trim())).unwrap_or([0; 4]);
            let owner = u.owner;
            let autocasting = auto[0] != 0 && spells.iter().any(|a| self.ability_code(*a).as_bytes() == auto && self.ability_enabled(owner, *a));
            // (The last in its list first, Abolish Magic among them, its autocast one
            // apart: read, a High Priest's Abolish Magic's count before Inner Fire's,
            // then Heal's as its autocast's.)
            for a in spells.iter().rev() {
                let code = self.ability_code(*a);
                if autocasting && code.as_bytes() == auto {
                    continue;
                }
                // (Animate Dead's and Mana Burn's looks, vf50, in the same order, by the
                // ability's own code, its object's class, not the spell it plays as: read,
                // Forestwalk's creeps at the first day.)
                let class = self.objects.abilities.get(*a).map(|o| crate::objects::id_from_str(o.text("code").trim()));
                if let Some(name) = match class.as_ref() {
                    Some(codes::ability::id::ANIMATE_DEAD_CREEP) => Some("6060e0"),
                    Some(codes::ability::id::DEMON_HUNTER_MANA_BURN) => Some("606c60"),
                    _ => None,
                } {
                    let n = self.tags.start_timer(name);
                    let c = class.unwrap();
                    let slot = self.unit(h).and_then(|u| u.extra.object_slots[2].iter().map(|&(s, _)| s).find(|s| self.tags.live.get(s).is_some_and(|e| e.0 == c)));
                    if let Some(slot) = slot {
                        self.tags.timer_objects.entry(slot).or_default().push((n, name.into(), self.time, 0.0));
                    }
                    continue;
                }
                if matches!(code.as_str(), codes::ability::REPAIR_ORC | codes::ability::RENEW | codes::ability::RESTORATION | codes::ability::HEAL | codes::ability::HEAL_CREEP_NORMAL | codes::ability::INNER_FIRE | codes::ability::ABOLISH_MAGIC | codes::ability::REPLENISH_LIFE_AND_MANA | codes::ability::REPLENISH_LIFE | codes::ability::REPLENISH_MANA | codes::ability::CURSE | codes::ability::BLOODLUST | codes::ability::FAERIE_FIRE | codes::ability::RAISE_DEAD) {
                    let n = self.tags.start_timer("422820");
                    let c = crate::objects::id_from_str(&code);
                    self.tags.autotarget_due.push(self.time + 0.015);
                    self.tags.autotarget_info.push((h, c));
                    self.tags.autotarget_saved.push(f32::from_bits(crate::efloat::add(self.time.to_bits(), 0.02f32.to_bits())));
                    self.tags.autotarget_timers.insert((h, c), (n, f32::from_bits(crate::efloat::add(self.time.to_bits(), 0.02f32.to_bits())), 0.02));
                }
            }
            if autocasting {
                let n = self.tags.start_timer("436a50");
                // (Its ability's code: the type names its id.)
                let auto = self.objects.abilities.get(auto).map_or(auto, |o| crate::objects::id_from_str(o.text("code").trim()));
                self.tags.autotarget_due.push(self.time + 0.015);
                self.tags.autotarget_info.push((h, auto));
                self.tags.autotarget_saved.push(f32::from_bits(crate::efloat::add(self.time.to_bits(), 0.02f32.to_bits())));
                self.tags.autotarget_timers.insert((h, auto), (n, f32::from_bits(crate::efloat::add(self.time.to_bits(), 0.02f32.to_bits())), 0.02));
            }
            if armed {
                let n = self.tags.start_timer("49d220");
                let now = self.time;
                if let Some(u) = self.unit_mut(h) {
                    u.extra.attack_timer = Some((n, now, 2.0));
                }
            }
            let table = crate::tags::AbilityObjects::get();
            // Each spell's listener on its mana (`` `rtl ``): made below its cost, then,
            // the creep's mana gone to none, again above it in the reverse order, in the
            // slots the first freed (traced: a High Priest's Heal, Inner Fire, and Abolish
            // Magic; its Heal's the last, re-armed as its mana passes 5.1).
            let mut costs = Vec::new();
            let mut slots = Vec::new();
            let mut owners = Vec::new();
            let mut pil = None;
            for a in spells {
                let Some(code) = self.objects.abilities.get(a).map(|o| crate::objects::id_from_str(o.text("code").trim())) else { continue };
                if table.objects(&a, &code).contains(codes::class::THRESHOLD_LISTENER) {
                    let s = self.tags.take(codes::class::THRESHOLD_LISTENER);
                    // (Then a count of the property module's as it settles,
                    // `FUN_6f161800`; traced: each woken creep's listeners, but Ensnare's,
                    // its in-range object made instead.)
                    if code != *codes::ability::id::ENSNARE {
                        self.tags.bump_prop(1, "wake");
                    }
                    slots.push(s);
                    owners.push(code);
                    costs.push(self.objects.abilities.get(a).map_or(0.0, |o| o.level_real("Cost", 1)) + 0.1);
                    if code == *codes::ability::id::ENSNARE {
                        pil = Some((s, self.tags.take(codes::class::IN_RANGE_LISTENER)));
                    }
                }
            }
            slots.reverse();
            // One whose cost its mana is past already waits for it to fall (read: creeps
            // waking with full mana at dawn made their listeners, none replaced after).
            let mana = self.unit(h).map_or(0.0, |u| u.mana);
            // (Past its cost itself, not its cost and 0.1: read, a Forest Troll
            // Trapper's spell of no cost waits for its mana to fall.)
            let costs: Vec<f32> = costs.into_iter().map(|c| if mana >= c - 0.1 { f32::INFINITY } else { c }).collect();
            let born = self.tags.born;
            if let Some(u) = self.unit_mut(h) {
                // (Each its spell's: the spells' listeners in the reverse order, each
                // spell's cost its own.)
                u.extra.spell_owners = slots.iter().copied().zip(owners).collect();
                u.extra.mana_listeners = costs.into_iter().zip(slots).collect();
                u.extra.ensnare_pil = pil;
                u.extra.woke_at = Some(born);
            }
            // A flyer's detection makes its in-range object again, the one it had gone
            // as it fell asleep (`FUN_6f40bb00`, `FUN_6f3f8640`; read: Forestwalk's Green
            // Dragon Whelps at the first dawn).
            if self.unit(h).is_some_and(|u| u.extra.flyer_sleeping) {
                let s = self.tags.take(codes::class::IN_RANGE_LISTENER);
                if let Some(u) = self.unit_mut(h) {
                    u.extra.flyer_pil = Some(s);
                    u.extra.flyer_sleeping = false;
                }
            }
            self.set_asleep(h, false);
        }
        let mut old = old;
        old.extend(old_life);
        // One set by script lets them go as the next turn starts (traced: the engine's
        // day timer at load, slot 0x287, at the game's first dawn).
        for s in old.into_iter().chain(slept) {
            if set {
                self.tags.doom(s);
            } else {
                self.tags.release(s);
            }
        }
    }

    /// A unit regenerating by night alone has its life's modifier made as the night
    /// falls, one by day alone as the day breaks, right after its object of the change
    /// (read: the original's save of a night elf start a second after the first
    /// nightfall, each wisp's and the Tree of Life's two `` `rcm `` together among the
    /// units' objects; over LAN, the melders' pairs after them).  Provisional: each
    /// losing its own as its time ends, with the last change's listeners.
    fn regeneration_at_change(&mut self, h: u32, day: bool, old: &mut Vec<u32>) {
        let Some(u) = self.unit(h).filter(|u| !u.dead) else { return };
        let Some(regen) = self.objects.units.get(u.type_id).map(|o| o.str("regenType").to_ascii_lowercase()) else { return };
        let now = match regen.trim() {
            "night" => !day,
            "day" => day,
            _ => return,
        };
        if now != u.extra.no_life_rcm {
            return;
        }
        if now {
            let s = self.tags.take(codes::class::CONTINUOUS_MODIFIER);
            let birth = self.tags.live.get(&s).map_or(0, |e| e.1);
            if let Some(u) = self.unit_mut(h) {
                u.extra.object_slots[1].insert(0, (s, birth));
                u.extra.no_life_rcm = false;
            }
        } else {
            let life = self.unit(h).and_then(|u| u.extra.object_slots[1].iter().position(|&(s, b)| self.tags.live.get(&s).is_some_and(|e| &e.0 == codes::class::CONTINUOUS_MODIFIER && e.1 == b)));
            if let Some(u) = self.unit_mut(h) {
                if let Some(k) = life {
                    old.push(u.extra.object_slots[1].remove(k).0);
                }
                u.extra.no_life_rcm = true;
            }
        }
    }
}
