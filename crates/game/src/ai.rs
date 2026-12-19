//! Computer players: each runs its race script (with common.ai) in its own JASS VM, and the
//! engine carries out what the script asks for through the AI natives (production,
//! harvesting, towns, and the attack and defense "captains").

use std::collections::VecDeque;
use crate::collections::HashMap;

use w3_jass::{FuncId, NativeResult, Outcome, Thread, Value, Vm};

use crate::natives::{Args, boolean, handle, int, none, reg};
use crate::objects::{Id, id_from_int, id_from_str, id_to_int};
use crate::types::*;
use crate::world::{NativeFn, World};
use crate::codes;

/// The AI script's virtual machine and its threads.  Kept apart from [`AiState`] so the VM
/// can be borrowed mutably while natives change the AI state in the world.
pub struct AiVm {
    pub vm: Vm,
    pub sleepers: Vec<(f32, Thread)>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Captain {
    pub home: (f32, f32),
    pub units: Vec<u32>,
    pub goal: Option<(f32, f32)>,
    pub target: u32,
    pub retreating: bool,
    /// Its size when last a unit joined: those lost since count against its readiness.
    #[serde(default)]
    pub peak: usize,
    /// Where it stands as a pathing object (its position cluster), its region turning
    /// others' searches aside (`World::regions_taken`): its home as it is made, placed
    /// as a ground unit's of collision 16 among the units then (read: Forestwalk's
    /// undead computer's defense captain at cells (352.5, 503.5) beside its home
    /// (352.0, 504.0), a start acolyte there; its attack captain at its home; both
    /// still to 1.0 seconds).
    #[serde(default)]
    pub place: Option<(f32, f32)>,
    /// Its objects' slots as CreateCaptains made them: itself (`AI-C`), its position,
    /// its two regions, its path, and its four in-range listeners.
    #[serde(default)]
    pub objects: Vec<u32>,
    /// The main clock as it was made (f32 bits), for its timers' dues.
    #[serde(default)]
    pub made_at: u32,
}

/// A captain's size as a pathing object.
pub const CAPTAIN_COLLISION: f32 = 16.0;

/// An AI thread's object (CThreadAI): its slot, its number (its main's 0, then each
/// thread started in turn), and its last sleep: its length, its timer's count, and when
/// it ends.
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ThreadObject {
    pub slot: u32,
    pub number: u32,
    pub sleep: f32,
    pub count: u32,
    pub due: f32,
}

/// An AI's harvest order on an acolyte at a haunted mine, its objects in order
/// (`FUN_6f9c7892`, `FUN_6f680319`, `FUN_6f67c0d4`: the AI's order, a block, a task; the
/// AI's target task `FUN_6f9cd49c`; the harvest ability's (`FUN_6f42697d`): a block,
/// three tasks, three target tasks, three tasks, a block; then its walk's cluster goal,
/// cluster, and path; traced, Forestwalk's undead computer's three at its 0.1-second
/// wake in the network game).
pub const AI_HARVEST: [&crate::tags::Code; 18] = [codes::class::ORDER, codes::class::TASK_A, codes::class::TASK, codes::class::ORDER_TASKS, codes::class::TASK_A, codes::class::TASK, codes::class::TASK, codes::class::TASK, codes::class::TASK_T, codes::class::TASK_T, codes::class::TASK_T, codes::class::TASK, codes::class::TASK, codes::class::TASK, codes::class::TASK_A, codes::class::CLUSTER_GOAL, codes::class::CLUSTER, codes::class::PATH];

/// An AI's wood harvest order on a worker, its objects in order: `AI_HARVEST`'s with a
/// task more before its target tasks and one after them (traced: Forestwalk's undead
/// computer's ghoul at 1.1).
pub const AI_WOOD: [&crate::tags::Code; 20] = [codes::class::ORDER, codes::class::TASK_A, codes::class::TASK, codes::class::ORDER_TASKS, codes::class::TASK_A, codes::class::TASK, codes::class::TASK, codes::class::TASK, codes::class::TASK, codes::class::TASK_T, codes::class::TASK_T, codes::class::TASK_T, codes::class::TASK, codes::class::TASK, codes::class::TASK, codes::class::TASK, codes::class::TASK_A, codes::class::CLUSTER_GOAL, codes::class::CLUSTER, codes::class::PATH];

/// An AI's build order on a worker, its objects in order (`FUN_6f9cb885`: `ord.`, two
/// blocks, three tasks, two `tsk.`, three tasks, a `tskO`, a task, a block, and its
/// walk's cluster goal, cluster, and path; traced, Forestwalk's undead computer's crypt
/// begun by an acolyte at its wake, and its altar in turn 45).
pub const AI_BUILD: [&crate::tags::Code; 17] = [codes::class::ORDER_POINT, codes::class::TASK_A, codes::class::TASK_A, codes::class::TASK, codes::class::TASK, codes::class::TASK, b"tsk.", b"tsk.", codes::class::TASK, codes::class::TASK, codes::class::TASK, codes::class::TASK_O, codes::class::TASK, codes::class::TASK_A, codes::class::CLUSTER_GOAL, codes::class::CLUSTER, codes::class::PATH];

fn seven() -> usize {
    7
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct AiState {
    pub player: u8,
    /// The script running, to compile again when a saved game loads.
    pub script: String,
    #[serde(skip)]
    pub natives: Vec<Option<NativeFn>>,
    #[serde(skip)]
    pub native_names: Vec<String>,
    /// Threads started with StartThread, each run at once until it first sleeps, then
    /// asleep until the time given, for the AI update to keep.
    pub spawned: Vec<(f32, Thread)>,
    /// Each thread's object (`AItr`), by the thread's place.
    #[serde(default)]
    pub thread_objects: std::collections::BTreeMap<u32, ThreadObject>,
    /// The time the thread running woke at: its sleep's due time, which a sleep it
    /// begins then counts from (as an agent timer's next start is its due time, not the
    /// frame's).
    #[serde(default)]
    pub clock: f32,
    pub melee: bool,
    pub flags: HashMap<String, bool>,
    /// Harvest requests in priority order: (gold?, town, workers).
    pub harvest: Vec<(bool, i32, i32)>,
    /// The game times of its last two ClearHarvestAI calls, the earlier first: a worker
    /// made in the later's tick is not yet among those its requests take
    /// (`World::ai_assign_harvest`).
    #[serde(default)]
    pub harvest_passes: (f64, f64),
    pub attack: Captain,
    pub defense: Captain,
    pub assault: Vec<(Id, i32)>,
    pub hero_levels: Option<FuncId>,
    pub hero_context: (i32, i32),
    pub commands: VecDeque<(i32, i32)>,
    pub enemy_base: u32,
    pub stage: Option<(f32, f32)>,
    pub harvest_timer: f32,
    #[serde(default)]
    pub posts: Vec<crate::aiposts::GuardPost>,
    /// Transports carrying units for the captains, and where to (see aiferry).
    #[serde(default)]
    pub ferries: Vec<(u32, (f32, f32))>,
    /// The shop PurchaseZeppelin buys from (CCompAI +0x22c), and whether the attack
    /// captain is on its way there to buy.
    #[serde(default)]
    pub zep_shop: u32,
    #[serde(default)]
    pub zep_buying: bool,
    /// How many times a guard post is filled (SetReplacementCount; CCompAI +0x1d4).
    #[serde(default)]
    pub replacements: i32,
    /// The town's tree its last wood worker was sent to, of its eight (CCompAI +0x150,
    /// 7 as an AI starts, `FUN_6f9c7b20`; `World::ai_assign_harvest`).
    #[serde(default = "seven")]
    pub tree_next: usize,
    /// The enemy threatening the town (CCompAI +0x164; TownThreatened), whether an
    /// attack may be answered now (flag 2 of +0x2d0), and the 2 s check that reopens it.
    #[serde(default)]
    pub threat: u32,
    #[serde(default)]
    pub threat_open: bool,
    #[serde(default)]
    pub threat_timer: f32,
    /// The gold mine of the next expansion and until when that choice stands
    /// (FUN_6f9bb210 keeps it 10 s).
    #[serde(default)]
    pub expansion: Option<u32>,
    #[serde(default)]
    pub expansion_until: f32,
    /// The mega target (CCompAI +0x2c4) and the 10 s check that picks it.
    #[serde(default)]
    pub mega: u32,
    #[serde(default)]
    pub mega_timer: f32,
    /// Whether the assault group filled every request since InitAssault (the attack
    /// captain's flag 1).
    #[serde(default)]
    pub assault_full: bool,
    /// The player the attack captain is sent against (SuicidePlayer), and whether its
    /// structures count.
    #[serde(default)]
    pub attack_player: Option<(u8, bool)>,
    /// The target allied computers share (SetAllianceTarget; CCompAI +0x2a0).
    #[serde(default)]
    pub alliance_target: u32,
    /// The main town's center as ShiftTownSpot set it (FUN_6f9cbf00).
    #[serde(default)]
    pub town_shift: Option<(f32, f32)>,
    /// PauseCompAI's count (CCompAI +0x1d8): the AI stands still while above 0.
    #[serde(default)]
    pub paused: i32,
}

/// Distance within which a town hall and a gold mine belong to the same town.
const TOWN_MINE_RADIUS: f32 = 1500.0;

impl World {
    /// Places the hostile neutrals not yet in a camp (FUN_6f9b9230, FUN_6f9b7b30): each
    /// joins the camp whose first living member is nearest within
    /// CreepCampPathingCellDistance pathing cells (Misc) and has room for it (12), or
    /// starts its own.
    fn place_creeps(&mut self) {
        let cells = self.misc_f32("CreepCampPathingCellDistance", 26.0);
        let reach = cells * 32.0;
        let placed: crate::collections::HashSet<u32> = self.creep_camps.iter().flatten().copied().collect();
        let new: Vec<u32> = self.unit_order.iter().copied().filter(|h| !placed.contains(h)).filter(|&h| self.unit(h).is_some_and(|u| u.owner == PLAYER_NEUTRAL_AGGRESSIVE && !u.dead && !self.is_summoned(h))).collect();
        for h in new {
            let Some((x, y)) = self.unit(h).map(|u| (u.x, u.y)) else { continue };
            let mut best: Option<(usize, f32)> = None;
            for (i, camp) in self.creep_camps.iter().enumerate() {
                if camp.len() >= 12 {
                    continue;
                }
                let Some(first) = camp.iter().filter_map(|&c| self.unit(c)).find(|u| !u.dead) else { continue };
                let d = (first.x - x).hypot(first.y - y);
                if d < reach && best.is_none_or(|b| d < b.1) {
                    best = Some((i, d));
                }
            }
            match best {
                Some((i, _)) => self.creep_camps[i].push(h),
                None => self.creep_camps.push(vec![h]),
            }
        }
    }

    /// The hostile neutrals grouped into camps as place_creeps groups them, from
    /// scratch and without keeping them (for the minimap): each camp's center and the
    /// sum of its living creeps' levels.
    pub fn creep_camp_markers(&self) -> Vec<(f32, f32, i32)> {
        self.creep_camp_groups().iter().map(|c| self.creep_camp_marker(c)).collect()
    }

    /// The hostile neutrals grouped into camps (`creep_camp_markers`), by handle.
    pub fn creep_camp_groups(&self) -> Vec<Vec<u32>> {
        let reach = self.misc_f32("CreepCampPathingCellDistance", 26.0) * 32.0;
        let mut camps: Vec<Vec<u32>> = Vec::new();
        for &h in &self.unit_order {
            let Some(u) = self.unit(h).filter(|u| u.owner == PLAYER_NEUTRAL_AGGRESSIVE && !u.dead && !u.hidden && !self.is_summoned(h)) else { continue };
            let mut best: Option<(usize, f32)> = None;
            for (i, camp) in camps.iter().enumerate() {
                if camp.len() >= 12 {
                    continue;
                }
                let Some(first) = camp.first().and_then(|&c| self.unit(c)) else { continue };
                let d = (first.x - u.x).hypot(first.y - u.y);
                if d < reach && best.is_none_or(|b| d < b.1) {
                    best = Some((i, d));
                }
            }
            match best {
                Some((i, _)) => camps[i].push(h),
                None => camps.push(vec![h]),
            }
        }
        camps
    }

    /// A camp's center (its creeps' mean place) and the sum of their levels.
    pub fn creep_camp_marker(&self, camp: &[u32]) -> (f32, f32, i32) {
        let us: Vec<_> = camp.iter().filter_map(|&h| self.unit(h)).collect();
        let n = us.len().max(1) as f32;
        let (x, y) = us.iter().fold((0.0, 0.0), |a, u| (a.0 + u.x / n, a.1 + u.y / n));
        let level = us.iter().map(|u| self.objects.units.get(u.type_id).map_or(u.level, |o| if u.is_hero { u.level } else { o.int("level") })).sum();
        (x, y, level)
    }

    /// The length of the ground path from `from` to `to`; infinite when the path ends
    /// short of it (more than a cell and the unit's reach away).
    fn walk_length(&self, from: (f32, f32), to: (f32, f32), radius: f32) -> f32 {
        // Asked between cell centers, so a creep shifting within its cell asks the same.
        let (from, to) = match &self.pathing {
            Some(map) => (map.center(map.cell_of(from.0, from.1)), map.center(map.cell_of(to.0, to.1))),
            None => (from, to),
        };
        self.prof_time("walk_length", || self.ai_walk(0, from, to, radius, || self.walk_length_inner(from, to, radius)))
    }

    fn walk_length_inner(&self, from: (f32, f32), to: (f32, f32), radius: f32) -> f32 {
        let Some(map) = &self.pathing else { return (to.0 - from.0).hypot(to.1 - from.1) };
        // Measured between cell centers, so a creep shifting within its cell asks the
        // same question again.
        let (from, to) = (map.center(map.cell_of(from.0, from.1)), map.center(map.cell_of(to.0, to.1)));
        // What cannot be walked to at all is not searched for.
        if !map.reaches(from, to, radius, radius + 2.0 * crate::pathing::CELL) {
            return f32::INFINITY;
        }
        let mut at = from;
        let mut len = 0.0;
        for p in map.find_path_memo(from, to, radius, 200_000) {
            len += (p.0 - at.0).hypot(p.1 - at.1);
            at = p;
        }
        let left = (to.0 - at.0).hypot(to.1 - at.1);
        if left > radius + 2.0 * crate::pathing::CELL {
            return f32::INFINITY;
        }
        len + left
    }

    /// GetCreepCamp (FUN_6f9baa40): the nearest camp to the player's start whose
    /// strength (its creeps' levels, air units counted twice) lies within min..max and
    /// that has no air units unless they are allowed; a camp too strong (or with air
    /// units not allowed) rules out those more than 200 cells farther away.  Failing that, the
    /// nearest weaker camp.  Its first living creep.  A creep's strength is its level
    /// (FUN_6f685150; a Hero's plus one).
    pub(crate) fn creep_camp(&mut self, player: u8, min: i32, max: i32, flyers_ok: bool) -> u32 {
        self.place_creeps();
        // Walked from the attack captain (FUN_6f9baa40 is the captain's): amid its
        // units, else at its home.
        let (sx, sy) = self.attack_captain_position(player);
        let air = |w: &World, u: &Unit| w.objects.units.get(u.type_id).is_some_and(|o| o.text("movetp").eq_ignore_ascii_case("fly"));
        let mut limit = 999_999.0f32;
        let mut best: Option<(u32, f32)> = None;
        let mut weak: Option<(u32, f32)> = None;
        for camp in self.creep_camps.clone() {
            let living: Vec<&Unit> = camp.iter().filter_map(|&c| self.unit(c)).filter(|u| !u.dead).collect();
            let Some(first) = camp.iter().copied().find(|&c| self.unit(c).is_some_and(|u| !u.dead)) else { continue };
            // The length of the walk to the camp's first living creep, in pathing cells:
            // the search's costs, against which its 200 margin is reckoned (measured:
            // the original's Undead computer on TwistedMeadows takes the gnoll camp about
            // 100 cells off, a stronger camp about 92 off notwithstanding).
            let d = self.unit(first).map_or(f32::MAX, |u| self.walk_length((sx, sy), (u.x, u.y), u.collision) / crate::pathing::CELL);
            if d > limit {
                continue;
            }
            let strength: i32 = living.iter().map(|u| {
                let s = if u.is_hero { u.level + 1 } else { u.level };
                if air(self, u) { 2 * s } else { s }
            }).sum();
            let has_air = living.iter().any(|u| air(self, u));
            if max < strength || (!flyers_ok && has_air) {
                if d < limit - 200.0 {
                    limit = d + 200.0;
                }
                if best.is_some_and(|b| limit < b.1) {
                    best = None;
                }
                if weak.is_some_and(|b| limit < b.1) {
                    weak = None;
                }
            } else if strength < min {
                if weak.is_none_or(|b| d < b.1) {
                    weak = Some((first, d));
                }
            } else if best.is_none_or(|b| d < b.1) {
                best = Some((first, d));
            }
        }
        best.or(weak).map_or(0, |b| b.0)
    }

    /// Starts a computer player's AI script (StartMeleeAI / StartCampaignAI).
    /// Compiles an AI script; returns its machine and its natives' functions and names.
    pub(crate) fn compile_ai(&self, script: &str) -> Option<(Vm, Vec<Option<NativeFn>>, Vec<String>)> {
        let read = |n: &str| self.chain.read_string(n).ok();
        // Melee scripts are named without their folder ("orc.ai").
        let src = read(script).or_else(|| read(&format!("Scripts\\{script}")));
        let (Some(common_j), Some(common_ai), Some(src)) = (read("Scripts\\common.j"), read("Scripts\\common.ai"), src) else {
            log::warn!("AI script {script} not found");
            return None;
        };
        let module = match w3_jass::compile([("common.j", &*common_j), ("common.ai", &*common_ai), (script, &*src)]) {
            Ok(m) => m,
            Err(e) => {
                log::warn!("AI script {script}: {e}");
                return None;
            }
        };
        let vm = Vm::new(module);
        let mut table = crate::natives::table();
        for (k, v) in table_ai() {
            table.insert(k, v);
        }
        let natives = vm.module.natives.iter().map(|n| table.get(&*n.name).copied()).collect();
        let names = vm.module.natives.iter().map(|n| n.name.to_string()).collect();
        Some((vm, natives, names))
    }

    pub fn start_ai(&mut self, player: u8, script: &str, melee: bool, places: &std::rc::Rc<std::cell::RefCell<w3_jass::Places>>) {
        let Some((mut vm, natives, native_names)) = self.compile_ai(script) else { return };
        vm.share_places(places);
        let state = AiState {
            player,
            script: script.to_string(),
            natives,
            native_names,
            melee,
            attack: Captain { home: self.start_of(player), ..Default::default() },
            defense: Captain { home: self.start_of(player), ..Default::default() },
            // Three replacements until SetReplacementCount says otherwise (FUN_6f9c7b20
            // sets 3 as an AI starts; measured: Orc04's night elf computers, whose
            // scripts never set it, take an archer and a dryad off their posts to
            // defend and train both again at once, 275 gold, where ours trained none).
            replacements: 3,
            tree_next: 7,
            posts: self.guard_posts.remove(&player).unwrap_or_default(),
            ..Default::default()
        };
        self.ai.insert(player, state);
        // The AI's thread (`AItr`, FUN_6f9c8d10), its script's main run at once until it
        // first sleeps (traced: StartMeleeAI's own objects, the captains its main makes
        // among them, come before MeleeInitVictoryDefeat's).
        let thread_slot = self.tags.take(codes::class::AI_THREAD);
        self.ai_current = Some(player);
        let now = self.time;
        if let Some(st) = self.ai_state() {
            st.clock = now;
        }
        if let Err(e) = vm.init_globals(self) {
            log::warn!("AI {script} globals: {e}");
        }
        let main = vm.module.function("main");
        let mut aivm = AiVm { vm, sleepers: Vec::new() };
        if let Some(f) = main {
            let mut t = aivm.vm.new_thread(f, &[], true);
            let outcome = aivm.vm.run(self, &mut t);
            self.ai_thread_made(thread_slot, t.place);
            match outcome {
                Outcome::Sleeping(s) => {
                    let due = self.ai_thread_slept(t.place, s);
                    aivm.sleepers.push((due, t));
                }
                Outcome::Finished(_) => {}
                Outcome::Aborted(e) => log::warn!("AI thread for player {player} ended: {e} at {:?}", t.backtrace(&aivm.vm.module)),
            }
            let spawned = self.ai.get_mut(&player).map(|a| std::mem::take(&mut a.spawned)).unwrap_or_default();
            aivm.sleepers.extend(spawned);
        }
        self.ai_current = None;
        self.ai_vms.insert(player, aivm);
        log::info!("player {player} runs AI script {script}");
    }

    pub fn start_of(&self, player: u8) -> (f32, f32) {
        let s = self.players.get(player as usize).map_or(-1, |p| p.start_location);
        self.start_locations.get(s.max(0) as usize).map_or((0.0, 0.0), |l| (l.x, l.y))
    }

    /// Runs every computer player's due threads and engine-side AI.
    pub fn update_ai(&mut self, dt: f32) {
        let players: Vec<u8> = self.ai_vms.keys().copied().collect();
        for p in players {
            if self.ai.get(&p).is_some_and(|s| s.paused > 0) {
                continue;
            }
            // (Those due by the tick's last movement step; one due after it waits for the
            // next tick's steps: read, `peon_assignment`'s wake due at 1.1 giving its
            // orders in turn 12, not 11.)
            let tick = self.step_ticks.last().copied();
            let until = tick.map_or(self.time, |t| (t as f64 * 0.005) as f32);
            self.ai_run_threads(p, until, tick);
            let Some(mut aivm) = self.ai_vms.remove(&p) else { continue };
            self.ai_current = Some(p);
            self.ai_hero_skills(p, &mut aivm);
            self.ai_current = None;
            self.ai_vms.insert(p, aivm);
            self.ai_engine(p, dt);
            self.ai_captains_move(p);
            self.ai_ferries_update(p);
            self.ai_captain_spells(p);
            self.ai_threat_tick(p, dt);
            self.ai_mega_tick(p, dt);
            self.ai_attack_player_tick(p);
            self.ai_suicide_tick(p);
        }
    }

    /// Runs every computer player's threads due by `until` (a time of the main clock, as
    /// the movement steps reach it: an AI's sleep is a timer on the agent queue, which
    /// falls among the steps; traced, Forestwalk's undead computer's wake at 0.1 in its
    /// turn's first step, its acolytes walking in that turn's later steps).
    pub(crate) fn ai_threads_to(&mut self, until: f32, until_tick: Option<i64>) {
        let players: Vec<u8> = self.ai_vms.keys().copied().collect();
        for p in players {
            if self.ai.get(&p).is_some_and(|s| s.paused > 0) {
                continue;
            }
            self.ai_run_threads(p, until, until_tick);
        }
    }

    /// The main tick an AI thread due at `at` runs at: its dues count game time, the
    /// main tick `t` falling at `t` times 5 ms of it (read: Forestwalk's undead
    /// computer's threads run at the main ticks 17.098131, 18.097963, 19.097795, and
    /// 20.097628, 200 ticks apart; its peon_assignment, due 17.1, so ran before the
    /// turn's first step and a wanderer's draws, which the port's comparison of the due
    /// with the lagging main clock put after them).
    /// A thread runs at the first main tick whose game time, its milliseconds over
    /// 1000 in single precision, is strictly past its due.  Provisional, from the
    /// keepalives, not read in game.dll: its 1-second thread due 41.0999985, the time
    /// of tick 8220 to the bit, run at tick 8221 (the keepalives agree to turn 478,
    /// from 445).
    pub(crate) fn ai_tick_of(at: f32) -> i64 {
        let mut t = (at as f64 / 0.005).floor() as i64 - 1;
        while (t * 5) as f32 / 1000.0 <= at {
            t += 1;
        }
        t
    }

    /// Runs a computer player's threads due by `until` (game time; at the main tick
    /// `until_tick`), by due time.
    fn ai_run_threads(&mut self, p: u8, until: f32, until_tick: Option<i64>) {
        {
            let Some(mut aivm) = self.ai_vms.remove(&p) else { return };
            self.ai_current = Some(p);
            let now = until;
            // (Those due, by due time, the earlier asleep first at a tie.)
            let due: Vec<(f32, Thread)> = {
                let mut due = Vec::new();
                let mut i = 0;
                let limit = (now as f64 / 0.005).round() as i64;
                while i < aivm.sleepers.len() {
                    if Self::ai_tick_of(aivm.sleepers[i].0) <= limit {
                        due.push(aivm.sleepers.remove(i));
                    } else {
                        i += 1;
                    }
                }
                due.sort_by(|a, b| a.0.total_cmp(&b.0));
                due
            };
            for (at, mut t) in due {
                if let Some(st) = self.ai.get_mut(&p) {
                    st.clock = at;
                }
                match aivm.vm.run(self, &mut t) {
                    Outcome::Sleeping(s) => {
                        let due = self.ai_thread_slept(t.place, s);
                        aivm.sleepers.push((due, t));
                    }
                    Outcome::Finished(_) => {}
                    Outcome::Aborted(e) => log::warn!("AI thread for player {p} ended: {e} at {:?}", t.backtrace(&aivm.vm.module)),
                }
                let spawned = self.ai.get_mut(&p).map(|a| std::mem::take(&mut a.spawned)).unwrap_or_default();
                aivm.sleepers.extend(spawned);
                // A thread run at a main tick before the one asked for frees its orders'
                // objects as that tick ends, before the step at the later one (read:
                // Forestwalk's undead computer's harvest order in turn 172, its objects
                // freed before the path of a wanderer's walk ended in the step before).
                if until_tick.is_some_and(|u| Self::ai_tick_of(at) < u) {
                    self.tags.flush_issued();
                }
            }
            self.ai_current = None;
            self.ai_vms.insert(p, aivm);
        }
    }

    /// Spends AI heroes' skill points on what the script's SetHeroLevels callback picks
    /// (it reads GetHeroId and GetHeroLevelAI and returns an ability id).
    fn ai_hero_skills(&mut self, p: u8, aivm: &mut AiVm) {
        let Some(f) = self.ai.get(&p).and_then(|s| s.hero_levels) else { return };
        let heroes: Vec<u32> = self.ai_units(p).into_iter().filter(|&h| self.unit(h).is_some_and(|u| u.is_hero && u.skill_points > 0)).collect();
        for h in heroes {
            // Guard against a callback that picks something unlearnable.
            for _ in 0..4 {
                let Some(u) = self.unit(h) else { break };
                if u.skill_points <= 0 {
                    break;
                }
                let learned: i32 = u.abilities.iter().filter(|(a, _)| self.objects.abilities.get(*a).is_some_and(|o| o.int("hero") != 0)).map(|a| a.1).sum();
                let ctx = (id_to_int(u.type_id), learned + 1);
                if let Some(s) = self.ai.get_mut(&p) {
                    s.hero_context = ctx;
                }
                let mut t = aivm.vm.new_thread(f, &[], false);
                let Outcome::Finished(Value::Int(a)) = aivm.vm.run(self, &mut t) else { break };
                if !self.learn_skill(h, id_from_int(a)) {
                    break;
                }
            }
        }
    }

    /// A thread's object made (the current AI's), numbered in turn.
    fn ai_thread_made(&mut self, slot: u32, place: u32) {
        if let Some(st) = self.ai_state() {
            let number = st.thread_objects.len() as u32;
            st.thread_objects.insert(place, ThreadObject { slot, number, ..Default::default() });
        }
    }

    /// A thread of the current AI's asleep: its object's timer started anew from the
    /// AI's clock (traced: each `AItr`'s count is its last sleep's; read, Forestwalk's
    /// computer's main asleep at 0.1 for 100 due at 100.1).  Its due time.
    fn ai_thread_slept(&mut self, place: u32, s: f32) -> f32 {
        let n = self.tags.start_timer("ai thread sleep");
        let now = self.time;
        let clock = self.ai_state().map_or(now, |st| st.clock);
        let due = f32::from_bits(crate::efloat::add(clock.to_bits(), s.max(0.0).to_bits()));
        if let Some(o) = self.ai_state().and_then(|st| st.thread_objects.get_mut(&place)) {
            o.sleep = s;
            o.count = n;
            o.due = due;
        }
        due
    }

    fn ai_state(&mut self) -> Option<&mut AiState> {
        let p = self.ai_current?;
        self.ai.get_mut(&p)
    }

    fn ai_player(&self) -> u8 {
        self.ai_current.unwrap_or(0)
    }

    /// Living units of the AI player, optionally of one type.
    fn ai_units(&self, p: u8) -> Vec<u32> {
        self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| u.owner == p && !u.dead)).collect()
    }

    /// Town halls of a player in creation order; town 0 is the first.
    pub fn towns(&self, p: u8) -> Vec<(f32, f32, u32)> {
        let mut out: Vec<(f32, f32, u32)> = self
            .ai_units(p)
            .into_iter()
            .filter(|&h| self.unit(h).is_some_and(|u| self.is_town_hall(u)))
            .filter_map(|h| self.unit(h).map(|u| (u.x, u.y, h)))
            .collect();
        if out.is_empty() {
            let s = self.start_of(p);
            out.push((s.0, s.1, 0));
        }
        out
    }

    pub(crate) fn town_pos_pub(&self, p: u8, town: i32) -> (f32, f32) {
        self.town_pos(p, town)
    }

    pub(crate) fn mine_near_pub(&self, x: f32, y: f32) -> Option<u32> {
        self.mine_near(x, y)
    }

    fn town_pos(&self, p: u8, town: i32) -> (f32, f32) {
        let t = self.towns(p);
        let t = t.get(town.max(0) as usize).or(t.first()).copied().unwrap_or_default();
        (t.0, t.1)
    }

    fn mine_near(&self, x: f32, y: f32) -> Option<u32> {
        self.unit_order
            .iter()
            .copied()
            .filter(|&h| self.is_gold_mine(h) && self.unit(h).is_some_and(|m| !m.dead && !m.hidden))
            .filter_map(|h| self.unit(h).map(|m| ((m.x - x).hypot(m.y - y), h)))
            .filter(|(d, _)| *d < TOWN_MINE_RADIUS)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|x| x.1)
    }

    /// Units of a type the player has or is producing.
    pub fn unit_count(&self, p: u8, id: Id, done: bool, near: Option<(f32, f32)>) -> i32 {
        let mut n = 0;
        for h in self.ai_units(p) {
            let u = self.unit(h).unwrap();
            if let Some((x, y)) = near {
                if (u.x - x).hypot(u.y - y) > TOWN_MINE_RADIUS {
                    continue;
                }
            }
            // The type itself only: the original counts with flags 0x36 or 0x30 (no 8, its
            // DependencyOr equivalents, and 0x20, not the structures it upgrades to), and
            // common.ai adds Keeps, Berserkers, and the like itself (measured: our
            // TownCount(HEAD_HUNTER) read 6 for three Headhunters, each counted again as
            // a Berserker, so Human02's Orcs trained none).
            // (A structure upgrading counts as the type it was, and as one of its new type
            // in progress; provisional.)
            let (type_id, upgrading_to) = u.extra.upgrading.as_ref().map_or((u.type_id, None), |g| (g.from, Some(g.to)));
            if type_id == id && (!done || u.constructing.is_none() && !u.queue.contains(&type_id)) {
                n += 1;
            }
            if !done {
                n += u.queue.iter().filter(|q| **q == id).count() as i32;
                if upgrading_to == Some(id) {
                    n += 1;
                }
                // A hero being revived at an altar counts as being made, as units in
                // training do (without it, StartUnit held back the hero's whole cost
                // for the length of the revive, and an Undead computer built nothing
                // else for 36 seconds at its food cap).
                if u.revive.as_ref().is_some_and(|r| self.unit(r.0).is_some_and(|hero| hero.type_id == id)) {
                    n += 1;
                }
                // Workers on their way to build count as the structure.
                if matches!(u.action, Action::Build { id: b, .. } if b == id) {
                    n += 1;
                }
            }
        }
        n
    }

    /// Whether one of the player's workers is still on its way to begin a structure
    /// or summoning it, its build order not yet ended (FUN_6f9c9280: a unit in state 2,
    /// the unit's +0x194 that its orders' blocks set, `FUN_6f6927a0`): the AI then
    /// orders no other structure (measured: an Undead computer's Ziggurat is ordered
    /// only after its acolyte has begun the Crypt; read: the crypt's acolyte in state 2
    /// from 0.1 to its build's end at 2.98, no build tried between).
    pub(crate) fn ai_builder_en_route(&self, p: u8) -> bool {
        self.ai_units(p).into_iter().any(|h| self.unit(h).is_some_and(|u| !u.dead && (matches!(u.action, Action::Build { .. }) || u.extra.build_end.is_some())))
    }

    pub(crate) fn workers(&self, p: u8) -> Vec<u32> {
        self.ai_units(p).into_iter().filter(|&h| [codes::ability::HARVEST, codes::ability::HARVEST_LUMBER, codes::ability::ACOLYTE_HARVEST, codes::ability::WISP_HARVEST].iter().any(|c| self.ability_with_code(h, c).is_some())).collect()
    }

    /// A Hero type first (FUN_6f9caff0): an idle altar of the player revives a dead
    /// Hero of that type; failing that, owning one (dead or alive) is enough.
    fn ai_revive(&mut self, vm: &mut Vm, p: u8, id: Id) -> bool {
        if !(b'A'..=b'Z').contains(&id[0]) {
            return false;
        }
        let units = self.ai_units(p);
        for altar in units {
            if self.unit(altar).is_some_and(|a| a.revive.is_some() || !a.queue.is_empty()) {
                continue;
            }
            if let Some(hero) = self.revivable(altar).into_iter().find(|&h| self.unit(h).is_some_and(|u| u.type_id == id)) {
                let _ = self.start_revive(vm, altar, hero);
                return true;
            }
        }
        self.unit_order.iter().any(|&h| self.unit(h).is_some_and(|u| u.owner == p && u.is_hero && u.type_id == id))
    }

    /// Starts producing one unit, structure, or hero; returns whether it started.
    pub fn ai_produce(&mut self, p: u8, id: Id, town: i32) -> bool {
        let Some(o) = self.objects.units.get(id) else { return false };
        // Town hall tiers and other structure upgrades transform an existing structure.
        let id_s = crate::objects::id_str(id);
        let upgradable = self.ai_units(p).into_iter().find(|&h| {
            self.unit(h).is_some_and(|u| u.is_building && u.constructing.is_none() && u.extra.upgrading.is_none() && u.queue.is_empty())
                && self.unit(h).and_then(|u| self.objects.units.get(u.type_id)).is_some_and(|bo| bo.list("Upgrade").iter().any(|x| x.trim() == id_s))
        });
        if let Some(b) = upgradable {
            return self.upgrade_structure(b, id).is_ok();
        }
        if o.bool("isbldg") {
            if self.ai_builder_en_route(p) {
                return false;
            }
            let (g, l, _) = self.cost(id);
            let pl = &self.players[p as usize];
            if pl.get_state(player_state::RESOURCE_GOLD) < g || pl.get_state(player_state::RESOURCE_LUMBER) < l {
                return false;
            }
            // The newest worker that can build it (FUN_6f9cb230; measured: an Undead
            // computer's Crypt, Ziggurat, Altar, and second Ziggurat are each begun by
            // its newest acolyte).
            let id_s = crate::objects::id_str(id);
            let builders: Vec<u32> = self
                .workers(p)
                .into_iter()
                .rev()
                .filter(|&h| self.unit(h).and_then(|u| self.objects.units.get(u.type_id)).is_some_and(|wo| wo.list("Builds").iter().any(|b| b.trim() == id_s)))
                .filter(|&h| self.unit(h).is_some_and(|u| !matches!(u.action, Action::Build { .. } | Action::Construct { .. })))
                // Only a worker in some of its states builds (`FUN_6f9cb230`, the unit's
                // +0x194: 0, 5, 6, or 3 but for a peasant, 3 its building, above): not
                // one whose build order has yet to end (2).  An acolyte at its mine is in
                // 6 (read: each acolyte's harvest sets 0 then 6; Forestwalk's undead
                // computer's altar begun by the newest acolyte, at the mine, in turn 325);
                // a peasant walking to its mine in 5 (read: Twisted Meadows' human
                // computer's newest, sent to build in its AI's first pass).
                .filter(|&h| self.unit(h).is_some_and(|u| u.extra.build_end.is_none()))
                .collect();
            let Some(&b) = builders.first() else { return false };
            let Some((x, y)) = self.ai_build_site(p, id, town, b) else { return false };
            // A walker it orders stops where its walk has carried it by the thread's
            // time, its walk dropped for the build's (`World::stop_walker_at`; read:
            // Forestwalk's undead computer's ziggurat, ordered at 4.5 of an acolyte
            // walking to the mine, begun in turn 77).
            if let Some(c) = self.ai.get(&p).and_then(|s| self.clock_at_thread(s.clock)) {
                self.stop_walker_at(b, c);
            }
            self.leave_mine_pub(b);
            let mine = self.unit(b).and_then(|u| match u.action {
                Action::Harvest { target } if self.ability_with_code(target, codes::ability::BLIGHTED_GOLD_MINE).is_some() => Some(target),
                _ => None,
            });
            let ok = self.order_build(b, id, x, y).is_ok();
            if ok {
                self.ai_build_objects(b);
                // An acolyte taken from its haunted mine changes the mine's count then,
                // at the thread's tick (read: the altar's acolyte at 32.430, the mine
                // paying at 33.494 in turn 335).
                if let (Some(mine), Some(t)) = (mine, self.ai_tick_main(p)) {
                    self.mine_workers_changed(mine, t);
                }
            }
            return ok;
        }
        // Units and heroes train at the least busy structure that offers them.
        let id_s = crate::objects::id_str(id);
        let mut producers: Vec<u32> = self
            .ai_units(p)
            .into_iter()
            .filter(|&h| self.unit(h).is_some_and(|u| u.is_building && u.constructing.is_none()))
            .filter(|&h| self.unit(h).and_then(|u| self.objects.units.get(u.type_id)).is_some_and(|bo| bo.list("Trains").iter().any(|t| t.trim() == id_s)))
            .collect();
        producers.sort_by_key(|&h| self.unit(h).map_or(0, |u| u.queue.len()));
        let Some(&b) = producers.first() else { return false };
        if self.unit(b).is_some_and(|u| !u.queue.is_empty()) {
            return false;
        }
        // The order is given to an idle producer that lists the type, and that is the
        // answer, whether or not the order then goes through (FUN_6f9cb530).
        let _ = self.train_by(b, id, true);
        true
    }

    /// Engine-side behavior: entangling or haunting the mines.  (Workers are put to the
    /// harvest only within HarvestGold's and HarvestWood's calls: `FUN_6f9c7330` has
    /// no other caller.  Read: Forestwalk's undead computer's acolyte, idle after
    /// summoning its ziggurat at 2.95, is ordered to the mine in the script's call in
    /// turn 42, not a second after its last.)
    fn ai_engine(&mut self, p: u8, dt: f32) {
        let Some(st) = self.ai.get_mut(&p) else { return };
        st.harvest_timer -= dt;
        if st.harvest_timer > 0.0 {
            return;
        }
        st.harvest_timer = 1.0;
        self.ai_entangle(p);
    }

    /// Puts free workers to the harvest requests made since ClearHarvestAI, as each is
    /// made (FUN_6f9c7330 orders them within HarvestGold's call).
    pub(crate) fn ai_assign_harvest(&mut self, p: u8) {
        let Some(st) = self.ai.get_mut(&p) else { return };
        let requests = st.harvest.clone();
        let pass = st.harvest_passes.1;
        // Units at a guard post do not gather, nor those of a captain with somewhere to
        // go; without SetSlowChopping a captain's units standing at home are taken back
        // to gather and leave it (FUN_6f9c7700; measured: a melee computer's ghouls go
        // back to the trees between its waves).
        let slow = st.flags.get("slow_chopping").copied().unwrap_or(false);
        let busy_captain = |c: &Captain| slow || c.target != 0 || c.goal.is_some();
        let mut held: Vec<u32> = Vec::new();
        for c in [&st.attack, &st.defense] {
            if busy_captain(c) {
                held.extend(c.units.iter().copied());
            }
        }
        let in_captain: Vec<u32> = st.attack.units.iter().chain(st.defense.units.iter()).copied().collect();
        held.extend(self.guards(p));
        // (The AI's own list, its newest first: FUN_6f9c7700; traced, Forestwalk's undead
        // computer's first harvest order its newest acolyte's, which its build loop then
        // takes to build.)
        // (A unit joins that list as it is made, `FUN_6f9b9230` from `FUN_6f677870`, so
        // one made in the pass's tick, after it, is not yet among them: read, every unit
        // the pass's `FUN_6f9c7700` looks at, Twisted Meadows' human computer's at
        // 15.098467 its five first peasants, the one trained as turn 152 began not yet
        // listed (sent to wood in the pass at 16.2), and its night elf computer's wisp
        // trained at 14.1 taken for wood at 15.098467; one in a mine is passed over, its
        // +0x20's 1, as the human computer's newest peasant at 33.095 and taken at
        // 35.099.  Provisional: the port runs the pass after a turn's first trainings.)
        let joining = |w: &World, h: u32| w.unit(h).is_some_and(|u| u.extra.ai_harvesting && u.extra.made_at.is_some_and(|t| t >= pass));
        let workers: Vec<u32> = self.workers(p).into_iter().rev().filter(|h| !held.contains(h) && !joining(self, *h)).collect();
        // (A worker summoning a structure keeps its order until the summoning ends.)
        let busy = |w: &World, h: u32| w.unit(h).is_some_and(|u| matches!(u.action, Action::Build { .. } | Action::Construct { .. } | Action::Attack { .. } | Action::Move { .. }) || u.extra.build_end.is_some());
        // (A wisp its making sent to gold is the AI's to send again: read, Twisted Meadows'
        // night elf computer's five in its first pass.)
        // (One taken for wood and sent home with its gold first is at the wood for this
        // pass, not the gold: its AI unit's flag 2, which keeps it from the pass's other
        // requests, `FUN_6f9c7410` and `FUN_6f9c7700`.)
        let on_gold = |w: &World, h: u32| w.unit(h).is_some_and(|u| !u.extra.ai_harvesting && u.extra.ai_wood_pass != Some(pass) && (matches!(u.action, Action::Harvest { target } if w.is_gold_mine(target)) || (matches!(u.action, Action::ReturnResources) && u.carry_gold > 0)));
        // (A wisp its making sent to a tree likewise: read, the night elf computer's
        // five, each sent again in that pass, the one to wood to a tree anew.)
        let made_to_tree = |u: &crate::types::Unit| u.extra.ai_harvesting && u.extra.gold_run.as_ref().is_some_and(|r| r.kind == crate::goldrun::Kind::Wisp && r.lumber);
        let on_wood = |w: &World, h: u32| w.unit(h).is_some_and(|u| (!made_to_tree(u) && matches!(u.action, Action::Harvest { target } if !w.is_gold_mine(target))) || (matches!(u.action, Action::ReturnResources) && u.carry_lumber > 0) || u.extra.ai_wood_pass == Some(pass));
        // Each request in priority order takes workers that can do its work and are free,
        // those already at it first: an Undead's acolytes mine and its ghouls cut wood
        // (measured: the original's computer ghoul cuts wood from the start; ours, counted
        // against the gold request, stood idle for half a minute).
        let mut gold_town = 0;
        let (tx0, ty0) = self.town_pos(p, 0);
        let hall0 = self.unit_order.iter().copied().find(|&b| self.unit(b).is_some_and(|u| u.owner == p && u.is_building && !u.dead && (u.x - tx0).abs() < 1.0 && (u.y - ty0).abs() < 1.0));
        let wood_worker = workers.iter().copied().find(|&h| self.unit(h).is_some_and(|u| self.unit_class(u, "peon")));
        // Wood workers go to their town's trees, its eight cheapest to reach from its
        // hall (`World::ai_town_trees`), each the next of them in turn.
        let town_trees: Vec<Option<u32>> = if requests.iter().any(|r| !r.0 && r.2 > 0) {
            hall0.zip(wood_worker).map(|(hall, w)| {
                // (Kept while its eight live: those gone leave their places to be taken
                // again, `FUN_6f9c7a20`.)
                let kept: Vec<Option<(u32, u32)>> = self.ai_tree_cache.get(&hall).map(|t| t.iter().map(|&q| q.filter(|q| self.can_harvest(w, q.1))).collect()).unwrap_or_default();
                let places = if kept.len() == 8 && kept.iter().all(|q| q.is_some()) { kept } else { self.ai_town_trees(hall, w, &kept) };
                let trees = places.iter().map(|q| q.map(|q| q.1)).collect();
                self.ai_tree_cache.insert(hall, places);
                trees
            }).unwrap_or_default()
        } else {
            Vec::new()
        };
        let town_tree = town_trees.iter().flatten().next().copied();
        let tree_near = |w: &World, h: u32| {
            if let Some(t) = town_tree.filter(|&t| w.can_harvest(h, t)) {
                return Some(t);
            }
            w.destructable_order
                .iter()
                .copied()
                .filter(|&d| w.can_harvest(h, d))
                .filter_map(|d| w.widget_pos(d).map(|q| ((q.0 - tx0).hypot(q.1 - ty0), d)))
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|x| x.1)
        };
        for (gold, town, _) in &requests {
            if *gold {
                gold_town = *town;
            }
        }
        let (tx, ty) = self.town_pos(p, gold_town);
        let mine = self.mine_near(tx, ty);
        let free: Vec<u32> = workers.iter().copied().filter(|&h| !busy(self, h)).collect();
        let mut taken: Vec<u32> = Vec::new();
        let (mut to_gold, mut to_wood) = (Vec::new(), Vec::new());
        for (gold, _, n) in &requests {
            let can = |w: &World, h: u32| if *gold { mine.is_some_and(|m| w.can_harvest(h, m)) } else { tree_near(w, h).is_some() };
            let doing = |w: &World, h: u32| if *gold { on_gold(w, h) } else { on_wood(w, h) };
            // (A hidden one, as a worker in a gold mine, is not taken, nor counted unless
            // already at the work: `FUN_6f9c7700` passes over a unit with its flag 1 at
            // +0x20, which `FUN_6f688300` sets as the mine hides it, `FUN_6f5c74c0` and
            // `FUN_6f69c5c0`; read, Twisted Meadows' human computer's farm peasant, sent
            // to gold as its farm was done, in the mine at the pass at 55.2, no order.)
            let hidden = |w: &World, h: u32| w.unit(h).is_some_and(|u| u.hidden) && !doing(w, h);
            let mut pool: Vec<u32> = free.iter().copied().filter(|h| !taken.contains(h) && can(self, *h) && !hidden(self, *h) && !(*gold && self.unit(*h).is_some_and(|u| u.extra.ai_wood_pass == Some(pass)))).collect();
            pool.sort_by_key(|&h| !doing(self, h));
            for h in pool.into_iter().take((*n).max(0) as usize) {
                taken.push(h);
                if *gold { to_gold.push(h) } else { to_wood.push(h) }
            }
        }
        // Those taken from a captain leave it.
        if let Some(st) = self.ai.get_mut(&p) {
            for h in to_gold.iter().chain(to_wood.iter()).filter(|h| in_captain.contains(h)) {
                st.attack.units.retain(|u| u != h);
                st.defense.units.retain(|u| u != h);
            }
        }
        let harvest = crate::natives::basic::order_id("harvest");
        // A walker it orders stops where its walk has carried it by the thread's time
        // (`World::stop_walker_at`).
        let stop_at = self.ai.get(&p).and_then(|s| self.clock_at_thread(s.clock));
        if let Some(mine) = mine {
            for &h in &to_gold {
                if !on_gold(self, h) {
                    if let Some(c) = stop_at {
                        self.stop_walker_at(h, c);
                    }
                    self.ai_order_objects(h, mine);
                    self.ai_ordering = true;
                    self.order_unit(h, harvest, 0.0, 0.0, mine);
                    self.ai_ordering = false;
                }
            }
        }
        // (A peasant walking home with gold taken for wood is sent home again, as one
        // taken for gold is: its AI's look at it, `FUN_6f9c9470`, orders one carrying a
        // load home first, 0xd02b4 (`goldrun::RETURN_AI`); read by the keepalives:
        // Twisted Meadows' human computer's farm peasant in the pass at 57.2, the turns
        // after agreeing so and not with a wood order.)
        let home_with_gold = |w: &World, h: u32| w.ability_with_code(h, codes::ability::HARVEST).is_some() && w.unit(h).is_some_and(|u| u.carry_gold > 0 && u.extra.gold_run.as_ref().is_some_and(|r| r.kind == crate::goldrun::Kind::Return && matches!(r.phase, crate::goldrun::Phase::ToHall(_))));
        for &h in &to_wood {
            if !on_wood(self, h) {
                if let Some(m) = mine.filter(|_| home_with_gold(self, h)) {
                    if let Some(c) = stop_at {
                        self.stop_walker_at(h, c);
                    }
                    self.ai_ordering = true;
                    self.order_unit(h, harvest, 0.0, 0.0, m);
                    self.ai_ordering = false;
                    if let Some(u) = self.unit_mut(h) {
                        u.extra.ai_wood_pass = Some(pass);
                    }
                    continue;
                }
                // Each takes the town's next tree after the last one's (`FUN_6f9c6cf0`,
                // `FUN_6f9c70a0`: its AI's +0x150 counted on, 8 taken back to 0), the
                // nearest when it has none (read: Twisted Meadows' human computer's farm
                // peasant, the second sent so, at 60.1, at its tree in the original's
                // turn 637, past the first tree's time).
                let next = self.ai.get(&p).map_or(7, |s| s.tree_next);
                let turn = (1..=8).map(|i| (next + i) % 8).find(|&i| town_trees.get(i).is_some_and(|t| t.is_some()));
                if let (Some(i), Some(st)) = (turn, self.ai.get_mut(&p)) {
                    st.tree_next = i;
                }
                let tree = match turn {
                    Some(i) => town_trees[i],
                    None => tree_near(self, h),
                };
                log::debug!("wood worker {h}: the town's tree {turn:?}, {tree:?}, at {:.2}", self.time);
                if let Some(t) = tree {
                    if let Some(c) = stop_at {
                        self.stop_walker_at(h, c);
                    }
                    // (A wisp's order to a tree is its order to gold: `World::start_gold_run`.)
                    if self.ability_with_code(h, codes::ability::WISP_HARVEST).is_some() {
                        self.ai_ordering = true;
                        self.order_unit(h, harvest, 0.0, 0.0, t);
                        self.ai_ordering = false;
                        continue;
                    }
                    self.ai_wood_objects(p, h);
                    // The worker's own lumber order is the AI's order's last 17 (its run's,
                    // `World::start_gold_run`).
                    self.run_order_made = self.unit(h).filter(|u| u.extra.ai_order.len() == AI_WOOD.len()).map(|u| u.extra.ai_order[3..].to_vec());
                    self.order_unit(h, harvest, 0.0, 0.0, t);
                    self.run_order_made = None;
                }
            }
        }

    }

    /// The objects of a wood harvest order the AI gives (`AI_WOOD`): its `^clg` and its
    /// captain's `uref` go at once, the unit leaving its captain; with the tick's orders
    /// a stopped walk home's `+ord`, the new order's second, that walk's tree, the new
    /// order's third and first, its last `tskA` and the four tasks before it, then the
    /// walk's path and the captain's `^clp`; its path query's path and cluster at the next
    /// turn's end (read: Forestwalk's undead computer's ghoul at 1.1, its walk home
    /// given at 1.0).  Provisional: a unit not walking home frees
    /// the new order's alone.
    fn ai_wood_objects(&mut self, p: u8, h: u32) {
        let order: Vec<u32> = AI_WOOD.iter().map(|c| self.tags.take(c)).collect();
        self.tags.release(order[17]);
        let (uref, home) = self.unit_mut(h).map(|u| (u.extra.captain_uref.take(), std::mem::take(&mut u.extra.captain_order))).unwrap_or_default();
        if let Some(r) = uref {
            self.tags.release(r);
        }
        if let Some(st) = self.ai.get_mut(&p) {
            st.attack.units.retain(|&u| u != h);
            st.defense.units.retain(|&u| u != h);
        }
        let mut frees = Vec::new();
        if home.len() == 12 {
            frees.extend([home[0], order[1], home[6], home[5], home[4], home[3], home[2], home[1]]);
        } else {
            frees.push(order[1]);
        }
        // A peasant's harvest given up goes as the AI's gold orders let theirs go: its
        // part before its last target task after the first block, its path and
        // cluster as the turn ends (read: Twisted Meadows' human computer's oldest
        // peasant, sent to wood in its AI's first pass).
        let peon = self.ability_with_code(h, codes::ability::HARVEST).is_some();
        let old = self.unit(h).and_then(|u| u.extra.gold_run.as_ref()).filter(|r| peon && r.kind == crate::goldrun::Kind::Own && !r.entered && matches!(r.order.len(), 18 | 19)).map(|r| r.order.clone());
        if let Some(o) = &old {
            frees.extend((0..crate::goldrun::harvest_split(o.len())).rev().map(|k| o[k]));
            self.tags.later_now.extend([o[o.len() - 1], o[o.len() - 2]]);
        }
        frees.extend([2, 0, 16, 15, 14, 13, 12].map(|k| order[k]));
        if home.len() == 12 {
            frees.extend([home[8], home[7], home[11]]);
            // The captain's path query's path and cluster at the next turn's end, after
            // what it released (read: after the blight dispel's objects in turn 13).
            self.tags.next_turn_end.extend([home[10], home[9]]);
        }
        self.tags.issued.extend(frees);
        if let Some(u) = self.unit_mut(h) {
            u.extra.captain_walk = None;
            u.extra.captain_check = None;
            u.extra.ai_order = order;
            u.extra.coarse = None;
        }
    }

    /// The objects of a harvest order the AI gives (`AI_HARVEST`): for now an acolyte's
    /// on a haunted mine, as traced; others make none yet.  Its `^clg` goes at once; its
    /// wrapper (the `tskA`, the `task`, then the `+ord`) and the last `tskA` with the
    /// three tasks before it go with the tick's orders.
    fn ai_order_objects(&mut self, h: u32, mine: u32) {
        let acolyte = self.ability_with_code(h, codes::ability::ACOLYTE_HARVEST).is_some() && self.ability_with_code(mine, codes::ability::BLIGHTED_GOLD_MINE).is_some();
        if !acolyte {
            return;
        }
        let serial = self.tags.born;
        let order: Vec<u32> = AI_HARVEST.iter().map(|c| self.tags.take(c)).collect();
        self.tags.release(order[15]);
        for k in [1, 2, 0, 14, 13, 12, 11] {
            self.tags.issued.push(order[k]);
        }
        if let Some(u) = self.unit_mut(h) {
            u.extra.ai_order = order;
            u.extra.walk_serial = serial;
            u.extra.mover = None;
            u.extra.coarse = None;
        }
    }

    /// The objects of a build order the AI gives a worker (`AI_BUILD`, `FUN_6f9cb885`):
    /// its `^clg` goes at once and a last order is made; with the tick's orders go its
    /// first block, then what is left of the worker's harvest
    /// it stopped (its target tasks, last first, its tasks, its block, its target task),
    /// then the build's last block and the five before it, then the harvest's path and
    /// cluster (traced: Forestwalk's undead computer's crypt at its wake).
    fn ai_build_objects(&mut self, h: u32) {
        let old = self.unit(h).map(|u| u.extra.ai_order.clone()).unwrap_or_default();
        // Its walk is the newest, its serial taken before its objects (read: Twisted
        // Meadows' night elf computer's builder, sent at 0.1 after its four harvests,
        // the first walker in the step at 0.12).
        let serial = self.tags.born;
        let order: Vec<u32> = AI_BUILD.iter().map(|c| self.tags.take(c)).collect();
        self.tags.release(order[14]);
        // (The last order made takes the cluster goal's place in the order kept.)
        let last = self.tags.take(codes::class::ORDER);
        let mut frees = vec![order[1]];
        if old.len() == AI_HARVEST.len() {
            frees.extend([10, 9, 8, 7, 6, 5, 4, 3].map(|k| old[k]));
        }
        // A wisp on its way to its mine stops its gold run likewise: its eight from
        // `ordt`, the last first, and its path and cluster after (read: Twisted Meadows'
        // night elf computer's first wisp sent to build in its first pass).
        // (A computer's peasant likewise, its eleven: read, Twisted Meadows' human
        // computer's.)
        let peon = self.ability_with_code(h, codes::ability::HARVEST).is_some();
        // (Its setup's harvest too, a trained peasant's: read, the one trained at 15.1 sent
        // to build at 16.2, its eleven freed; and its walk home with gold, its eight: read,
        // the one sent to build its barracks at 18.2.)
        let run = self.unit(h).and_then(|u| u.extra.gold_run.as_ref()).filter(|r| (((r.kind == crate::goldrun::Kind::Wisp || (peon && r.kind == crate::goldrun::Kind::Own)) && !r.entered) || (peon && r.kind == crate::goldrun::Kind::Return)) && matches!(r.order.len(), 16 | 18 | 19)).map(|r| r.order.clone());
        if let Some(r) = &run {
            frees.extend((0..crate::goldrun::harvest_split(r.len())).rev().map(|k| r[k]));
        }
        // An acolyte at its mine has only its harvest's six from `ordt` left
        // (`World::acolyte_in_range`), freed the same way (read: Forestwalk's undead
        // computer's altar begun by an acolyte at the mine in turn 325).
        if old.len() == 6 {
            frees.extend(old.iter().rev().copied());
        }
        frees.extend([13, 12, 11, 10, 9, 8].map(|k| order[k]));
        if old.len() == AI_HARVEST.len() {
            frees.extend([17, 16].map(|k| old[k]));
        }
        // (Its path and cluster as the tick ends, after the turn's other orders: read,
        // after its Tree of Life's training's, before the paths of the harvests its AI
        // gave up, `World::start_gold_run`; from a thread run before the tick's steps, as
        // an ended walk's, in the next step: read, the human computer's barracks' peasant
        // walking home, given its order at 18.1, its path and cluster freed after a
        // wanderer's order given after and before an older walk's path in the step.)
        if let Some(r) = run {
            if self.ai_after_steps {
                self.tags.tick_end.extend([r.len() - 1, r.len() - 2].map(|k| r[k]));
            } else {
                let serial = self.unit(h).map_or(0, |u| u.extra.walk_serial);
                self.tags.walk_ended([r[r.len() - 1], r[r.len() - 2]], serial);
            }
            if let Some(u) = self.unit_mut(h) {
                u.extra.gold_run = None;
            }
        }
        self.tags.issued.extend(frees);
        if let Some(u) = self.unit_mut(h) {
            u.extra.ai_order = order;
            u.extra.ai_order[14] = last;
            u.extra.build_legacy = false;
            u.extra.walk_serial = serial;
            u.extra.mover = None;
            u.extra.coarse = None;
        }
    }

    /// The objects of a build order a player gives a worker: the AI's (`AI_BUILD`), its
    /// `^clg` gone at once, and in the next tick its first block and the build's last
    /// block and the five before it, but no last order made (traced: Mafarazzo TD's
    /// peasant sent by its player over LAN to build an Arrow Tower, then begun as an
    /// AI's peasant's).  They go by the main clock as the order was carried out, after
    /// the timers due as that tick begins, as an upgrade order's do
    /// (`World::upgrade_structure_by`; measured: the Town Hall ordered at turn 21 of
    /// the maft game, the leaderboard trigger's objects at 2.0 made before they went,
    /// its execution's slot the last freed as turn 22's keepalive was taken).  A night
    /// elf's wisp's so too (measured: the maft6 game's keepalives, which parted at its
    /// Tower of Vengence's order till its build order made these; what is left of them
    /// goes as an Ancient's consuming removes it, `natives::units::remove_with_tasks`).
    /// (Provisional: an orc's and an undead builder's keep none.)
    pub(crate) fn player_build_objects(&mut self, h: u32) {
        let race = self.unit(h).and_then(|u| self.objects.units.get(u.type_id)).map(|o| o.str("race").to_ascii_lowercase()).unwrap_or_default();
        if matches!(race.as_str(), "orc" | "undead") {
            return;
        }
        // Its walk is the newest, as an AI's (traced: maftr's peasant sent to build its
        // Arrow Tower at turn 325, its cluster newer than a creep's of turn 313, begun in
        // turn 349's third step before that creep's ended walk's path went).
        let serial = self.tags.born;
        let order: Vec<u32> = AI_BUILD.iter().map(|c| self.tags.take(c)).collect();
        self.tags.release(order[14]);
        let at = self.actions_clock();
        for k in [1, 13, 12, 11, 10, 9, 8] {
            self.tags.doom_at(at, order[k]);
        }
        let births: Vec<(u32, u32)> = order.iter().map(|&s| (s, self.tags.live.get(&s).map_or(0, |e| e.1))).collect();
        if let Some(u) = self.unit_mut(h) {
            if race == "nightelf" {
                u.extra.build_order = births;
            }
            u.extra.ai_order = order;
            u.extra.build_legacy = false;
            u.extra.walk_serial = serial;
            u.extra.mover = None;
            u.extra.coarse = None;
        }
    }

    /// The summoning workers whose orders end by `now` on the main clock (the unit's
    /// event 0xd019d): an AI's build order then makes a task and lets go its objects,
    /// at the turn's end in the order traced: its `tsk.`, three tasks from the last, a
    /// block, its `ord.`, the new task, and its last order (traced: Forestwalk's undead
    /// computer's crypt, the acolyte's order ending in turn 30).
    pub(crate) fn build_ends_to(&mut self, now: f64) {
        let hs: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).and_then(|u| u.extra.build_end).is_some_and(|t| t as f64 <= now)).collect();
        for h in hs {
            let Some(u) = self.unit_mut(h) else { continue };
            u.extra.build_end = None;
            let order = std::mem::take(&mut u.extra.ai_order);
            if order.len() != AI_BUILD.len() {
                continue;
            }
            let task = self.tags.take(codes::class::TASK);
            for s in [order[6], order[5], order[4], order[3], order[2], order[0], task, order[14]] {
                self.tags.doom(s);
            }
        }
    }

    /// A computer's peasant whose structure is done: its order to build ends and the
    /// order its AI queued behind the build runs (`+ord` 851974, the unit's
    /// `FUN_6f9bd6e0`): a task (0xd0194, `FUN_6f691f20`), then its AI's look at it
    /// (`FUN_6f9cd390`; for a harvester, `FUN_6f9c9470`), which sends one carrying
    /// nothing to its town's gold mine (`FUN_6f9cc360`: its harvest order on the mine,
    /// 0xd0032, given as a worker's own, `World::start_gold_run`).  With the step's
    /// orders go its order to build's objects (the last first, its order last), the
    /// task, and the `+ord`, then the harvest's (traced: Twisted Meadows' human
    /// computer's first farm, done in turn 527, its peasant at once to gold).
    /// (Not yet in the port: one carrying a load, ordered 0xd02b4 with the `+ord` again
    /// behind it; one its AI sent to wood since its last ClearHarvestAI, its flag 2 on
    /// the unit's AI record, to wood, `FUN_6f9c6cf0`; its own town's second mine.)
    pub(crate) fn ai_builder_done(&mut self, structure: u32) {
        let builders: Vec<u32> = self.unit_order.iter().copied().filter(|&b| self.unit(b).is_some_and(|u| !u.dead && u.extra.ai_next_order.is_some() && matches!(u.action, Action::Construct { target } if target == structure))).collect();
        for b in builders {
            let Some(u) = self.unit(b) else { continue };
            let carrying = u.carry_gold > 0 || u.carry_lumber > 0;
            let p = u.owner;
            if carrying || !self.ai.contains_key(&p) || self.ability_with_code(b, codes::ability::HARVEST).is_none() {
                continue;
            }
            // (Its town's mine, the first town's: provisional, the port keeping no town
            // for a unit.)
            let (tx, ty) = self.town_pos(p, 0);
            let Some(mine) = self.mine_near(tx, ty).filter(|&m| self.can_harvest(b, m)) else { continue };
            let Some(u) = self.unit_mut(b) else { continue };
            let next = u.extra.ai_next_order.take();
            let old = std::mem::take(&mut u.extra.ai_order);
            u.action = Action::Idle;
            u.building = 0;
            crate::sim::set_anim(u, "stand");
            let task = self.tags.take(codes::class::TASK);
            self.tags.issued.extend(old.iter().rev().copied());
            self.tags.issued.push(task);
            self.tags.issued.extend(next);
            self.order_unit(b, crate::natives::basic::order_id("harvest"), 0.0, 0.0, mine);
        }
    }

    /// A computer's tree that can entangle a gold mine (Aent) and covers none entangles
    /// the first plain mine in reach on its own: within Rng past both their sizes
    /// (CAbilityEntangle, FUN_6f543750 and FUN_6f56b510, run for a computer's units;
    /// measured: Orc04's night elf computers gain gold from their wisps within half a
    /// minute in the original, their trees 590 from the mines; ours, never entangling,
    /// gained none).
    fn ai_entangle(&mut self, p: u8) {
        let trees: Vec<(u32, Id, u32)> = self
            .unit_order
            .iter()
            .copied()
            .filter(|&h| self.unit(h).is_some_and(|u| u.owner == p && !u.dead && u.constructing.is_none() && u.extra.mine.is_none() && !u.extra.uprooted && matches!(u.action, Action::Idle)))
            .filter_map(|h| self.ability_with_code(h, codes::ability::ENTANGLE).map(|(a, l)| (h, a, l)))
            .collect();
        let order = crate::natives::basic::order_id("entangle");
        for (h, a, lvl) in trees {
            if self.pending_entangles.iter().any(|e| e.1 == h) {
                continue;
            }
            let Some((x, y, size)) = self.unit(h).map(|u| (u.x, u.y, u.collision)) else { continue };
            let reach = self.data(a, "Rng", lvl) + size;
            let mine = self.unit_order.iter().copied().find(|&m| {
                self.unit(m).is_some_and(|u| !u.dead && !u.hidden && (u.x - x).hypot(u.y - y) <= reach + u.collision) && self.ability_with_code(m, codes::ability::GOLD_MINE).is_some()
            });
            if let Some(m) = mine {
                self.order_unit(h, order, 0.0, 0.0, m);
            }
        }
    }

    /// Each moment the captains keep their units moving toward the goal (the
    /// captain's timer has period 0: FUN_6f9d2f90, FUN_6f9d7b00; measured: a
    /// computer's ghoul that has fled a creep camp goes back at it the moment it
    /// stops).
    fn ai_captains_move(&mut self, p: u8) {
        for which in 0..2 {
            let Some(st) = self.ai.get_mut(&p) else { return };
            let cap = if which == 0 { &mut st.attack } else { &mut st.defense };
            cap.units.retain(|_| true);
            let units = cap.units.clone();
            let goal = cap.goal;
            let home = cap.home;
            let mut target = cap.target;
            // A target that died (its handle may since name another unit) or that is
            // friendly is dropped.
            if target != 0 && self.unit(target).is_none_or(|t| t.dead || crate::natives::players::is_ally(self, p, t.owner)) {
                target = 0;
            }
            let units: Vec<u32> = units.into_iter().filter(|&h| self.unit(h).is_some_and(|u| !u.dead)).collect();
            // Its target gone, a captain takes up an enemy fighting one of its units
            // (FUN_6f9c40d0 reads the captain in combat while it has one; measured: a
            // computer's ghouls that kill the gnoll brute they were sent at go on to kill
            // the gnoll beside it, where ours left it fighting them).
            if target == 0 {
                target = self.captain_attacker(p, &units).unwrap_or(0);
            }
            if let Some(st) = self.ai.get_mut(&p) {
                let cap = if which == 0 { &mut st.attack } else { &mut st.defense };
                cap.units = units.clone();
                cap.target = target;
            }
            let attack = crate::natives::basic::order_id("attack");
            // Sent at a target or a goal, they go by AImove (measured: a computer's ghouls
            // on their way to a creep camp read AImove).
            let aimove = crate::natives::basic::order_id("AImove");
            for h in units {
                // Idle units, and gatherers the captain has taken, go.
                // So do those still gathering at home once there is somewhere to go.
                let gathering = |a: &Action| matches!(*a, Action::AttackMove { x, y } if (x, y) == home) && (target != 0 || goal.is_some());
                let idle = self.unit(h).is_some_and(|u| matches!(u.action, Action::Idle | Action::Harvest { .. } | Action::ReturnResources) || gathering(&u.action));
                if !idle || self.ai_ferrying(p, h) {
                    continue;
                }
                // Where it cannot walk, it boards a transport (FUN_6f607950).
                let dest = if target != 0 { self.unit(target).filter(|t| !t.dead).map(|t| (t.x, t.y)) } else { goal };
                if let Some(d) = dest {
                    if self.ai_needs_ferry(h, d) && self.ai_ferry(p, h, d) {
                        continue;
                    }
                }
                if target != 0 && self.unit(target).is_some_and(|t| !t.dead) {
                    self.order_unit(h, aimove, 0.0, 0.0, target);
                } else if let Some((x, y)) = goal {
                    if self.unit(h).is_some_and(|u| (u.x - x).hypot(u.y - y) > 300.0) {
                        self.order_unit(h, aimove, x, y, 0);
                    }
                } else if let Some((x, y)) = Some(home).filter(|&(x, y)| (x, y) != (0.0, 0.0)) {
                    // Without a goal the units gather at home (measured: the original's
                    // ghouls, taken into the attack group, leave the trees on attack
                    // orders).
                    if self.unit(h).is_some_and(|u| (u.x - x).hypot(u.y - y) > 300.0) {
                        self.order_unit(h, attack, x, y, 0);
                    }
                }
            }
        }
    }

    /// Each moment a captain at a target has its Heroes and summoned units weigh their
    /// spells at it (the captain's timer, period 0, FUN_6f9d7b00, to FUN_6f9d3bc0,
    /// FUN_6f9d6cc0, and FUN_6f9d35f0; measured: a computer's Dread Lord puts creeps of
    /// the camp its wave attacks to sleep, at 174, 208, and 215 seconds).
    fn ai_captain_spells(&mut self, p: u8) {
        for which in 0..2 {
            let Some(st) = self.ai.get(&p) else { return };
            let cap = if which == 0 { &st.attack } else { &st.defense };
            let (target, units) = (cap.target, cap.units.clone());
            if target == 0 || self.unit(target).is_none_or(|t| t.dead || crate::natives::players::is_ally(self, p, t.owner)) {
                continue;
            }
            for h in units {
                let casts = self.unit(h).is_some_and(|u| !u.dead && (u.is_hero || u.timed_life.is_some()));
                if casts {
                    self.spell_ai(h, target, h);
                }
            }
        }
    }

    /// The 2 s threat check (FUN_6f9ccbd0): attacks may be answered again, and the
    /// threat ends once the defense captain is no longer fighting.
    fn ai_threat_tick(&mut self, p: u8, dt: f32) {
        let Some(st) = self.ai.get_mut(&p) else { return };
        st.threat_timer -= dt;
        if st.threat_timer > 0.0 {
            return;
        }
        st.threat_timer = 2.0;
        st.threat_open = true;
        let (threat, units) = (st.threat, st.defense.units.clone());
        if threat != 0 {
            let fighting = units.iter().any(|&h| self.unit(h).is_some_and(|u| !u.dead && (u.swing.is_some() || matches!(u.action, Action::Attack { .. }))));
            let gone = self.unit(threat).is_none_or(|u| u.dead);
            if !fighting || gone {
                if let Some(st) = self.ai.get_mut(&p) {
                    st.threat = 0;
                    if st.defense.target == threat {
                        st.defense.target = 0;
                    }
                }
            }
        }
    }

    /// An enemy hurt a computer player's unit (the CallForHelp handler FUN_6f66e9e0
    /// and FUN_6f9cbfc0), when it is a structure, a worker, or a guard (other units
    /// look after themselves).  A structure's attack is major when its life is under
    /// 60%; a guard's when the attacker's side has more than 8 strength within 1200 of
    /// it (a Hero (level + 1) / 2 + 4, any other its level); a worker's never.
    /// The attacker becomes the threat (a Hero before any other), the defense captain
    /// goes at it, and on a major attack the attack captain too (when it has more
    /// than 2 units and there is no mega target).  Allies' computers that defend
    /// their allies (flag 0x200000) answer attacks on a player's structures.
    pub(crate) fn ai_town_attacked(&mut self, victim: u32, attacker: u32) {
        let Some(v) = self.unit(victim) else { return };
        let Some(a) = self.unit(attacker) else { return };
        let (owner, enemy) = (v.owner, a.owner);
        let structure = v.is_building;
        let low = v.life < v.max_life * 0.6;
        let peon = self.objects.units.get(v.type_id).is_some_and(|o| o.list("type").iter().any(|t| t.trim().eq_ignore_ascii_case("peon")));
        let respond = |w: &mut World, p: u8, major: Option<bool>| {
            if crate::natives::players::is_ally(w, p, enemy) {
                return;
            }
            let Some(st) = w.ai.get_mut(&p) else { return };
            if !st.threat_open {
                return;
            }
            st.threat_open = false;
            // An attacker no nearer the defense captain than the threat is already
            // answered (FUN_6f9c8fd0).
            let threat = st.threat;
            let units = st.defense.units.clone();
            let home = st.defense.home;
            let living: Vec<(f32, f32)> = units.iter().filter_map(|&h| w.unit(h)).filter(|u| !u.dead).map(|u| (u.x, u.y)).collect();
            let at = if living.is_empty() { home } else { (living.iter().map(|p| p.0).sum::<f32>() / living.len() as f32, living.iter().map(|p| p.1).sum::<f32>() / living.len() as f32) };
            let dist = |h: u32| w.unit(h).map_or(f32::MAX, |u| (u.x - at.0).hypot(u.y - at.1));
            if threat != 0 && w.unit(threat).is_some_and(|u| !u.dead) && dist(threat) <= dist(attacker) {
                return;
            }
            let major = major.unwrap_or_else(|| w.enemy_strength_near(attacker, enemy) > 8);
            let hero = |w: &World, h: u32| w.unit(h).is_some_and(|u| u.is_hero && u.extra.illusion.is_none());
            let threat = w.ai.get(&p).map_or(0, |s| s.threat);
            if threat == 0 || w.unit(threat).is_none_or(|u| u.dead) || hero(w, attacker) && !hero(w, threat) {
                if let Some(st) = w.ai.get_mut(&p) {
                    st.threat = attacker;
                }
            }
            let at = w.unit(attacker).map(|u| (u.x, u.y));
            let Some(st) = w.ai.get_mut(&p) else { return };
            st.defense.goal = at;
            st.defense.target = 0;
            st.defense.retreating = false;
            let mut sent = st.defense.units.clone();
            let attack_units = st.attack.units.clone();
            // FUN_6f9d02c0: the attack captain comes only when it can see the attacker
            // and one of its units can attack it.
            let reachable = w.unit_visible_to(attacker, p) && attack_units.iter().any(|&h| w.can_attack_unit(h, attacker));
            let mega = w.mega_target(p) != 0;
            let Some(st) = w.ai.get_mut(&p) else { return };
            if major && !mega && st.attack.units.len() > 2 && reachable {
                st.attack.goal = at;
                st.attack.target = 0;
                st.attack.retreating = false;
                sent.extend(st.attack.units.iter().copied());
            }
            // The captains move at once, every unit with them (FUN_6f9d44d0).
            let Some((x, y)) = at else { return };
            let order = crate::natives::basic::order_id("attack");
            for h in sent {
                // Units already fighting fight on.
                if w.unit(h).is_some_and(|u| !u.dead && u.swing.is_none() && !matches!(u.action, Action::Attack { .. })) && w.acquirable_target(h).is_none() {
                    w.order_unit(h, order, x, y, 0);
                }
            }
        };
        if self.ai.contains_key(&owner) {
            if !structure && !peon && !self.guards(owner).contains(&victim) {
                return;
            }
            let major = if structure { Some(low) } else if peon { Some(false) } else { None };
            respond(self, owner, major);
        } else if structure {
            let allies: Vec<u8> = self.ai.keys().copied().filter(|&p| p != owner && crate::natives::players::is_ally(self, p, owner) && self.ai.get(&p).is_some_and(|s| s.flags.get("defend_player").copied().unwrap_or(false))).collect();
            for p in allies {
                respond(self, p, Some(low));
            }
        }
    }

    /// The strength of `player`'s units within 1200 of `at` (LAB_6f9c5d30).
    fn enemy_strength_near(&self, at: u32, player: u8) -> i32 {
        let Some((x, y)) = self.unit(at).map(|u| (u.x, u.y)) else { return 0 };
        self.unit_order.iter().filter_map(|&h| self.unit(h)).filter(|u| u.owner == player && !u.dead && (u.x - x).hypot(u.y - y) <= 1200.0).map(|u| if u.is_hero { (u.level + 1) / 2 + 4 } else { u.level }).sum()
    }

    /// Whether a player's AI has SetSlowChopping on (every campaign AI turns it on).
    /// It holds a worker to 1 gold a trip, from the mine and at the hall, a haunted or
    /// entangled mine to 1 gold a payout, and a chop to a tenth of a point of a tree's
    /// life (FUN_6f9cc580, AI flag 0x40, read by FUN_6f4382c0, FUN_6f40b150,
    /// FUN_6f4efa20, and FUN_6f405110; measured: Undead04's high elf computer's mine
    /// gives a gold at each peasant's entry, and its gold gathered climbs 1 a trip).
    pub(crate) fn slow_chopping(&self, player: u8) -> bool {
        self.ai.get(&player).is_some_and(|s| s.flags.get("slow_chopping").copied().unwrap_or(false))
    }

    pub fn leave_mine_pub(&mut self, h: u32) {
        self.leave_mine(h);
    }

    fn captain(&mut self, attack: bool) -> Option<&mut Captain> {
        let st = self.ai_state()?;
        Some(if attack { &mut st.attack } else { &mut st.defense })
    }

    /// Adds units of a type to a captain until it has `qty` of them.
    /// Fills a captain to `qty` of a type (FUN_6f9c3550, FUN_6f9c32d0): units of the type
    /// not in the other captain, guards included, those at half life or more first; a
    /// guard taken leaves its post empty, for FillGuardPosts to fill again (measured:
    /// Human02's Orcs, taking a headhunter of their posts to defend, train another at
    /// once).
    fn fill_captain(&mut self, attack: bool, id: Id, qty: i32) -> bool {
        let p = self.ai_player();
        let have: Vec<u32> = self.captain(attack).map(|c| c.units.clone()).unwrap_or_default();
        let mut count = have.iter().filter(|&&h| self.unit(h).is_some_and(|u| u.type_id == id && !u.dead)).count() as i32;
        let others: Vec<u32> = self.captain(!attack).map(|c| c.units.clone()).unwrap_or_default();
        for healthy in [true, false] {
            for h in self.ai_units(p) {
                if count >= qty {
                    return true;
                }
                let taken = self.captain_units(attack).contains(&h);
                let Some(u) = self.unit(h) else { continue };
                if u.type_id != id || u.constructing.is_some() || have.contains(&h) || others.contains(&h) || taken {
                    continue;
                }
                if healthy && u.life < u.max_life * 0.5 {
                    continue;
                }
                // A gatherer carrying resources is not taken; the attack captain has it
                // take them home first, by the unnamed order 852660 (FUN_6f9c32d0;
                // measured: a computer's ghouls called to its first wave bring their
                // lumber back before they go).
                let gatherer = [codes::ability::HARVEST, codes::ability::HARVEST_LUMBER, codes::ability::ACOLYTE_HARVEST, codes::ability::WISP_HARVEST].iter().any(|c| self.ability_with_code(h, c).is_some());
                if gatherer && (u.carry_gold > 0 || u.carry_lumber > 0) {
                    if attack {
                        if let Some(u) = self.unit_mut(h).filter(|u| !matches!(u.action, Action::ReturnResources)) {
                            u.action = Action::ReturnResources;
                            u.harvest_source = 0;
                            u.path.clear();
                            u.order = Order { id: 852660, target_x: 0.0, target_y: 0.0, target: 0 };
                        }
                    }
                    continue;
                }
                if let Some(st) = self.ai.get_mut(&p) {
                    for g in st.posts.iter_mut().filter(|g| g.unit == h) {
                        g.unit = 0;
                    }
                }
                if let Some(c) = self.captain(attack) {
                    c.units.push(h);
                    c.peak = c.units.len();
                }
                // A gatherer taken stops gathering (FUN_6f9c32d0 has its harvest ability
                // let go), for the captain to move.
                if let Some(u) = self.unit_mut(h).filter(|u| matches!(u.action, Action::Harvest { .. } | Action::ReturnResources)) {
                    u.action = Action::Idle;
                    u.path.clear();
                }
                count += 1;
            }
        }
        count >= qty
    }

    /// An enemy attacking one of a captain's units, the nearest to it.
    fn captain_attacker(&self, p: u8, units: &[u32]) -> Option<u32> {
        let mut best: Option<(f32, u32)> = None;
        for &h in &self.unit_order {
            let Some(e) = self.unit(h).filter(|e| !e.dead && !crate::natives::players::is_ally(self, p, e.owner)) else { continue };
            let at = match e.action { Action::Attack { target } => target, _ => e.swing.as_ref().map_or(0, |s| s.target) };
            if at == 0 || !units.contains(&at) {
                continue;
            }
            let d = self.unit(at).map_or(f32::MAX, |v| (v.x - e.x).hypot(v.y - e.y));
            if best.is_none_or(|b| d < b.0) {
                best = Some((d, h));
            }
        }
        best.map(|b| b.1)
    }

    fn captain_units(&mut self, attack: bool) -> Vec<u32> {
        self.captain(attack).map(|c| c.units.clone()).unwrap_or_default()
    }

    fn enemy_town_hall(&self, p: u8) -> Option<u32> {
        let (sx, sy) = self.start_of(p);
        self.unit_order
            .iter()
            .copied()
            .filter_map(|h| self.unit(h).map(|u| (h, u)))
            .filter(|(_, u)| !u.dead && u.owner < PLAYER_NEUTRAL_AGGRESSIVE && !crate::natives::players::is_ally(self, p, u.owner))
            .filter(|(_, u)| self.is_town_hall(u))
            .map(|(h, u)| ((u.x - sx).hypot(u.y - sy), h))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|x| x.1)
    }
}

/// CaptainReadiness and CaptainReadinessHP (FUN_6f9d52c0 with 1): the attack
/// captain's units other than Heroes, their life against their maximum and 400 for each
/// unit lost since one last joined, as a percentage.
fn captain_readiness(w: &mut World) -> i32 {
    let units = w.captain_units(true);
    let peak = w.captain(true).map_or(0, |c| c.peak);
    let alive: Vec<&crate::types::Unit> = units.iter().filter_map(|&h| w.unit(h)).filter(|u| !u.dead).collect();
    let missing = peak as f32 - alive.len() as f32;
    let (life, max) = alive.iter().filter(|u| !u.is_hero).fold((0.0, missing * 400.0), |a, u| (a.0 + u.life, a.1 + u.max_life));
    if max > 0.0 { (life * 100.0 / max) as i32 } else { 0 }
}

fn captain_flag(attack: bool) -> bool {
    attack
}

fn upgrade_cost(w: &World, id: Id, gold: bool) -> i32 {
    let p = w.ai_player();
    let level = w.players[p as usize].tech_researched.get(&id).copied().unwrap_or(0);
    w.objects.upgrades.get(id).map_or(0, |o| {
        let (base, step) = if gold { ("goldbase", "goldmod") } else { ("lumberbase", "lumbermod") };
        o.int(base) + o.int(step) * level
    })
}

fn set_flag(w: &mut World, key: &'static str, v: bool) -> NativeResult {
    if let Some(s) = w.ai_state() {
        s.flags.insert(key.to_string(), v);
    }
    none()
}

pub fn table_ai() -> HashMap<&'static str, NativeFn> {
    let mut t: HashMap<&'static str, NativeFn> = HashMap::default();
    reg!(t,
        DebugS => |_, _, a| { log::trace!("AI: {}", a.s(0)); none() },
        DebugFI => |_, _, a| { log::trace!("AI: {} {}", a.s(0), a.i(1)); none() },
        DebugUnitID => |_, _, a| { log::trace!("AI: {} {}", a.s(0), crate::objects::id_str(id_from_int(a.i(1)))); none() },
        DisplayText => |_, _, a| { log::trace!("AI: {}", a.s(1)); none() },
        DisplayTextI => |_, _, a| { log::trace!("AI: {} {}", a.s(1), a.i(2)); none() },
        DisplayTextII => |_, _, a| { log::trace!("AI: {} {} {}", a.s(1), a.i(2), a.i(3)); none() },
        DisplayTextIII => |_, _, a| { log::trace!("AI: {} {} {} {}", a.s(1), a.i(2), a.i(3), a.i(4)); none() },
        DoAiScriptDebug => |_, _, _| boolean(false),
        DebugBreak => |_, _, _| none(),
        GetAiPlayer => |w, _, _| int(w.ai_player() as i32),
        GetHeroId => |w, _, _| int(w.ai_state().map_or(0, |s| s.hero_context.0)),
        GetHeroLevelAI => |w, _, _| int(w.ai_state().map_or(0, |s| s.hero_context.1)),
        GetUnitCount => |w, _, a| { let p = w.ai_player(); int(w.unit_count(p, id_from_int(a.i(0)), false, None)) },
        GetUnitCountDone => |w, _, a| { let p = w.ai_player(); int(w.unit_count(p, id_from_int(a.i(0)), true, None)) },
        GetPlayerUnitTypeCount => |w, _, a| {
            let Some(p) = w.player_of(a.h(0)) else { return int(0) };
            int(w.unit_count(p, id_from_int(a.i(1)), false, None))
        },
        GetTownUnitCount => |w, _, a| {
            let p = w.ai_player();
            let pos = w.town_pos(p, a.i(1));
            int(w.unit_count(p, id_from_int(a.i(0)), a.b(2), Some(pos)))
        },
        // A hero costs nothing while the AI's player holds a hero token (ai_GetUnitGoldCost).
        GetUnitGoldCost => |w, _, a| { let id = id_from_int(a.i(0)); int(if w.hero_token_pays(w.ai_player(), id) { 0 } else { w.objects.units.get(id).map_or(0, |o| o.int("goldcost")) }) },
        GetUnitWoodCost => |w, _, a| { let id = id_from_int(a.i(0)); int(if w.hero_token_pays(w.ai_player(), id) { 0 } else { w.objects.units.get(id).map_or(0, |o| o.int("lumbercost")) }) },
        GetUnitBuildTime => |w, _, a| { let id = id_from_int(a.i(0)); int(w.objects.units.get(id).map_or(0, |o| o.int("bldtm"))) },
        GetMinesOwned => |w, _, _| {
            let p = w.ai_player();
            let towns = w.towns(p);
            int(towns.iter().filter(|t| t.2 != 0 && w.mine_near(t.0, t.1).is_some()).count() as i32)
        },
        GetGoldOwned => |w, _, _| {
            let p = w.ai_player();
            let towns = w.towns(p);
            int(towns.iter().filter(|t| t.2 != 0).filter_map(|t| w.mine_near(t.0, t.1)).filter_map(|m| w.unit(m)).map(|m| m.resource).sum())
        },
        TownWithMine => |w, _, _| {
            let p = w.ai_player();
            let towns = w.towns(p);
            int(towns.iter().position(|t| t.2 != 0 && w.mine_near(t.0, t.1).is_some()).map_or(-1, |i| i as i32))
        },
        TownHasMine => |w, _, a| {
            let p = w.ai_player();
            let t = w.towns(p);
            boolean(t.get(a.i(0).max(0) as usize).is_some_and(|t| w.mine_near(t.0, t.1).is_some()))
        },
        TownHasHall => |w, _, a| {
            let p = w.ai_player();
            let t = w.towns(p);
            boolean(t.get(a.i(0).max(0) as usize).is_some_and(|t| t.2 != 0))
        },
        GetUpgradeLevel => |w, _, a| {
            let p = w.ai_player();
            int(w.players[p as usize].tech_researched.get(&id_from_int(a.i(0))).copied().unwrap_or(0))
        },
        GetUpgradeGoldCost => |w, _, a| int(upgrade_cost(w, id_from_int(a.i(0)), true)),
        GetUpgradeWoodCost => |w, _, a| int(upgrade_cost(w, id_from_int(a.i(0)), false)),
        GetNextExpansion => |w, _, _| {
            let p = w.ai_player();
            int(w.next_expansion(p).map_or(-1, |m| w.mine_index(m)))
        },
        GetMegaTarget => |w, _, _| {
            let p = w.ai_player();
            handle(w.mega_target(p))
        },
        GetBuilding => |w, _, a| {
            let Some(p) = w.player_of(a.h(0)) else { return none() };
            handle(w.unit_order.iter().copied().find(|&h| w.unit(h).is_some_and(|u| u.owner == p && u.is_building && !u.dead)).unwrap_or(0))
        },
        GetEnemyPower => |_, _, _| int(0),
        SetAllianceTarget => |w, _, a| {
            let p = w.ai_player();
            w.set_alliance_target(p, a.h(0));
            none()
        },
        GetAllianceTarget => |w, _, _| {
            let p = w.ai_player();
            let t = w.ai.get(&p).map_or(0, |s| s.alliance_target);
            handle(if w.unit(t).is_some_and(|u| !u.dead) { t } else { 0 })
        },
        SetProduce => |w, vm, a| {
            let p = w.ai_player();
            let id = id_from_int(a.i(1));
            let mut ok = true;
            for _ in 0..a.i(0).max(0) {
                if !w.ai_revive(vm, p, id) && !w.ai_produce(p, id, a.i(2)) {
                    ok = false;
                    break;
                }
            }
            boolean(ok)
        },
        Unsummon => |w, _, a| {
            let p = w.ai_player();
            w.ai_unsummon(p, a.h(0));
            none()
        },
        SetExpansion => |w, _, a| {
            let p = w.ai_player();
            boolean(w.set_expansion(p, a.h(0), id_from_int(a.i(1))))
        },
        SetUpgrade => |w, _, a| {
            let p = w.ai_player();
            let id = id_from_int(a.i(0));
            boolean(w.research(p, id))
        },
        SetHeroLevels => |w, _, a| { let f = a.code(0); if let Some(s) = w.ai_state() { s.hero_levels = f; } none() },
        SetNewHeroes => |w, _, a| set_flag(w, "new_heroes", a.b(0)),
        PurchaseZeppelin => |w, _, _| { let p = w.ai_player(); w.ai_purchase_zeppelin(p); none() },
        MergeUnits => |w, _, a| {
            let p = w.ai_player();
            boolean(w.merge_units(p, a.i(0), id_from_int(a.i(1)), id_from_int(a.i(2)), id_from_int(a.i(3))))
        },
        ConvertUnits => |w, _, a| {
            let p = w.ai_player();
            w.ai_convert(p, a.i(0), id_from_int(a.i(1)));
            boolean(false)
        },
        SetCampaignAI => |w, _, _| {
            if let Some(s) = w.ai_state() {
                s.melee = false;
            }
            let p = w.ai_player();
            w.post_campaign_units(p);
            none()
        },
        SetMeleeAI => |w, _, _| { if let Some(s) = w.ai_state() { s.melee = true; } none() },
        SetTargetHeroes => |w, _, a| set_flag(w, "target_heroes", a.b(0)),
        SetPeonsRepair => |w, _, a| set_flag(w, "peons_repair", a.b(0)),
        SetRandomPaths => |w, _, a| set_flag(w, "random_paths", a.b(0)),
        SetDefendPlayer => |w, _, a| set_flag(w, "defend_player", a.b(0)),
        SetHeroesFlee => |w, _, a| set_flag(w, "heroes_flee", a.b(0)),
        SetHeroesBuyItems => |w, _, a| set_flag(w, "heroes_buy_items", a.b(0)),
        SetWatchMegaTargets => |w, _, a| set_flag(w, "watch_mega_targets", a.b(0)),
        SetIgnoreInjured => |w, _, a| set_flag(w, "ignore_injured", a.b(0)),
        SetHeroesTakeItems => |w, _, a| set_flag(w, "heroes_take_items", a.b(0)),
        SetUnitsFlee => |w, _, a| set_flag(w, "units_flee", a.b(0)),
        SetGroupsFlee => |w, _, a| set_flag(w, "groups_flee", a.b(0)),
        SetSlowChopping => |w, _, a| set_flag(w, "slow_chopping", a.b(0)),
        SetCaptainChanges => |w, _, a| set_flag(w, "captain_changes", a.b(0)),
        SetSmartArtillery => |w, _, a| set_flag(w, "smart_artillery", a.b(0)),
        SetReplacementCount => |w, _, a| {
            if let Some(s) = w.ai_state() {
                s.replacements = a.i(0);
            }
            none()
        },
        GroupTimedLife => |w, _, a| set_flag(w, "group_timed_life", a.b(0)),
        RemoveInjuries => |w, _, _| {
            let p = w.ai_player();
            w.remove_injuries(p);
            none()
        },
        RemoveSiege => |w, _, _| {
            let p = w.ai_player();
            w.remove_siege(p);
            none()
        },
        InitAssault => |w, _, _| {
            if let Some(s) = w.ai_state() {
                s.assault.clear();
                s.assault_full = true;
            }
            none()
        },
        AddAssault => |w, _, a| {
            let id = id_from_int(a.i(1));
            if let Some(s) = w.ai_state() { s.assault.push((id, a.i(0))); }
            let full = w.fill_captain(captain_flag(true), id, a.i(0));
            if !full {
                if let Some(s) = w.ai_state() { s.assault_full = false; }
            }
            boolean(full)
        },
        AddDefenders => |w, _, a| {
            let id = id_from_int(a.i(1));
            boolean(w.fill_captain(false, id, a.i(0)))
        },
        GetCreepCamp => |w, _, a| {
            let p = w.ai_player();
            handle(w.creep_camp(p, a.i(0), a.i(1), a.b(2)))
        },
        StartGetEnemyBase => |w, _, _| {
            let p = w.ai_player();
            let e = w.enemy_town_hall(p).unwrap_or(0);
            if let Some(s) = w.ai_state() { s.enemy_base = e; }
            none()
        },
        WaitGetEnemyBase => |_, _, _| boolean(false),
        GetEnemyBase => |w, _, _| handle(w.ai_state().map_or(0, |s| s.enemy_base)),
        GetExpansionFoe => |w, _, _| {
            let p = w.ai_player();
            handle(w.expansion_foe(p).unwrap_or(0))
        },
        GetEnemyExpansion => |w, _, _| {
            let p = w.ai_player();
            handle(w.enemy_expansion(p))
        },
        GetExpansionX => |w, _, _| {
            let p = w.ai_player();
            int(w.next_expansion(p).and_then(|m| w.unit(m)).map_or(-1, |m| m.x as i32))
        },
        GetExpansionY => |w, _, _| {
            let p = w.ai_player();
            int(w.next_expansion(p).and_then(|m| w.unit(m)).map_or(-1, |m| m.y as i32))
        },
        GetExpansionPeon => |w, _, _| {
            let p = w.ai_player();
            handle(w.expansion_peon(p).unwrap_or(0))
        },
        SetStagePoint => |w, _, a| { let p = (a.r(0), a.r(1)); if let Some(s) = w.ai_state() { s.stage = Some(p); } none() },
        AttackMoveKill => |w, _, a| {
            let t = a.h(0);
            if let Some(s) = w.ai_state() { s.attack_player = None; }
            if let Some(c) = w.captain(true) { c.target = t; c.retreating = false; }
            none()
        },
        AttackMoveXY => |w, _, a| {
            let p = (a.i(0) as f32, a.i(1) as f32);
            if let Some(s) = w.ai_state() { s.attack_player = None; }
            if let Some(c) = w.captain(true) { c.goal = Some(p); c.target = 0; c.retreating = false; }
            none()
        },
        LoadZepWave => |w, _, a| { let p = w.ai_player(); w.ai_load_zep_wave(p, (a.i(0) as f32, a.i(1) as f32)); none() },
        SuicidePlayer => |w, _, a| {
            let p = w.ai_player();
            let Some(t) = w.player_of(a.h(0)) else { return boolean(false) };
            boolean(w.suicide_player(p, t, a.b(1), true))
        },
        SuicidePlayerUnits => |w, _, a| {
            let p = w.ai_player();
            let Some(t) = w.player_of(a.h(0)) else { return boolean(false) };
            boolean(w.suicide_player(p, t, a.b(1), false))
        },
        CaptainInCombat => |w, _, a| {
            let units = w.captain_units(a.b(0));
            let p = w.ai_player();
            let fighting = units.iter().any(|&h| w.unit(h).is_some_and(|u| u.swing.is_some() || matches!(u.action, Action::Attack { .. })));
            boolean(fighting || w.captain_attacker(p, &units).is_some())
        },
        IsTowered => |w, _, a| boolean(w.is_towered(a.h(0))),
        ClearHarvestAI => |w, _, _| {
            let now = w.time_exact;
            if let Some(s) = w.ai_state() {
                s.harvest.clear();
                s.harvest_passes = (s.harvest_passes.1, now);
            }
            none()
        },
        // Workers are put to the work at once (FUN_6f9c7330 orders them within the call),
        // so the engine takes the requests up on this tick.
        HarvestGold => |w, _, a| {
            let (t, n) = (a.i(0), a.i(1));
            if let Some(s) = w.ai_state() {
                s.harvest.push((true, t, n));
                s.harvest_timer = 0.0;
            }
            let p = w.ai_player();
            w.ai_assign_harvest(p);
            none()
        },
        // (Ordered at once, as HarvestGold's: read, Forestwalk's undead computer's ghoul
        // turned toward its tree by the 1.2-second save, `peon_assignment`'s wake at 1.1.)
        HarvestWood => |w, _, a| {
            let (t, n) = (a.i(0), a.i(1));
            if let Some(s) = w.ai_state() {
                s.harvest.push((false, t, n));
                s.harvest_timer = 0.0;
            }
            let p = w.ai_player();
            w.ai_assign_harvest(p);
            none()
        },
        StopGathering => |w, _, _| {
            if let Some(s) = w.ai_state() { s.harvest.clear(); }
            set_flag(w, "gathering", false)
        },
        AddGuardPost => |w, _, a| {
            let p = w.ai_player();
            w.add_guard_post(p, id_from_int(a.i(0)), a.r(1), a.r(2));
            none()
        },
        FillGuardPosts => |w, _, _| {
            let p = w.ai_player();
            w.fill_guard_posts(p);
            none()
        },
        ReturnGuardPosts => |w, _, _| {
            let p = w.ai_player();
            w.return_guard_posts(p);
            none()
        },
        CreateCaptains => |w, _, _| {
            // Each captain's objects (traced): itself, its position, two regions, its
            // path, four listeners.
            let made_at = (0..w.tags.clock_wraps).fold(w.tags.clock, |c, _| crate::efloat::add(c, crate::motion::WRAP));
            let objects: Vec<Vec<u32>> = (0..2)
                .map(|_| [codes::class::AI_CAPTAIN, codes::class::UNIT_POSITION, codes::class::PATHING_REGION, codes::class::PATHING_REGION, codes::class::PATH, codes::class::IN_RANGE_LISTENER, codes::class::IN_RANGE_LISTENER, codes::class::IN_RANGE_LISTENER, codes::class::IN_RANGE_LISTENER].iter().map(|c| w.tags.take(c)).collect())
                .collect();
            let p = w.ai_player();
            let (attack_home, home) = w.captain_homes(p);
            let attack_place = crate::natives::units::agent_place(w, attack_home.0, attack_home.1, CAPTAIN_COLLISION);
            let defense_place = crate::natives::units::agent_place(w, home.0, home.1, CAPTAIN_COLLISION);
            if let Some(s) = w.ai_state() {
                s.attack = Captain { home: attack_home, place: Some(attack_place), objects: objects[0].clone(), made_at, ..Default::default() };
                s.defense = Captain { home, place: Some(defense_place), objects: objects[1].clone(), made_at, ..Default::default() };
            }
            none()
        },
        SetCaptainHome => |w, _, a| {
            let home = (a.r(1), a.r(2));
            // ATTACK_CAPTAIN = 1, DEFENSE_CAPTAIN = 2, BOTH_CAPTAINS = 3 in common.ai.
            let which = a.i(0);
            if let Some(s) = w.ai_state() {
                if which & 1 != 0 { s.attack.home = home; }
                if which & 2 != 0 { s.defense.home = home; }
            }
            none()
        },
        ResetCaptainLocs => |w, _, _| {
            let p = w.ai_player();
            w.reset_captain_locs(p);
            none()
        },
        ShiftTownSpot => |w, _, a| {
            let p = (a.r(0), a.r(1));
            if let Some(s) = w.ai_state() { s.town_shift = Some(p); }
            none()
        },
        TeleportCaptain => |_, _, _| none(),
        ClearCaptainTargets => |w, _, _| { if let Some(c) = w.captain(true) { c.goal = None; c.target = 0; } none() },
        CaptainAttack => |w, _, a| {
            let p = (a.r(0), a.r(1));
            if let Some(c) = w.captain(true) { c.goal = Some(p); c.target = 0; c.retreating = false; }
            none()
        },
        CaptainVsUnits => |w, _, a| {
            let Some(e) = w.player_of(a.h(0)) else { return none() };
            let units = w.captain_units(true);
            let (cx, cy) = units.first().and_then(|&h| w.unit(h)).map_or((0.0, 0.0), |u| (u.x, u.y));
            let t = w.unit_order.iter().copied().filter_map(|h| w.unit(h).map(|u| (h, u)))
                .filter(|(_, u)| u.owner == e && !u.dead)
                .map(|(h, u)| ((u.x - cx).hypot(u.y - cy), h))
                .min_by(|a, b| a.0.total_cmp(&b.0)).map(|x| x.1).unwrap_or(0);
            if let Some(c) = w.captain(true) { c.target = t; }
            none()
        },
        CaptainVsPlayer => |w, _, a| {
            let Some(e) = w.player_of(a.h(0)) else { return none() };
            let t = w.unit_order.iter().copied().find(|&h| w.unit(h).is_some_and(|u| u.owner == e && !u.dead && u.is_building)).unwrap_or(0);
            if let Some(c) = w.captain(true) { c.target = t; }
            none()
        },
        CaptainGoHome => |w, _, _| {
            if let Some(s) = w.ai_state() { s.attack_player = None; }
            if let Some(c) = w.captain(true) { c.goal = Some(c.home); c.target = 0; c.retreating = true; }
            none()
        },
        CaptainIsHome => |w, _, _| {
            let units = w.captain_units(true);
            let home = w.captain(true).map_or((0.0, 0.0), |c| c.home);
            boolean(units.iter().all(|&h| w.unit(h).is_none_or(|u| (u.x - home.0).hypot(u.y - home.1) < 800.0)))
        },
        CaptainIsFull => |w, _, _| {
            let want = w.ai_state().map(|s| s.assault.clone()).unwrap_or_default();
            let units = w.captain_units(true);
            // Units below half their life, Heroes aside, don't count (FUN_6f9c4d20 for the
            // attack captain, DAT_6fcd53f8 0.5).
            boolean(want.iter().all(|(id, qty)| units.iter().filter(|&&h| w.unit(h).is_some_and(|u| u.type_id == *id && !u.dead && (u.is_hero || u.life >= 0.5 * u.max_life))).count() as i32 >= *qty))
        },
        CaptainIsEmpty => |w, _, _| { let u = w.captain_units(true); boolean(u.iter().all(|&h| w.unit(h).is_none_or(|u| u.dead))) },
        CaptainGroupSize => |w, _, _| { let u = w.captain_units(true); int(u.iter().filter(|&&h| w.unit(h).is_some_and(|u| !u.dead)).count() as i32) },
        CaptainReadiness => |w, _, _| int(captain_readiness(w)),
        CaptainReadinessHP => |w, _, _| int(captain_readiness(w)),
        CaptainReadinessMa => |w, _, _| {
            let u = w.captain_units(true);
            let (m, max) = u.iter().filter_map(|&h| w.unit(h)).fold((0.0, 0.0), |a, u| (a.0 + u.mana, a.1 + u.max_mana));
            int(if max > 0.0 { (m / max * 100.0) as i32 } else { 100 })
        },
        CaptainRetreating => |w, _, _| boolean(w.captain(true).is_some_and(|c| c.retreating)),
        CaptainAtGoal => |w, _, _| {
            let units = w.captain_units(true);
            let goal = w.captain(true).and_then(|c| c.goal);
            let Some((gx, gy)) = goal else { return boolean(true) };
            boolean(units.iter().filter_map(|&h| w.unit(h)).any(|u| (u.x - gx).hypot(u.y - gy) < 500.0))
        },
        CreepsOnMap => |w, _, _| boolean(w.unit_order.iter().any(|&h| w.unit(h).is_some_and(|u| u.owner == PLAYER_NEUTRAL_AGGRESSIVE && !u.dead))),
        SuicideUnit => |w, _, a| {
            let p = w.ai_player();
            if a.i(0) > 0 {
                w.suicide_units(p, a.i(0), id_from_int(a.i(1)), -1);
            }
            none()
        },
        SuicideUnitEx => |w, _, a| {
            let p = w.ai_player();
            if a.i(0) > 0 {
                w.suicide_units(p, a.i(0), id_from_int(a.i(1)), a.i(2));
            }
            none()
        },
        // A thread of its own (`AItr`, `FUN_6f919123`), run at once until it first
        // sleeps (traced, Forestwalk's undead computer at 0.1 seconds: the peons
        // thread's object, its acolytes' harvest orders, then the attack, set_vars, and
        // build loop threads' objects).
        StartThread => |w, vm, a| {
            if let Some(f) = a.code(0) {
                let slot = w.tags.take(codes::class::AI_THREAD);
                let mut t = vm.new_thread(f, &[], true);
                let outcome = vm.run(w, &mut t);
                w.ai_thread_made(slot, t.place);
                match outcome {
                    Outcome::Sleeping(s) => {
                        let due = w.ai_thread_slept(t.place, s);
                        if let Some(st) = w.ai_state() {
                            st.spawned.push((due, t));
                        }
                    }
                    Outcome::Finished(_) => {}
                    Outcome::Aborted(e) => log::warn!("AI thread ended: {e} at {:?}", t.backtrace(&vm.module)),
                }
            }
            none()
        },
        Sleep => |_, _, a| NativeResult::Sleep(a.r(0)),
        UnitAlive => |w, _, a| boolean(w.unit(a.h(0)).is_some_and(|u| !u.dead)),
        UnitInvis => |w, _, a| {
            let p = w.ai_player();
            boolean(w.ai_unit_invis(p, a.h(0)))
        },
        IgnoredUnits => |w, _, a| {
            let p = w.ai_player();
            int(w.ignored_units(p, id_from_int(a.i(0))))
        },
        TownThreatened => |w, _, _| {
            let p = w.ai_player();
            boolean(w.ai.get(&p).is_some_and(|s| s.threat != 0))
        },
        DisablePathing => |_, _, _| none(),
        SetAmphibious => |_, _, _| none(),
        CommandsWaiting => |w, _, _| int(w.ai_state().map_or(0, |s| s.commands.len() as i32)),
        GetLastCommand => |w, _, _| int(w.ai_state().and_then(|s| s.commands.back().map(|c| c.0)).unwrap_or(0)),
        GetLastData => |w, _, _| int(w.ai_state().and_then(|s| s.commands.back().map(|c| c.1)).unwrap_or(0)),
        PopLastCommand => |w, _, _| { if let Some(s) = w.ai_state() { s.commands.pop_back(); } none() },
        // ai_MeleeDifficulty (game.dll 0x6f9bcf70): MELEE_NEWBIE, MELEE_NORMAL, MELEE_INSANE.
        MeleeDifficulty => |w, _, _| int(match w.ai_difficulty.get(&w.ai_player()).copied().unwrap_or(1) {
            0 => 1,
            2 => 3,
            _ => 2,
        }),
    );
    let _ = (id_from_str, id_to_int, Value::Null);
    t
}
