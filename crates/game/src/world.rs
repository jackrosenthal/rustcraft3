//! Game state and the script host.

use crate::collections::{HashMap, HashSet};
use std::sync::Arc;

use w3_jass::{FuncId, Host, NativeResult, Outcome, Thread, Value, Vm};
use w3_mpq::Chain;

use crate::handles::Handles;
use crate::objects::ObjectDb;
use crate::types::*;
use crate::codes;

pub type NativeFn = fn(&mut World, &mut Vm, &[Value]) -> NativeResult;

/// Where a doodad animation applies.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum DoodadArea {
    Circle { x: f32, y: f32, radius: f32, nearest: bool },
    Rect { min_x: f32, min_y: f32, max_x: f32, max_y: f32 },
}

/// Messages for the presentation layer (renderer, audio, interface).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Request {
    /// A minimap ping at a point for a duration, in a color (red, green, blue) or the
    /// default (PingMinimap, PingMinimapEx).
    Ping { x: f32, y: f32, duration: f32, color: Option<[u8; 3]> },
    DisplayText { players: u32, x: f32, y: f32, text: String, duration: f32 },
    /// A player's minimap signal, for their allies to see.
    AllySignal { player: u8, x: f32, y: f32 },
    /// A player's chat line, to everyone (0), allies (1), observers (2), or a player (3
    /// on).
    Chat { player: u8, text: String, to: u8 },
    /// A line under a player's name in their color, as game.dll's own notices are
    /// (FUN_6f3735a0), for `duration` seconds.
    PlayerLine { player: u8, text: String, duration: f32 },
    /// Doodads of a type play an animation: those within a radius of a point (or only
    /// the nearest), or inside a rect (SetDoodadAnimation, SetDoodadAnimationRect).
    DoodadAnimation { id: crate::objects::Id, area: DoodadArea, anim: String, random: bool },
    ClearText { players: u32 },
    PlaySound(u32),
    StopSound { sound: u32, fade: bool },
    PlayMusic(String),
    /// A piece played once before returning to the music (PlayThematicMusic), its end
    /// (EndThematicMusic), resuming stopped music, and the script's music volume.
    PlayThematic(String),
    EndThematic,
    ResumeMusic,
    MusicVolume(f32),
    /// A sound label at a world position, heard where the local player can see.
    WorldSound { label: String, x: f32, y: f32, z: f32 },
    /// An interface sound label for some players.
    UiSound { players: u32, label: String },
    /// A hero gained a level where it can be seen: its Levelupcaster art.
    LevelUp { unit: u32 },
    /// An enemy damaged a unit (CUnit vf72 to FUN_6f375d70): the interface decides
    /// whether to warn (FUN_6f36ac70).
    Attacked { unit: u32 },
    /// Research, a structure, or a structure's upgrade finished at `unit`: the interface
    /// says "Completed: " and the name (an upgrade's at `level`), with `sound`
    /// (FUN_6f3777b0 from CAbilityQueue vf215 and CAbilityInProgress vf205).
    Completed { unit: u32, id: crate::objects::Id, level: u32, sound: String },
    /// A unit trained, or a hero revived or awakened: a ping in PingColor there for
    /// players who hear of it (FUN_6f3777b0 from CAbilityTrain vf209 and FUN_6f3f8350).
    UnitReady { unit: u32 },
    /// SetSoundPlayPosition: a playing sound moves to a point in it, in milliseconds.
    SoundOffset { sound: u32, ms: i32 },
    /// A sound's cone changed (SetSoundConeAngles, SetSoundConeOrientation).
    SoundCone(u32),
    /// SyncStored*: this computer's game cache value, to send to everyone.
    SyncCache { cache: String, mission: String, key: String, value: crate::replay::CacheValue },
    /// A player paused or resumed the game: PAUSE_GAME_NOTIFY (with the pauses left) or
    /// PAUSE_GAME_NOTIFY_NO_TIMEOUT, or RESUME_GAME_NOTIFY.
    PauseNotice { player: u8, on: bool, left: Option<i32> },
    /// SetMusicPlayPosition and SetThematicMusicPlayPosition.
    MusicOffset(i32),
    /// NewSoundEnvironment: the environment 3D sounds reverberate in.
    SoundEnvironment(String),
    /// SetCameraQuickPosition: a place for the space bar.
    QuickPosition { x: f32, y: f32 },
    /// A harvester left its mine low on gold (LowGoldAmount) or empty (FUN_6f4382c0).
    GoldMine { worker: u32, collapsed: bool },
    /// A unit's acknowledgment line (UnitAckSounds `<unitSound><kind>`).
    Ack { unit: u32, kind: &'static str },
    StopMusic(bool),
    SetCameraPosition { players: u32, x: f32, y: f32 },
    PanCamera { players: u32, x: f32, y: f32, z: Option<f32>, duration: f32 },
    SetCameraField { players: u32, field: i32, value: f32, duration: f32 },
    ResetCamera { players: u32, duration: f32 },
    CinematicMode(bool),
    /// ChangeLevel: the next map, and whether the score screen comes first.
    ChangeLevel { map: String, score: bool },
    Fade { players: u32, out: bool, duration: f32 },
    /// EndGame: whether the score screen follows.
    EndGame { score: bool },
    /// RestartGame: the map starts over.
    Restart,
    /// SaveGame and LoadGame: a saved game's name in the script's saved games folder
    /// (`World::saves_dir`).
    SaveGame(String),
    LoadGame(String),
    /// The custom campaign's profile file is written, as the original writes it at each
    /// change (FUN_6f249250 to FUN_6f247160).
    SaveCustomCampaign,
    /// UnitAddIndicator and AddIndicator: a widget's indicator in a color.
    Indicator { widget: u32, color: [u8; 4] },
    /// PlayCinematic: a movie.
    PlayMovie(String),
    /// ForceUIKey: the interface acts as if a hotkey were pressed; ForceUICancel as if
    /// the cancel key were.
    ForceUIKey(String),
    ForceUICancel,
    DisplayLoadDialog,
}

/// A Sentinel owl perched on a tree.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Sentinel {
    pub caster: u32,
    pub owner: u8,
    pub tree: u32,
    pub radius: f32,
    pub effect: u32,
}

/// A suspended trigger thread and the event context it resumes with.
/// How often sleeping threads are looked at, and when (the original's trigger sleeps
/// wake on a coarse timer queue).
pub const SLEEP_POLL: f32 = 0.1;
pub const SLEEP_POLL_PHASE: f32 = 0.075;
/// How much longer than its sleep a thread waits at least.
pub const SLEEP_SLACK: f32 = 0.05;

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Sleeper {
    /// When the thread may resume: the time it slept plus its sleep plus
    /// [`SLEEP_SLACK`]; it resumes at the first sleep poll past this.
    pub wake_at: f32,
    pub thread: Thread,
    pub ctx: EventCtx,
    /// The sound a TriggerWaitForSound waits on, or 0: it resumes too once that sound
    /// has stopped.
    pub sound: u32,
    /// Its trigger execution's object (`+tex`), kept while it sleeps (0 for a thread
    /// not a trigger's).
    #[serde(default)]
    pub execution: u32,
    /// Its sleep's length.
    #[serde(default)]
    pub sleep: f32,
    /// Its execution's timer to its waking: its count among the timers started.
    #[serde(default)]
    pub timer_count: u32,
    /// Its own wait is over (or it has none: TriggerSyncStart's): in a network game it
    /// goes on only as the network's word comes (`World::resume_execution`).
    #[serde(default)]
    pub held: bool,
}

/// A trigger execution's part in a network game (CTriggerExecution's +0x90 and +0x8c):
/// there its thread's sleep ends on every computer at once, at the first word that it
/// has.  Each computer times the sleep by its own clock (the execution's timer, +0x34, on
/// the queue the asynchronous idle tick moves by real time: CNetEventAsyncIdleTick
/// 0x40090094, `FUN_6f32d670` to `FUN_6f36ab40` and `FUN_6f04c0d0`; the port's sleep
/// clock instead); its end (the timer's event 0, CTriggerExecution vf3 `FUN_6f298c80`)
/// sends action 0x62, the execution and its count (`FUN_6f270430`), and the first 0x62
/// carried out with the count it has lets the thread go on and counts one more
/// (`FUN_6f299380`, from the command's handler at 0x6f26f360); the later ones, the count
/// gone by, do nothing.  TriggerSyncStart stops the thread without a timer and sends its
/// 0x62 at once, noting the users playing (state 4 of the script's run, `FUN_6f2975c0`,
/// `FUN_6f299c00`); each player's TriggerSyncReady sends 0x63 (`FUN_6f2711a0`) and
/// sleeps 0, and the 0x63s carried out take their senders off that list, the thread
/// going on once none is left (`FUN_6f299b80`, from the handler at 0x6f26fce0), its
/// count as it was.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Execution {
    /// Its object's birth (with its slot, its id in the actions).
    pub birth: u32,
    /// Its resumptions so far plus one (+0x90: 1 as it starts, `FUN_6f298250`).
    pub count: u32,
    /// The players whose TriggerSyncReady it waits on, by bit (+0x8c; none until a
    /// TriggerSyncStart: provisional, its constructor `FUN_6f295130` leaving it).
    pub waiting: u32,
}

/// A network game's save under way, as the original's net session keeps it: its
/// save command (0x06, handled by `FUN_6f26f450` after the turn's message and its
/// keepalive, `FUN_6f327040`) sets the session saving (`FUN_6f32c6a0`: state 5, +0x2dd
/// the saver, +0x2e0 8000) and pauses the interface's game (`FUN_6f3719c0` for player
/// 0xff, which pauses the trigger executions); the next 25 ms of turn time still runs
/// (state 5 ticks once, then 6, whose turn time passes without ticks: `FUN_6f32d670`);
/// each computer's 0x07 after its save marks its player done (`FUN_6f32c7b0`), and
/// once every player of the session is, or 8000 ms of turns have come
/// (`FUN_6f32e3f0`), the save is over (`FUN_6f328bd0`: state 4 again,
/// CNetEventSaveComplete).  Meanwhile the players' pauses, orders, and cancels (actions
/// 0x01, 0x10 to 0x15, 0x1d, 0x1e) are read and not carried out (`FUN_6f325e10`).
/// Provisional: the interface's part at the end (its handler of CNetEventSaveComplete
/// not read; the game goes on).
#[derive(Clone, Debug, Default)]
pub struct SaveWait {
    /// The turn time left before it ends anyway, in milliseconds.
    pub budget: u32,
    /// The save's own turn: its first 25 ms are still to run.
    pub first: bool,
    /// The players whose computers have said their save is done, with its result.
    pub done: Vec<(u8, u32)>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct World {
    #[serde(skip)]
    pub chain: Arc<Chain>,
    /// Models' sequence names, read once each (a save names units' animations by them).
    #[serde(skip)]
    pub sequence_names: std::sync::Mutex<HashMap<String, Arc<Vec<String>>>>,
    /// Sound labels' rows as a save reads them (`sound_label_row`), read once each.
    #[serde(skip)]
    pub sound_rows: std::sync::Mutex<HashMap<String, Option<(String, f32, f32)>>>,
    #[serde(skip)]
    pub objects: ObjectDb,
    pub handles: Handles<Obj>,
    /// The weather effects, by the weather system's own ids: a script's
    /// `weathereffect` is its place here, not a handle (`FUN_6f763300`, the first free
    /// place, so the first effect is 0; read: Forestwalk's test map's three, whose
    /// handles the original's save leaves out of its table).
    #[serde(default)]
    pub weathers: Vec<Option<crate::types::Weather>>,
    /// The map's path as the original names it, from the game's folder
    /// ("Maps\\Test\\bbq.w3x"; `World::set_map_path`).
    #[serde(default)]
    pub map_path: String,
    /// The original engine's tags given so far (`tags`).
    pub tags: crate::tags::Tags,
    pub players: Vec<Player>,
    pub start_locations: Vec<StartLocation>,
    pub events: Vec<u32>,
    #[serde(skip)]
    pub natives: Vec<Option<NativeFn>>,
    #[serde(skip)]
    pub native_names: Vec<String>,
    warned: HashSet<u32>,
    /// Game time in seconds.
    pub time: f32,
    /// The clock sleeping threads and script sounds keep: game time, and real time
    /// while a game played alone is paused by PauseGame.
    #[serde(default)]
    pub sleep_time: f32,
    /// time and sleep_time as counted.
    #[serde(default)]
    pub time_exact: f64,
    /// The tick under way's length.
    #[serde(default)]
    pub tick_dt: f32,
    #[serde(default)]
    pub sleep_exact: f64,
    pub ctx: EventCtx,
    pub enum_ctx: EnumCtx,
    pub sleepers: Vec<Sleeper>,
    /// The sound the native just called waits on (TriggerWaitForSound), for the sleeper
    /// it makes.
    #[serde(skip)]
    pub sound_wait: u32,
    /// The trigger execution whose thread runs (its `+tex`), for a sleep to keep.
    #[serde(skip)]
    pub running_execution: u32,
    /// The trigger executions alive, by their objects' slots, with their part in a
    /// network game.
    #[serde(default)]
    pub executions: std::collections::BTreeMap<u32, Execution>,
    /// Turns have come from a network game's host (`World::net_turn`): in a network game,
    /// a replay of one, or the tags example's, a trigger's sleep ends by the network's word
    /// (`World::net_sleeps`).
    #[serde(default)]
    pub net_turns: bool,
    /// What this computer's game sends for its player as the script runs (a trigger's
    /// resumption, a TriggerSyncReady), which `Game` sends in a network game.
    #[serde(skip)]
    pub net_out: Vec<crate::replay::Command>,
    /// TriggerSyncStart has just stopped the running thread (its run's state 4).
    #[serde(skip)]
    pub sync_start: bool,
    #[serde(skip)]
    pub handle_sweep_timer: f32,
    /// Threads started by natives (TriggerExecute, ExecuteFunc) that must run once the
    /// current native returns.
    pub pending: Vec<(Thread, EventCtx)>,
    #[serde(skip)]
    pub requests: Vec<Request>,
    pub map_name: String,
    pub map_description: String,
    pub player_count: i32,
    pub team_count: i32,
    pub placement: i32,
    pub game_type_selected: i32,
    pub game_types_supported: i32,
    pub map_flags: i32,
    /// The w3i's editor version: a map saved by an editor before 6000 gives its heroes
    /// their inventories whatever their ability lists say.
    #[serde(default)]
    pub editor_version: u32,
    /// Each player takes the start location of its own number (a map loaded
    /// directly, as the original's -loadfile does).
    #[serde(default)]
    pub fixed_starts: bool,
    pub game_speed: i32,
    pub difficulty: i32,
    pub camera_bounds: [f32; 8],
    pub camera_margins: [f32; 4],
    pub map_bounds: Rect,
    /// The playable area: the map less war3map.w3i's camera bounds complements.
    #[serde(default)]
    pub playable: Rect,
    pub time_of_day: f32,
    /// Whether the engine has it as day (`guard::time_of_day_moved`).
    #[serde(default)]
    pub daytime: bool,
    /// Whether a trigger run now lets its execution go at the tick's end (with the
    /// orders' objects) rather than as the next turn starts.
    #[serde(skip)]
    pub exec_at_tick_end: bool,
    /// KillUnit's killing under way (its tasks its own, `World::death_begun`).
    #[serde(skip)]
    pub script_kill: bool,
    /// While a structure is begun at a movement step: that step's main and agent clocks
    /// (seconds since the game began), the moment its making counts from
    /// (`World::build_step_arrive`).
    #[serde(skip)]
    pub making_clock: Option<(f64, f64)>,
    /// A harvest order's objects already made (an AI's wood order's, the worker's own
    /// lumber order's 17 after the AI's three), for the run it starts
    /// (`World::start_gold_run`).
    #[serde(skip)]
    pub run_order_made: Option<Vec<u32>>,
    /// The order a run starts with was to harvest the nearest (`autoharvestlumber`,
    /// `World::start_gold_run`).
    #[serde(skip)]
    pub run_auto: bool,
    /// The run starts as a computer's wisp is made, on its tree (`World::ai_setup_tree`):
    /// its AI's own harvest's objects, made with the wisp's.
    #[serde(skip)]
    pub run_setup: bool,
    /// Covering mines whose first payout pair waits for the step's end
    /// (`World::wisp_enter`).
    #[serde(default)]
    pub pending_pairs: Vec<u32>,
    /// Paying by the tick's last main tick, after its steps (`World::last_tick_payouts`).
    #[serde(skip)]
    pub paying_last: bool,
    /// The game's first tick is over (`World::tick`).
    #[serde(default)]
    pub first_tick_done: bool,
    /// An AI is giving the order under way (`World::start_gold_run`).
    #[serde(skip)]
    pub ai_ordering: bool,
    /// Each town hall's eight places for its AI's wood workers' trees (each a cost and
    /// tree, or none), as `World::ai_town_trees` judged them (CCompAI +0xac and +0x110).
    #[serde(skip)]
    pub ai_tree_cache: std::collections::HashMap<u32, Vec<Option<(u32, u32)>>>,
    /// The computers' threads run after the tick's movement steps (`World::update_ai`).
    #[serde(skip)]
    pub ai_after_steps: bool,
    /// The main clock in seconds since the game began (across its settings back) when
    /// the time of day last moved on.
    #[serde(default)]
    pub time_of_day_clock: f64,
    /// The time of day as counted (`time_of_day_to`).
    #[serde(default)]
    pub time_of_day_exact: f64,
    pub time_of_day_scale: f32,
    /// The time of day as last set (SetFloatGameState), and the main clock's bits then:
    /// the game's continuous real keeps these (`+gam`'s `` `rel `` 2).
    #[serde(default)]
    pub time_of_day_set: (f32, u32),
    /// The time of day's monitor and listener (`` `rcm ``, `` `rtl ``, made after main),
    /// which its real links (provisional: whether setting it later remakes them).
    #[serde(default)]
    pub time_of_day_listeners: [Option<u32>; 2],
    /// SuspendTimeOfDay: the day's clock stands still.
    #[serde(default)]
    pub time_of_day_suspended: bool,
    /// The game has begun (its script's main has run): the time of day's monitor and
    /// listener are made when it is not suspended (`World::make_time_of_day_listeners`).
    #[serde(default)]
    pub time_of_day_ready: bool,
    /// The cheat flags (see `cheats::flag`).
    #[serde(default)]
    pub cheat_flags: u32,
    /// A game over the network (no cheats, no saving).
    #[serde(default)]
    pub network: bool,
    /// A script's SaveGame has saved this session (the game's flag at +0x3e4, set as
    /// it saves; a new game's start, `FUN_6f1e05a0`, and a load clear it).
    #[serde(skip)]
    pub script_saved: bool,
    /// How many of the engine's 30 ms movement steps fall in this tick (multiples of 30
    /// ms of game time after its start, up to and with its end: 4, 3, 3 in successive
    /// 100 ms turns; `FUN_6f15aa80`).
    #[serde(skip)]
    pub steps: u32,
    /// Optional motion history for presenting a precomputed network turn. Neither
    /// affects the simulation nor belongs in a saved game.
    #[serde(skip)]
    pub capture_render_motion: bool,
    #[serde(skip)]
    pub render_walks: HashMap<u32, Vec<(i64, u32, crate::motion::Mover)>>,
    #[serde(skip)]
    pub render_missiles: HashMap<u32, crate::sim::Missile>,
    /// The engine's main clock (its single's bits) at a 0.005s tick: the tick and its
    /// clock, the sum of 0.005s so far by the engine's addition (`motion::TICK`).
    #[serde(default)]
    pub main_clock: (i64, u32),
    /// The times the main clock has been set back (`motion::WRAP`) by `main_clock`'s
    /// tick.
    #[serde(default)]
    pub main_wraps: u32,
    /// The times the clocks kept (the agent queue's dues, the walkers' placings) have
    /// been set back: their base.
    #[serde(default)]
    pub clock_wraps: u32,
    /// This tick's: the times set back by each of its main ticks and each of its steps;
    /// the first of its steps after the clocks are set back (its step count when after
    /// all), and the main clock then before it was (`motion::WRAP` past it).
    #[serde(skip)]
    pub tick_wraps: Vec<u32>,
    #[serde(skip)]
    pub step_wraps: Vec<u32>,
    #[serde(skip)]
    pub wrap_step: Option<(usize, u32)>,
    /// The agent queue's time for the next movement step: the sum of 0.03s a step by
    /// the engine's addition (`motion::STEP`).
    #[serde(default)]
    pub agent_step: u32,
    /// The main clock at the last step before this tick's.
    #[serde(default)]
    pub last_step_clock: u32,
    /// The tick's movement steps are done (its logic after them runs).
    #[serde(skip)]
    pub after_steps: bool,
    /// The detectors' looks of this turn yet to be taken among its steps, each with its
    /// due (seconds since the game began) and its in-range object's birth, or none when
    /// they wait for the turn's end (`World::plan_detection_looks`).
    #[serde(skip)]
    pub looks_due: Option<Vec<(f64, u32, u32)>>,
    /// The looks of the last turn its agent queue had not reached as it ended, taken
    /// with the next turn's (`World::plan_detection_looks`).
    #[serde(skip)]
    pub looks_carried: Vec<(f64, u32, u32)>,
    /// The aura scans this tick takes (`World::plan_aura_scans`): the bearer, the half
    /// second of its clock, and the step it comes before (the tick's step count for its
    /// end).
    #[serde(skip)]
    pub aura_plan: Vec<(u32, u32, usize)>,
    /// The detectors' looks of this tick where aura bearers share their queue, not yet
    /// taken (`World::plan_aura_scans`), each with its in-range object's birth.
    #[serde(skip)]
    pub aura_looks: Option<Vec<(u32, u32)>>,
    /// The main clock a missile landing now lands at (`World::missiles_land`).
    #[serde(skip)]
    pub landing_clock: Option<f64>,
    /// The main clock of this tick's first damage point sending a missile, which the
    /// steps' timed frees wait for (`World::first_missile_point`).
    #[serde(skip)]
    pub steps_free_until: Option<f64>,
    /// The main clock scripts read walkers' places by, while it is known
    /// (`World::place_now`): the turn's first main tick's as its timers go off.
    #[serde(skip)]
    pub script_clock: Option<u32>,
    /// Movement steps since the game began, and the first of this tick's (the engine's
    /// step count at DAT_6fd53a48 + 0x538 counts on from 1024).
    #[serde(default)]
    pub steps_total: u64,
    #[serde(skip)]
    pub step_index: u64,
    /// The players' search budgets (`crate::budget`).
    #[serde(default)]
    pub budgets: crate::budget::Budgets,
    /// The net module's sum of the messages handled (`keepalive`).
    #[serde(default)]
    pub net_sum: u32,
    /// The game time in whole milliseconds, each tick's added (the keepalive's `t`).
    #[serde(default)]
    pub game_ms: u32,
    /// The keepalive's data modules, by index, as the game's data loaded
    /// (`datahash::modules`).
    #[serde(default)]
    pub keepalive_modules: std::collections::BTreeMap<u8, u32>,
    /// Each player's selection as the original keeps it in step (`crate::selection`).
    #[serde(default)]
    pub sync_selections: Vec<crate::selection::SyncSelection>,
    #[serde(skip)]
    pub step_base: u32,
    /// This tick's steps' main clocks (which they move units by) and agent times (by
    /// which events on the agent queue fall among them).
    #[serde(skip)]
    pub step_clocks: Vec<u32>,
    #[serde(skip)]
    pub step_agent: Vec<u32>,
    /// The units of a group walk being ordered, as they take it (`crate::groupwalk`).
    #[serde(skip)]
    pub group_walk_members: Option<Vec<u32>>,
    /// The clusters walking to a point.
    #[serde(default)]
    pub group_walks: Vec<crate::groupwalk::GroupWalk>,
    /// This tick's steps' main ticks.
    #[serde(skip)]
    pub step_ticks: Vec<i64>,
    /// This tick's main ticks: the first, and the clock at each through the one after
    /// the last.
    #[serde(skip)]
    pub tick_clocks: (i64, Vec<u32>),
    /// The steps walks take now: a tick's first before its logic, the rest after.
    #[serde(skip)]
    pub step_range: (usize, usize),
    /// Listeners on mana falling in this tick: the main tick, the time from its start,
    /// the unit, the listener's slot (`World::plan_mana_listeners`).
    #[serde(skip)]
    pub mana_due: Vec<(i64, f32, u32, u32)>,
    /// Wanderers' orders due among this tick's steps after its first: the step each
    /// comes before, its due time on the agent queue, the unit (`World::update_wander`).
    #[serde(skip)]
    pub wander_due: Vec<(usize, u32, u32)>,
    /// While a player's action gives orders (`Command::SelectionOrder`).
    #[serde(skip)]
    pub ordering_player: bool,
    /// CreateBlightedGoldmine is making the gold mine it hides.
    #[serde(skip)]
    pub hidden_mine: bool,
    /// The fog settings iseedeadpeople put aside.
    #[serde(default)]
    pub cheat_fog: Option<(bool, bool)>,
    /// The volume groups (SOUND_VOLUMEGROUP_*): each ramps over a second from one level
    /// to another, from a time (VolumeGroupSetVolume, FUN_6f35aa60).
    #[serde(default = "full_volume")]
    pub volume_groups: [(f32, f32, f32); 8],
    pub day_night_models: (String, String),
    pub fog_enabled: bool,
    pub fog_mask_enabled: bool,
    #[serde(skip)]
    pub terrain_heights: Option<TerrainHeights>,
    pub global_variables_changed: HashMap<String, f32>,
    /// Units\\MiscData.txt merged with Units\\MiscGame.txt: gameplay constants.
    #[serde(skip)]
    pub misc: w3_formats::profile::Profile,
    pub rng: crate::rng::Rng,
    /// The 45 generators beside `rng` (the original's CRandData), and the seed the game
    /// starts both from (the setup's).
    pub rand_data: crate::rng::RandData,
    pub seed: u32,
    /// `TRIGSTR_n` strings from war3map.wts.
    #[serde(skip)]
    pub trigger_strings: HashMap<u32, String>,
    /// Localized interface strings (FDF StringList entries).
    #[serde(skip)]
    pub strings: HashMap<String, String>,
    pub local_player: u8,
    /// VERSION_REIGN_OF_CHAOS (0) or VERSION_FROZEN_THRONE (1).
    pub version: i32,
    /// Live units in creation order, the order enumerations visit them.
    pub unit_order: Vec<u32>,
    pub selection: HashMap<u8, Vec<u32>>,
    /// Counts script changes to the selection, so the interface can follow them.
    pub selection_serial: u32,
    /// Whether the player may select at all, with a drag, and see what is under the
    /// cursor (EnableSelect, EnableDragSelect, and EnablePreSelect's second argument:
    /// CGameUI +0x2a0, +0x290, +0x29c, `FUN_6f36c2b0`).
    #[serde(default = "selection_allowed")]
    pub select_allowed: (bool, bool, bool),
    /// Whether a drag shows its box (EnableDragSelect's second argument: CGameUI
    /// +0x294, without which CPreselectUI leaves the box's lines unset).
    #[serde(default = "yes")]
    pub drag_box: bool,
    /// The leaderboard each player is shown (PlayerSetLeaderboard).
    pub player_leaderboards: HashMap<u8, u32>,
    /// MultiboardSuppressDisplay.
    pub multiboard_suppressed: bool,
    /// Map tileset letter (war3map.w3e).
    pub tileset: u8,
    /// CripplePlayer: players who see each player's units.
    pub crippled: HashMap<u8, u16>,
    /// RemovePlayer: each removed player's PLAYER_GAME_RESULT.
    pub player_results: HashMap<u8, i32>,
    pub restart_disabled: bool,
    /// The saved game this game was loaded from (GetSaveBasicFilename).
    pub load_game_name: String,
    /// Whether the regions were made again from an original's save as it loaded, so
    /// that a cell's regions are taken oldest first (`World::step_regions`).
    #[serde(default)]
    pub regions_reloaded: bool,
    /// While an artillery's splash strikes: a unit it kills bursts (`World::attack_impact`).
    #[serde(skip)]
    pub artillery_strike: bool,
    pub reserved_hero_buttons: i32,
    pub alt_minimap_icon: Option<String>,
    /// The ally color mode (option 0x38, Alt-A): 0 player colors, 1 ally colors on the
    /// minimap, 2 on the minimap and in the world (FUN_6f36abf0).
    pub ally_color_filter: i32,
    /// ForceCampaignSelectScreen: after the game, the campaign screen lists the
    /// campaigns rather than the missions.
    pub force_campaign_select: bool,
    /// SetCreepCampFilterState (option 0x39): the minimap shows creep camps.
    #[serde(default = "yes")]
    pub creep_camp_filter: bool,
    /// EnableMinimapFilterButtons: the ally color and creep camp buttons usable.
    #[serde(default = "yes2")]
    pub minimap_filter_buttons: (bool, bool),
    /// Places stacked sounds are heard from (RegisterStackedSound).
    #[serde(default)]
    pub stacked_sounds: Vec<crate::types::StackedSound>,
    /// The engine's own text tags for the local player alone (gathered gold, bounty),
    /// kept apart from the handles every player shares, as the original keeps text tags
    /// in a pool of their own: one player's tags must not move another's handle ids.
    #[serde(default)]
    pub local_text_tags: Vec<crate::types::TextTag>,
    /// The players' teams came from a setup screen.
    #[serde(default)]
    pub lobby_teams: bool,
    /// Communism mode: the human players' gold and lumber are pools (`communism`), and
    /// what the pools last stood at.
    #[serde(default)]
    pub communism: bool,
    #[serde(default)]
    pub resource_pools: Option<[i32; 2]>,
    /// SetResourceDensity and SetCreatureDensity (MAP_DENSITY_*).
    #[serde(default = "light2")]
    pub densities: (i32, i32),
    /// SetIntegerGameState's divine intervention and disconnected states.
    #[serde(default)]
    pub integer_states: [i32; 2],
    /// CopySaveGame's copies this game (at most sixteen).
    #[serde(default)]
    pub save_copies: i32,
    /// A network game paused by a player, and the pauses each has taken (three each,
    /// none counted for observers).
    #[serde(default)]
    pub net_paused: Option<u8>,
    #[serde(default)]
    pub pauses_used: [u8; 16],
    /// A network game's save under way (`SaveWait`), and the saves each player has
    /// made in this session of the game (`FUN_6f32d010`); neither is saved, being the
    /// net session's.
    #[serde(skip)]
    pub net_save: Option<SaveWait>,
    #[serde(skip)]
    pub saves_made: [u8; 16],
    /// The turns' time not yet run, under 25 ms after each turn (the net session's
    /// +0x284, `Game::advance`); the net session's, so not saved.
    #[serde(skip)]
    pub turn_left: u32,
    /// A pause has begun whose first tick is still to run (`Game::advance`).
    #[serde(skip)]
    pub pause_first: bool,
    /// The save's event data (`` `gsed ``, its tag and birth) while a network game's save
    /// is made: made as the triggers are told of it, before the save is written, and let
    /// go by its 0.0001 s timer, before the next keepalive.
    #[serde(skip)]
    pub save_event: Option<(u32, u32)>,
    /// PauseGame: the script has paused the game (FUN_6f3719c0).
    #[serde(default)]
    pub script_paused: bool,
    /// DoNotSaveReplay: this game keeps no replay.
    #[serde(default)]
    pub no_replay: bool,
    /// Formation groups and their members, and the next group's number.
    #[serde(default)]
    pub formations: HashMap<u32, Vec<u32>>,
    #[serde(default)]
    pub next_formation: u32,
    /// EnableWorldFogBoundary.
    pub fog_boundary: bool,
    /// Attackers shown to their victims' owners for a moment (fog.rs).
    #[serde(default)]
    pub fog_flashes: Vec<crate::fog::FogFlash>,
    /// Attackers' fogged-attack reveals as the original's objects (`+fgt`,
    /// `World::splash_revealed`): the attacker, its slot, and its end on the main clock.
    #[serde(default)]
    pub fog_reveals: Vec<(u32, u32, f64)>,
    /// PlayModelCinematic.
    pub model_cinematic: Option<String>,
    /// Running terrain deformations (deform.rs).
    pub deformations: Vec<crate::deform::Deformation>,
    /// The deformations' clock in milliseconds and the generator Random ones draw from.
    #[serde(default)]
    pub deform_clock: i64,
    #[serde(default)]
    pub deform_rng: u32,
    /// Changes in corner heights permanent deformations left, by corner index.
    #[serde(default)]
    pub deform_baked: HashMap<u32, f32>,
    /// Each corner's change in height from all deformations, and a count bumped when it
    /// changes, for the renderer.
    #[serde(default)]
    pub deform_offsets: HashMap<u32, f32>,
    #[serde(default)]
    pub deform_generation: u64,
    /// SetWaterDeforms: whether deformations move the water too.
    #[serde(default)]
    pub water_deforms: bool,
    /// Entangle Gold Mine casts finishing: time, caster, and mine.
    pub pending_entangles: Vec<(f32, u32, u32)>,
    /// Infernals landing: time, caster, ability, level, point, and the Infernal.
    #[serde(default)]
    pub pending_infernos: Vec<(f32, u32, crate::objects::Id, u32, f32, f32, u32)>,
    /// Mirror Images landing: time, caster, ability, and level.
    #[serde(default)]
    pub pending_mirrors: Vec<(f32, u32, crate::objects::Id, u32)>,
    /// How far sight has gone from day's to night's: 0 by day, 1 by night, between for
    /// three seconds after the change.
    #[serde(default)]
    pub night_sight: f32,
    /// Impaled units: when the wave reaches each, and then when it lands.
    #[serde(default)]
    pub impales: Vec<crate::spells::Impale>,
    /// Incinerated deaths to burst: when, the caster, ability, level, buff, and where.
    #[serde(default)]
    pub incinerations: Vec<(f32, u32, crate::objects::Id, u32, crate::objects::Id, f32, f32)>,
    /// Volcanoes standing while their casters channel.
    #[serde(default)]
    pub volcanoes: Vec<crate::volcano::Volcano>,
    /// The creep camps the AI knows (each up to 12 hostile neutrals), and the creeps
    /// placed in them.
    #[serde(default)]
    pub creep_camps: Vec<Vec<u32>>,
    /// Items the spell AI chose to use: the unit, slot, and target.
    #[serde(default)]
    pub ai_item_uses: Vec<(u32, usize, u32)>,
    /// Each terrain corner's ground texture (an index into `ground_tilesets`) and
    /// variation, the tilesets, and a count that changes when they do (SetTerrainType).
    #[serde(default)]
    pub ground: Vec<(u8, u8)>,
    #[serde(default)]
    pub ground_tilesets: Vec<[u8; 4]>,
    #[serde(default)]
    pub ground_serial: u32,
    /// Blighted terrain corners, and a count that changes when they do.
    pub blight: Vec<bool>,
    pub blight_serial: u32,
    pub sentinels: Vec<Sentinel>,
    /// Why the last order was refused (a command error key), for the interface.
    #[serde(skip)]
    pub order_error: Option<&'static str>,
    /// A spell's missile is landing: its effect takes hold now (ability_effect).
    #[serde(skip)]
    pub spell_landing: bool,
    /// Damage being dealt now is not of DAMAGE_TYPE_NORMAL, so armor does not reduce it.
    #[serde(skip)]
    pub damage_ignores_armor: bool,
    /// The folder the script's saved games are named in (SaveGame, LoadGame, and their
    /// kin; set by the program running the game: the original's
    /// `Save\<profile>\CustomSaves\<map>`, FUN_6f1fffd0).
    #[serde(skip)]
    pub saves_dir: Option<std::path::PathBuf>,
    /// The CustomMapData folder preload files are written to and run from (set by the
    /// program running the game), and the files preloaded.
    #[serde(skip)]
    pub preload: crate::preload::Preload,
    /// Splats\\LightningData.slk, read when first needed.
    #[serde(skip)]
    pub lightning_data: Option<w3_formats::slk::Table>,
    /// W3PROF timings by subsystem.
    #[serde(skip)]
    pub profile: Option<HashMap<&'static str, f64>>,
    /// W3PROF time spent finding targets (from `&self` code).
    #[serde(skip)]
    pub prof_find: std::cell::Cell<f64>,
    /// Whether the last look for targets passed one over only for our fog's lag.
    #[serde(skip)]
    pub fog_passed: std::cell::Cell<bool>,
    /// Living units by 512 square, in their order, rebuilt once a game moment: where
    /// target searches look (a cache, rebuilt from the units, so not saved).
    #[serde(skip)]
    pub unit_grid: std::cell::RefCell<(f32, crate::HashMap<(i32, i32), Vec<u32>>)>,
    /// Units inside each region that enter or leave events watch, in their order, and
    /// units within each in-range event's reach: what was so at the last moment.
    #[serde(default)]
    pub region_inside: crate::HashMap<u32, Vec<u32>>,
    #[serde(default)]
    pub in_range: crate::HashMap<u32, Vec<u32>>,
    /// Region events a script's placing raised, their filters passed, to run once the
    /// script has gone on.
    #[serde(default)]
    pub queued_region_events: Vec<(EventCtx, Vec<u32>)>,
    /// Region events raised in the movement step under way, by registration in the
    /// order each was first raised (`World::step_regions`); those due after a turn's
    /// last main tick kept for the next turn's first.
    #[serde(default)]
    pub step_region_events: Vec<(u32, Vec<EventCtx>)>,
    /// Units RemoveUnit asked for, gone at the end of the moment.
    #[serde(default)]
    pub pending_removals: Vec<u32>,
    /// Units KillUnit burst while a step's region triggers ran: each with the four of
    /// its kill's tasks still held, gone after those triggers (`World::burst_ends`).
    #[serde(default)]
    pub pending_bursts: Vec<(u32, [u32; 4])>,
    /// The count of units come into an in-range search block's list (`World::note_block`).
    #[serde(default)]
    pub block_serial: u64,
    /// Build orders paid for and not yet begun: the worker, its owner, and the
    /// structure.
    #[serde(default)]
    pub paid_builds: Vec<(u32, u8, crate::objects::Id)>,
    /// Game cache handles made by InitGameCache for a name already open: each stands
    /// for the first one's contents.
    #[serde(default)]
    pub cache_alias: crate::HashMap<u32, u32>,
    /// Each type's weapons as its data gives them (fixed for a game, so kept once read).
    #[serde(skip)]
    pub weapon_cache: std::cell::RefCell<crate::HashMap<(crate::objects::Id, usize), Option<crate::sim::Weapon>>>,
    /// The AI's walking distances by their question (FUN_6f9baa40's and the
    /// expansions' path lengths), with the game time each was found: kept 30 seconds
    /// whatever the map does, as every computer asks the same at the same times.
    #[serde(skip)]
    pub ai_walks: std::cell::RefCell<HashMap<[u32; 6], (f32, f32)>>,
    /// W3PROF times measured from `&self` code.
    #[serde(skip)]
    pub prof_cells: std::cell::RefCell<HashMap<&'static str, f64>>,
    /// The last accelerator pyramid built, by a key of what it was built from
    /// (`World::accel_pyramid_lifting`).
    #[serde(skip)]
    pub accel_cache: std::cell::RefCell<Option<(u64, std::rc::Rc<crate::accel::Pyramid>)>>,
    pub destructable_order: Vec<u32>,
    pub item_order: Vec<u32>,
    /// Effects destroyed by script, with the time they were destroyed; the presentation
    /// layer plays their death animation before the handle is freed.
    pub dying_effects: Vec<(u32, f32)>,
    /// Effects to destroy at a time (a spell's art shown through its cast), which then
    /// play their death as DestroyEffect's do.
    #[serde(default)]
    pub effect_destroys: Vec<(u32, f32)>,
    /// Trackables (CreateTrackable), as the effects that show them.
    #[serde(default)]
    pub trackables: Vec<u32>,
    pub pathing: Option<crate::pathing::PathingMap>,
    pub missiles: Vec<crate::sim::Missile>,
    /// The last missile id given.
    #[serde(default)]
    pub missile_serial: u32,
    /// The units' CAbilityTargets, each counting the missiles of an ability and owner in
    /// flight at it (`crate::bullets`).
    #[serde(default)]
    pub bullet_targets: Vec<crate::bullets::BulletTarget>,
    #[serde(skip)]
    pathing_textures: HashMap<String, Option<w3_formats::blp::Image>>,
    pub ai: HashMap<u8, crate::ai::AiState>,
    /// The guard posts of computer players whose AI runs no script yet (its own once one
    /// starts).
    #[serde(default)]
    pub guard_posts: HashMap<u8, Vec<crate::aiposts::GuardPost>>,
    /// The map is a melee map (its w3i flag 0x4).
    #[serde(default)]
    pub melee_map: bool,
    /// The map fixes its players' settings (its w3i flag 0x20): their races not chosen.
    #[serde(default)]
    pub fixed_player_settings: bool,
    /// The map's players whose start positions are fixed (the w3i's players' flag), a
    /// bit each by number.
    #[serde(default)]
    pub fixed_start_players: u32,
    /// Saved games keep their variables and threads apart (see save.rs).
    #[serde(skip)]
    pub ai_vms: HashMap<u8, crate::ai::AiVm>,
    /// The computer player whose AI script is running, while one is.
    pub ai_current: Option<u8>,
    /// AI_DIFFICULTY_* per computer player.
    pub ai_difficulty: HashMap<u8, i32>,
    pub fog: Option<crate::fog::FogMap>,
    pub shops: crate::shops::Shops,
    pub upgrade_cache: crate::upgrades::UpgradeCache,
    /// The connected walkable region of each pathing cell (the AI's build grid).
    #[serde(skip)]
    pub regions: std::cell::OnceCell<Vec<u32>>,
    /// Spell lightning between units, and jumping spells' next strikes.
    pub bolts: Vec<crate::bolts::Bolt>,
    pub jumps: Vec<crate::bolts::Jump>,
    /// Tech requirements met, by player, requirement, and amount; cleared each tick.
    #[serde(skip)]
    pub tech_cache: std::cell::RefCell<HashMap<(u8, crate::objects::Id, i32), bool>>,
    /// Each unit type's regenHP, regenMana, and regenType (0 always, 1 night, 2 day, 3
    /// blight, 4 none), and [Misc] StrRegenBonus and IntRegenBonus, as `regen_parts` reads
    /// them every step (object data does not change in a game).
    #[serde(skip)]
    pub regen_cache: std::cell::RefCell<crate::collections::FastMap<crate::objects::Id, (f32, f32, u8)>>,
    #[serde(skip)]
    pub regen_bonus: std::cell::Cell<Option<(f64, f64)>>,
    pub ground_effects: Vec<GroundEffect>,
    /// Quests and defeat conditions in creation order, and whether the quest button
    /// should flash (FlashQuestDialogButton).
    pub quests: Vec<u32>,
    pub defeat_conditions: Vec<u32>,
    pub quest_flash: bool,
    /// The local player's camera.
    pub camera: crate::camera::GameCamera,
    pub cinematic: Cinematic,
    /// Terrain fog: style, start, end, density, and color (0 to 1), from the map (w3i
    /// flag 0x2000) or SetTerrainFogEx; ResetTerrainFog returns to the map's.
    pub terrain_fog: Option<(i32, f32, f32, f32, [f32; 3])>,
    pub map_terrain_fog: Option<(i32, f32, f32, f32, [f32; 3])>,
    /// SetSkyModel's model, if any.
    pub sky_model: Option<String>,
    /// SetWaterBaseColor: red, green, blue, and alpha multiplying the water's colors.
    #[serde(default = "opaque_white")]
    pub water_color: [u8; 4],
    /// Unit events raised where no VM is at hand, fired at the end of the tick: the
    /// unit, its player and unit event ids, and the context.
    pub queued_events: Vec<(u32, i32, i32, EventCtx)>,
    /// Where each unit state event's comparison last stood.
    #[serde(default)]
    pub state_seen: HashMap<u32, bool>,
    /// The value each player state event last saw (`World::check_player_states`).
    #[serde(default)]
    pub player_state_seen: HashMap<u32, i32>,
    /// Structures whose construction was cancelled, removed once their event fires.
    pub cancelled_constructions: Vec<u32>,
    /// The player's profile: campaign progress and saved game caches.
    pub persist: crate::persist::Persist,
    /// Handles removed at a game time (temporary fog modifiers).
    pub timed_removals: Vec<(u32, f32)>,
    /// Fog modifiers that start at a game time (Flare's delay).
    #[serde(default)]
    pub timed_activations: Vec<(u32, f32)>,
    /// The last Spirit Link group made.
    #[serde(default)]
    pub next_link_group: u32,
    /// The order timers' runs were started in.
    #[serde(default)]
    pub timer_seq: u64,
    /// Mana Flare: when each (flaring unit, caster) pair may next strike.
    #[serde(skip)]
    pub flare_cooldowns: crate::collections::HashMap<(u32, u32), f32>,
    /// Locust Swarms under way.
    #[serde(default)]
    pub swarms: Vec<crate::undeadspells::Swarm>,
    /// Areas revealing invisible units to a player until a game time (Reveal, Flare):
    /// player, x, y, radius, and the time.
    #[serde(default)]
    pub detect_areas: Vec<(u8, f32, f32, f32, f32)>,
}

/// Ground heights for GetLocationZ and unit placement.
pub struct TerrainHeights {
    pub width: u32,
    pub height: u32,
    pub offset: [f32; 2],
    pub heights: Vec<f32>,
    /// Cliff level of each corner.
    pub layers: Vec<u8>,
    /// Each corner's boundary flag (the World Editor's camera bounds).
    pub boundary: Vec<bool>,
}

impl TerrainHeights {
    /// The lowest cliff level among the corners of the tile containing (x, y).
    pub fn level_at(&self, x: f32, y: f32) -> u8 {
        let fx = ((x - self.offset[0]) / 128.0).clamp(0.0, (self.width - 1) as f32);
        let fy = ((y - self.offset[1]) / 128.0).clamp(0.0, (self.height - 1) as f32);
        let (ix, iy) = (fx.floor() as u32, fy.floor() as u32);
        let at = |x: u32, y: u32| self.layers.get((y.min(self.height - 1) * self.width + x.min(self.width - 1)) as usize).copied().unwrap_or(0);
        at(ix, iy).min(at(ix + 1, iy)).min(at(ix, iy + 1)).min(at(ix + 1, iy + 1))
    }

    /// The cliff level a placement compares (`FUN_6f78bc90`): that of the corner nearest
    /// the pathing cell holding (x, y) (`FUN_6f744040` by `FUN_6f750100`), none off the
    /// map.  (Not yet: the higher level of an area laid over it, `FUN_6f782bf0`.)
    pub fn cell_level(&self, x: f32, y: f32) -> Option<u8> {
        let (cx, cy) = (((x - self.offset[0]) / 32.0).floor(), ((y - self.offset[1]) / 32.0).floor());
        if cx < 0.0 || cy < 0.0 {
            return None;
        }
        let (col, row) = ((cx as u32 + 2) / 4, (cy as u32 + 2) / 4);
        (col < self.width && row < self.height).then(|| self.layers.get((row * self.width + col) as usize).copied()).flatten()
    }

    pub fn at(&self, x: f32, y: f32) -> f32 {
        let fx = ((x - self.offset[0]) / 128.0).clamp(0.0, (self.width - 1) as f32);
        let fy = ((y - self.offset[1]) / 128.0).clamp(0.0, (self.height - 1) as f32);
        let (ix, iy) = (fx.floor() as u32, fy.floor() as u32);
        let (tx, ty) = (fx - ix as f32, fy - iy as f32);
        let at = |x: u32, y: u32| self.heights[(y.min(self.height - 1) * self.width + x.min(self.width - 1)) as usize];
        let a = at(ix, iy) * (1.0 - tx) + at(ix + 1, iy) * tx;
        let b = at(ix, iy + 1) * (1.0 - tx) + at(ix + 1, iy + 1) * tx;
        a * (1.0 - ty) + b * ty
    }
}

fn selection_allowed() -> (bool, bool, bool) {
    (true, true, true)
}

fn full_volume() -> [(f32, f32, f32); 8] {
    [(1.0, 1.0, 0.0); 8]
}

/// The sound channels each volume group holds (game.dll 0x6fce5560): unit movement,
/// unit sounds, combat, spells, the interface, music, ambient sounds, and fire.
pub const VOLUME_GROUP_CHANNELS: [u32; 8] = [0x200, 0x101e, 0x20, 0x800, 0x100, 0x80, 0x400, 0x4000];

/// The filter a registration carries, if its kind takes one.
fn event_filter(k: &EventKind) -> Option<u32> {
    match k {
        // A player-unit event's filter is otherwise not asked (measured: one always false
        // still fires, and is not called), but a finished training's is, of the unit
        // trained (traced: melee's hero-items trigger, its filter
        // filterMeleeTrainedUnitIsHeroBJ, does not run for a trained peon; the
        // registration keeps its filter, TriggerRegisterPlayerUnitEvent passing it to
        // FUN_6f27a530, which sets +0x48).
        EventKind::PlayerUnit { event: crate::event_ids::EVENT_PLAYER_UNIT_TRAIN_FINISH, filter, .. } => *filter,
        EventKind::UnitInRange { filter, .. } | EventKind::EnterRegion { filter, .. } | EventKind::LeaveRegion { filter, .. } => *filter,
        _ => None,
    }
}

/// GetTriggerEventId for a unit coming in range (measured).
const IN_RANGE_EVENT_ID: i32 = 61;

impl World {
    /// A point kept on the map, as the original places units and items: within its
    /// bounds, short of the last 32 at the top and right (measured on a map spanning
    /// -10240 to 10240: 99999 places at 10208, -99999 at -10240).
    pub fn clamp_to_map(&self, x: f32, y: f32) -> (f32, f32) {
        let b = self.map_bounds;
        if b.max_x <= b.min_x || b.max_y <= b.min_y {
            return (x, y);
        }
        (x.clamp(b.min_x, b.max_x - 32.0), y.clamp(b.min_y, b.max_y - 32.0))
    }

    /// The race name used in sound labels (JobDoneSoundHuman).
    pub fn race_label(&self, player: u8) -> &'static str {
        match self.players.get(player as usize).map_or(1, |p| p.race) {
            2 => "Orc",
            3 => "Undead",
            4 => "NightElf",
            _ => "Human",
        }
    }

    pub fn new(chain: Arc<Chain>, objects: ObjectDb) -> World {
        let camera = crate::camera::GameCamera::new(&w3_formats::profile::Profile::parse(&chain.read_string("UI\\MiscData.txt").unwrap_or_default()));
        let mut misc = w3_formats::profile::Profile::default();
        for f in ["UI\\MiscData.txt", "UI\\MiscUI.txt", "Units\\MiscData.txt", "Units\\MiscGame.txt"] {
            if let Ok(s) = chain.read_string(f) {
                misc.merge(&s);
            }
        }
        let mut handles = Handles::default();
        let mut players = Vec::new();
        // The first handle is 0x100001, and a player's is made as a script first has it
        // (`player_handle`; read in a save's handle table: Blizzard.j's seven global
        // initializers' timers and groups 0x100001 to 0x100007, then Player(0) and
        // Player(1) as the map's config names them, the destructables, and the neutral
        // players as main first names them).
        handles.reserve(1);
        let mut tags = crate::tags::Tags::new();
        for i in 0..PLAYER_COUNT as u8 {
            players.push(Player::new(i, 0));
            // Each player's tags (read under Wine): the player, 26 flags, a flag
            // listener, its alliances, 11 flags.
            let s = tags.take(codes::class::PLAYER);
            tags.player_slots.push(s);
            tags.take_n(codes::class::FLAG, 26);
            tags.take_all(&[codes::class::FLAG_LISTENER, codes::class::ALLIANCE]);
            tags.take_n(codes::class::FLAG, 11);
        }
        // Each player is allied to itself in every type but rescuable and forced shared
        // vision (read: a save's alliance flags, 1 << p for types 0 to 7).
        for (i, p) in players.iter_mut().enumerate() {
            for (t, a) in p.alliances[i].iter_mut().enumerate() {
                *a = t < 8;
            }
        }
        World {
            chain,
            sequence_names: Default::default(),
            sound_rows: Default::default(),
            objects,
            handles,
            weathers: Vec::new(),
            map_path: String::new(),
            tags,
            players,
            start_locations: Vec::new(),
            events: Vec::new(),
            natives: Vec::new(),
            native_names: Vec::new(),
            warned: HashSet::default(),
            time: 0.0,
            ctx: EventCtx::default(),
            enum_ctx: EnumCtx::default(),
            sleep_time: 0.0,
            time_exact: 0.0,
            tick_dt: 0.0,
            sleep_exact: 0.0,
            sleepers: Vec::new(),
            sound_wait: 0,
            running_execution: 0,
            executions: Default::default(),
            net_turns: false,
            net_out: Vec::new(),
            sync_start: false,
            handle_sweep_timer: 0.0,
            pending: Vec::new(),
            requests: Vec::new(),
            map_name: String::new(),
            map_description: String::new(),
            player_count: 0,
            team_count: 0,
            placement: 0,
            game_type_selected: 0,
            game_types_supported: 0,
            map_flags: 0,
            editor_version: 0,
            fixed_starts: false,
            game_speed: 2,
            difficulty: 1,
            camera_bounds: [0.0; 8],
            camera_margins: [0.0; 4],
            map_bounds: Rect::default(),
            playable: Rect::default(),
            // Midnight until a script sets it (measured: NightElf06, which never does,
            // reads 0 at start in the original; melee games take 8 from Blizzard.j's
            // MeleeStartingVisibility).
            time_of_day: 0.0,
            daytime: false,
            exec_at_tick_end: false,
            script_kill: false,
            making_clock: None,
            run_order_made: None,
            run_auto: false,
            run_setup: false,
            pending_pairs: Vec::new(),
            paying_last: false,
            first_tick_done: false,
            ai_ordering: false,
            ai_tree_cache: Default::default(),
            ai_after_steps: false,
            time_of_day_clock: 0.0,
            time_of_day_exact: 0.0,
            time_of_day_scale: 1.0,
            time_of_day_set: (0.0, 0),
            time_of_day_listeners: [None; 2],
            time_of_day_suspended: false,
            time_of_day_ready: false,
            cheat_flags: 0,
            network: false,
            steps: 0,
            capture_render_motion: false,
            render_walks: HashMap::default(),
            render_missiles: HashMap::default(),
            main_clock: (0, 0),
            main_wraps: 0,
            clock_wraps: 0,
            tick_wraps: Vec::new(),
            step_wraps: Vec::new(),
            wrap_step: None,
            agent_step: 0,
            last_step_clock: 0,
            steps_total: 0,
            step_index: 0,
            budgets: Default::default(),
            script_clock: None,
            after_steps: false,
            looks_due: None,
            looks_carried: Vec::new(),
            aura_plan: Vec::new(),
            aura_looks: None,
            landing_clock: None,
            steps_free_until: None,
            net_sum: 0,
            game_ms: 0,
            keepalive_modules: Default::default(),
            sync_selections: Vec::new(),
            step_base: 0,
            step_clocks: Vec::new(),
            step_agent: Vec::new(),
            group_walk_members: None,
            group_walks: Vec::new(),
            step_ticks: Vec::new(),
            tick_clocks: (0, Vec::new()),
            step_range: (0, 0),
            wander_due: Vec::new(),
            ordering_player: false,
            mana_due: Vec::new(),
            hidden_mine: false,
            cheat_fog: None,
            volume_groups: full_volume(),
            select_allowed: selection_allowed(),
            drag_box: true,
            day_night_models: (String::new(), String::new()),
            fog_enabled: true,
            fog_mask_enabled: true,
            terrain_heights: None,
            global_variables_changed: HashMap::default(),
            misc,
            rng: crate::rng::Rng::new(0),
            rand_data: crate::rng::RandData::default(),
            seed: 0,
            trigger_strings: HashMap::default(),
            strings: HashMap::default(),
            local_player: 0,
            version: 1,
            unit_order: Vec::new(),
            selection: HashMap::default(),
            selection_serial: 0,
            player_leaderboards: HashMap::default(),
            multiboard_suppressed: false,
            tileset: 0,
            crippled: HashMap::default(),
            player_results: HashMap::default(),
            restart_disabled: false,
            load_game_name: String::new(),
            regions_reloaded: false,
            artillery_strike: false,
            reserved_hero_buttons: 0,
            alt_minimap_icon: None,
            // The allyFilter option's default (game.dll's option table), the minimap's
            // colors (measured: NightElf02's ally button shows that state at the start).
            ally_color_filter: 1,
            force_campaign_select: false,
            creep_camp_filter: true,
            minimap_filter_buttons: (true, true),
            no_replay: false,
            script_paused: false,
            net_paused: None,
            pauses_used: [0; 16],
            net_save: None,
            saves_made: [0; 16],
            turn_left: 0,
            pause_first: false,
            save_event: None,
            save_copies: 0,
            local_text_tags: Vec::new(),
            lobby_teams: false,
            communism: false,
            resource_pools: None,
            densities: (1, 1),
            stacked_sounds: Vec::new(),
            integer_states: [0; 2],
            formations: HashMap::default(),
            next_formation: 1,
            fog_boundary: true,
            fog_flashes: Vec::new(),
            fog_reveals: Vec::new(),
            model_cinematic: None,
            deformations: Vec::new(),
            deform_clock: 0,
            deform_rng: 0,
            deform_baked: HashMap::default(),
            deform_offsets: HashMap::default(),
            deform_generation: 0,
            water_deforms: false,
            pending_entangles: Vec::new(),
            pending_infernos: Vec::new(),
            pending_mirrors: Vec::new(),
            impales: Vec::new(),
            night_sight: 0.0,
            incinerations: Vec::new(),
            volcanoes: Vec::new(),
            ai_item_uses: Vec::new(),
            creep_camps: Vec::new(),
            ground: Vec::new(),
            ground_tilesets: Vec::new(),
            ground_serial: 0,
            blight: Vec::new(),
            blight_serial: 0,
            sentinels: Vec::new(),
            profile: None,
            prof_find: Default::default(),
            fog_passed: Default::default(),
            unit_grid: std::cell::RefCell::new((f32::NAN, Default::default())),
            weapon_cache: Default::default(),
            cache_alias: Default::default(),
            pending_removals: Vec::new(),
            pending_bursts: Vec::new(),
            block_serial: 0,
            paid_builds: Vec::new(),
            region_inside: Default::default(),
            in_range: Default::default(),
            queued_region_events: Vec::new(),
            step_region_events: Vec::new(),
            prof_cells: Default::default(),
            accel_cache: Default::default(),
            ai_walks: Default::default(),
            lightning_data: None,
            saves_dir: None,
            script_saved: false,
            preload: Default::default(),
            order_error: None,
            spell_landing: false,
            damage_ignores_armor: false,
            destructable_order: Vec::new(),
            item_order: Vec::new(),
            dying_effects: Vec::new(),
            effect_destroys: Vec::new(),
            trackables: Vec::new(),
            pathing: None,
            missiles: Vec::new(),
            missile_serial: 0,
            bullet_targets: Vec::new(),
            pathing_textures: HashMap::default(),
            ai: HashMap::default(),
            guard_posts: HashMap::default(),
            melee_map: false,
            fixed_player_settings: false,
            fixed_start_players: 0,
            ai_vms: HashMap::default(),
            ai_current: None,
            ai_difficulty: HashMap::default(),
            fog: None,
            shops: Default::default(),
            upgrade_cache: Default::default(),
            regions: Default::default(),
            tech_cache: Default::default(),
            regen_cache: Default::default(),
            regen_bonus: Default::default(),
            bolts: Vec::new(),
            jumps: Vec::new(),
            ground_effects: Vec::new(),
            quests: Vec::new(),
            defeat_conditions: Vec::new(),
            quest_flash: false,
            camera,
            cinematic: Cinematic::default(),
            terrain_fog: None,
            map_terrain_fog: None,
            sky_model: None,
            water_color: [255; 4],
            queued_events: Vec::new(),
            state_seen: HashMap::default(),
            player_state_seen: HashMap::default(),
            cancelled_constructions: Vec::new(),
            persist: Default::default(),
            timed_removals: Vec::new(),
            timed_activations: Vec::new(),
            next_link_group: 0,
            timer_seq: 0,
            flare_cooldowns: Default::default(),
            swarms: Vec::new(),
            detect_areas: Vec::new(),
        }
    }

    /// Resolves `TRIGSTR_n` references and interface string keys; other text is returned
    /// unchanged.
    /// A saved game's file or folder from the name a script gives, with backslashes,
    /// in the script's saved games folder: the name as given, no extension added
    /// (measured: the original's SaveGame("mafsv30") writes the file mafsv30), and none
    /// with ".." or ":" in it (FUN_6f1fffd0).
    pub fn save_path(&self, name: &str) -> Option<std::path::PathBuf> {
        if name.contains("..") || name.contains(':') {
            return None;
        }
        let mut p = self.saves_dir.clone()?;
        let mut any = false;
        for part in name.split(['\\', '/']).filter(|s| !s.is_empty()) {
            p.push(part);
            any = true;
        }
        any.then_some(p)
    }

    /// A player's name; an unnamed player is "Player" and its number (FUN_6f2684b0).
    pub fn player_name(&self, p: u8) -> String {
        let name = self.players.get(p as usize).map(|pl| self.localized(&pl.name)).unwrap_or_default();
        if name.is_empty() {
            format!("{} {}", self.localized("PLAYER"), p as u32 + 1)
        } else {
            name
        }
    }

    /// The map's path from a file's: from its `Maps` folder on, with backslashes (the
    /// name alone when it has none).
    pub fn set_map_path(&mut self, file: &str) {
        let parts: Vec<&str> = file.split(['/', '\\']).collect();
        let from = parts.iter().rposition(|p| p.eq_ignore_ascii_case("Maps")).unwrap_or(parts.len().saturating_sub(1));
        self.map_path = parts[from..].join("\\");
    }

    pub fn localized(&self, s: &str) -> String {
        if let Some(n) = s.strip_prefix("TRIGSTR_") {
            let digits: String = n.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Some(t) = digits.parse().ok().and_then(|n: u32| self.trigger_strings.get(&n)) {
                return t.clone();
            }
        }
        self.strings.get(s).cloned().unwrap_or_else(|| s.to_string())
    }

    /// A gameplay constant from Units\\MiscData.txt or Units\\MiscGame.txt.
    /// A volume group's level now.
    pub fn volume_group(&self, g: usize) -> f32 {
        let (from, to, start) = self.volume_groups[g];
        from + (to - from) * (self.time - start).clamp(0.0, 1.0)
    }

    /// Each sound channel's level from its volume group (1 for channels in none).
    pub fn channel_gains(&self) -> [f32; 16] {
        let mut out = [1.0; 16];
        for (ch, gain) in out.iter_mut().enumerate() {
            if let Some(g) = VOLUME_GROUP_CHANNELS.iter().position(|m| m & (1 << ch) != 0) {
                *gain = self.volume_group(g);
            }
        }
        out
    }

    pub fn misc_f32(&self, key: &str, default: f32) -> f32 {
        self.misc.get_str("Misc", key).and_then(|v| v.trim().parse().ok()).unwrap_or(default)
    }

    /// Once a second, frees removed handles no script value refers to: the map
    /// script's globals and suspended threads, and each computer player's.
    fn sweep_handles(&mut self, vm: &Vm, dt: f32) {
        self.handle_sweep_timer -= dt;
        if self.handle_sweep_timer > 0.0 || !self.handles.has_pending() {
            return;
        }
        self.handle_sweep_timer = 1.0;
        let mut held = crate::collections::HashSet::default();
        let mut add = |h: u32| {
            held.insert(h);
        };
        vm.global_handles(&mut add);
        for s in &self.sleepers {
            s.thread.handles(&mut add);
        }
        for a in self.ai_vms.values() {
            a.vm.global_handles(&mut add);
            for (_, t) in &a.sleepers {
                t.handles(&mut add);
            }
        }
        self.handles.sweep(&held);
    }

    /// Resolves each declared native to its implementation.
    pub fn bind_natives(&mut self, vm: &Vm) {
        let table = crate::natives::table();
        self.natives = vm.module.natives.iter().map(|n| table.get(&*n.name).copied()).collect();
        self.native_names = vm.module.natives.iter().map(|n| n.name.to_string()).collect();
        let missing = self.natives.iter().filter(|n| n.is_none()).count();
        log::info!("{} natives bound, {missing} not yet implemented", self.natives.len() - missing);
    }

    // ---- handle accessors ----

    pub fn unit(&self, h: u32) -> Option<&Unit> {
        match self.handles.get(h) {
            Some(Obj::Unit(u)) => Some(u),
            _ => None,
        }
    }
    pub fn unit_mut(&mut self, h: u32) -> Option<&mut Unit> {
        match self.handles.get_mut(h) {
            Some(Obj::Unit(u)) => Some(u),
            _ => None,
        }
    }
    pub fn player_of(&self, h: u32) -> Option<u8> {
        match self.handles.get(h) {
            Some(Obj::Player(p)) => Some(*p),
            _ => None,
        }
    }
    /// A player's handle, made as a script first has it.
    pub fn player_handle(&mut self, id: u8) -> Value {
        let Some(p) = self.players.get(id as usize) else { return Value::Null };
        if p.handle == 0 {
            let h = self.handles.insert(Obj::Player(id));
            self.players[id as usize].handle = h;
        }
        Value::Handle(self.players[id as usize].handle)
    }
    pub fn timer_mut(&mut self, h: u32) -> Option<&mut Timer> {
        match self.handles.get_mut(h) {
            Some(Obj::Timer(t)) => Some(t),
            _ => None,
        }
    }
    pub fn trigger(&self, h: u32) -> Option<&Trigger> {
        match self.handles.get(h) {
            Some(Obj::Trigger(t)) => Some(t),
            _ => None,
        }
    }
    pub fn trigger_mut(&mut self, h: u32) -> Option<&mut Trigger> {
        match self.handles.get_mut(h) {
            Some(Obj::Trigger(t)) => Some(t),
            _ => None,
        }
    }
    pub fn group_mut(&mut self, h: u32) -> Option<&mut Group> {
        match self.handles.get_mut(h) {
            Some(Obj::Group(g)) => Some(g),
            _ => None,
        }
    }
    pub fn group(&self, h: u32) -> Option<&Group> {
        match self.handles.get(h) {
            Some(Obj::Group(g)) => Some(g),
            _ => None,
        }
    }
    pub fn force(&self, h: u32) -> Option<&Force> {
        match self.handles.get(h) {
            Some(Obj::Force(f)) => Some(f),
            _ => None,
        }
    }
    pub fn force_mut(&mut self, h: u32) -> Option<&mut Force> {
        match self.handles.get_mut(h) {
            Some(Obj::Force(f)) => Some(f),
            _ => None,
        }
    }
    pub fn rect(&self, h: u32) -> Option<Rect> {
        match self.handles.get(h) {
            Some(Obj::Rect(r)) => Some(*r),
            _ => None,
        }
    }
    pub fn location(&self, h: u32) -> Option<(f32, f32)> {
        match self.handles.get(h) {
            Some(Obj::Location(x, y)) => Some((*x, *y)),
            _ => None,
        }
    }
    pub fn region(&self, h: u32) -> Option<&Region> {
        match self.handles.get(h) {
            Some(Obj::Region(r)) => Some(r),
            _ => None,
        }
    }

    pub fn ground_z(&self, x: f32, y: f32) -> f32 {
        let Some(t) = self.terrain_heights.as_ref() else { return 0.0 };
        if self.deform_offsets.is_empty() {
            return t.at(x, y);
        }
        // With the deformations' changes at the corners (FUN_6f745110 with flag 4).
        let fx = ((x - t.offset[0]) / 128.0).clamp(0.0, (t.width - 1) as f32);
        let fy = ((y - t.offset[1]) / 128.0).clamp(0.0, (t.height - 1) as f32);
        let (ix, iy) = (fx.floor() as u32, fy.floor() as u32);
        let (tx, ty) = (fx - ix as f32, fy - iy as f32);
        let at = |x: u32, y: u32| {
            let i = y.min(t.height - 1) * t.width + x.min(t.width - 1);
            t.heights[i as usize] + self.deform_offset(i)
        };
        let a = at(ix, iy) * (1.0 - tx) + at(ix + 1, iy) * tx;
        let b = at(ix, iy + 1) * (1.0 - tx) + at(ix + 1, iy + 1) * tx;
        a * (1.0 - ty) + b * ty
    }

    // ---- boolean expressions and triggers ----

    /// Evaluates a boolexpr handle; `null` evaluates to true.
    pub fn eval_boolexpr(&mut self, vm: &mut Vm, h: u32) -> bool {
        let e = match self.handles.get(h) {
            Some(Obj::BoolExpr(e)) => e.clone(),
            _ => return true,
        };
        match e {
            BoolExpr::Func(f) => match vm.call(self, f, &[]) {
                Outcome::Finished(v) => v.bool(),
                Outcome::Aborted(err) => {
                    log::warn!("condition aborted: {err}");
                    false
                }
                Outcome::Sleeping(_) => false,
            },
            BoolExpr::And(a, b) => self.eval_boolexpr(vm, a) && self.eval_boolexpr(vm, b),
            BoolExpr::Or(a, b) => self.eval_boolexpr(vm, a) || self.eval_boolexpr(vm, b),
            BoolExpr::Not(a) => !self.eval_boolexpr(vm, a),
        }
    }

    /// Evaluates a trigger's conditions, every one of them, passing if all pass
    /// (`FUN_6f296820`, its mode 2: a condition without an expression fails), and keeps
    /// the result (`FUN_6f296de0`, +0x74).  Evaluating counts nothing: an event counts an
    /// evaluation as it fires (`World::count_fired`), TriggerExecute one with its
    /// execution (`FUN_6f2979a0`).  (Measured: two passing and two failing evaluations
    /// by ConditionalTriggerExecute read 2.)
    pub fn trigger_evaluate(&mut self, vm: &mut Vm, trig: u32) -> bool {
        let Some(conds) = self.trigger(trig).map(|t| t.conditions.clone()) else { return false };
        let mut pass = true;
        for c in conds {
            let ok = match self.handles.get(c) {
                Some(Obj::TriggerCondition { expr }) if matches!(self.handles.get(*expr), Some(Obj::BoolExpr(_))) => {
                    let expr = *expr;
                    self.eval_boolexpr(vm, expr)
                }
                Some(Obj::TriggerCondition { .. }) => false,
                _ => continue,
            };
            pass &= ok;
        }
        if let Some(t) = self.trigger_mut(trig) {
            t.last_eval = pass;
        }
        pass
    }

    /// An event fired at a trigger counts an evaluation (`FUN_6f299c90`, its conditions
    /// passing or not; read, Mafarazzo TD's WalkCenter at 30 seconds, evaluated once
    /// for the peasant made inside its region, executed none).  (The original counts a
    /// disabled trigger's too, before its test of the enabled flag, its registration
    /// having asked its filter; the port asks no filter for a disabled trigger and
    /// counts none: provisional.)
    pub fn count_fired(&mut self, trig: u32) {
        if let Some(t) = self.trigger_mut(trig) {
            t.eval_count += 1;
        }
    }

    /// Runs a trigger's actions on a new thread that may sleep.
    pub fn trigger_execute(&mut self, vm: &mut Vm, trig: u32, ctx: EventCtx) {
        let actions = match self.trigger_mut(trig) {
            Some(t) => {
                t.exec_count += 1;
                t.actions.clone()
            }
            None => return,
        };
        // The original makes an object for each execution (measured: Booty Bay's melee
        // initialization, run by ConditionalTriggerExecute, takes a +tex, and the time
        // of day's trigger another when SetFloatGameState fires it).
        let execution = self.tags.take(codes::class::TRIGGER_EXECUTION);
        let birth = self.tags.live.get(&execution).map_or(0, |e| e.1);
        self.executions.insert(execution, Execution { birth, count: 1, waiting: 0 });
        let mut kept = false;
        for a in actions {
            let f = match self.handles.get(a) {
                Some(Obj::TriggerAction { func, .. }) => *func,
                _ => continue,
            };
            let mut ctx = ctx.clone();
            ctx.trigger = trig;
            let t = vm.new_thread(f, &[], true);
            let outer = std::mem::replace(&mut self.running_execution, execution);
            kept |= self.run_thread(vm, t, ctx);
            self.running_execution = outer;
        }
        // Released as its actions end (traced); one whose thread sleeps kept until that
        // thread ends (read: the original's save of a trigger waiting, its `+tex` with
        // the wake timer).
        if !kept {
            self.executions.remove(&execution);
            if self.exec_at_tick_end {
                self.tags.issued.push(execution);
            } else {
                self.tags.doom(execution);
            }
        }
    }

    /// Runs a thread with an event context until it finishes or sleeps (true then).
    pub fn run_thread(&mut self, vm: &mut Vm, mut t: Thread, ctx: EventCtx) -> bool {
        let saved = std::mem::replace(&mut self.ctx, ctx);
        let mut slept = false;
        let outcome = vm.run(self, &mut t);
        // TriggerSyncStart's stop starts no timer: the thread waits on the network's word,
        // its 0x62 sent at once, noting the users playing (`FUN_6f2975c0`'s state 4,
        // `FUN_6f299c00`: slot state playing, controller user).
        let sync = std::mem::take(&mut self.sync_start) && self.running_execution != 0;
        match outcome {
            Outcome::Finished(_) => {}
            Outcome::Sleeping(secs) => {
                let ctx = self.ctx.clone();
                let sound = std::mem::take(&mut self.sound_wait);
                // (A trigger's thread sleeps on its execution's timer, started as it
                // sleeps: read, the original's save of a trigger waiting, its count.)
                let timer_count = if self.running_execution != 0 && !sync { self.tags.start_timer("trigger sleep") } else { 0 };
                let wake_at = if sync { f32::INFINITY } else { self.sleep_time + secs.max(0.0) + SLEEP_SLACK };
                self.sleepers.push(Sleeper { wake_at, thread: t, ctx, sound, execution: self.running_execution, sleep: secs.max(0.0), timer_count, held: sync });
                if sync {
                    let users = (0..12).filter(|&p| self.players.get(p).is_some_and(|pl| pl.slot_state == slot_state::PLAYING && pl.controller == map_control::USER)).fold(0, |m, p| m | 1 << p);
                    if let Some(e) = self.executions.get_mut(&self.running_execution) {
                        e.waiting = users;
                    }
                    self.send_resume(self.running_execution);
                }
                slept = true;
            }
            Outcome::Aborted(e) => log::warn!("thread aborted: {e}"),
        }
        self.ctx = saved;
        self.destroy_dropped(vm);
        let outer = std::mem::take(&mut self.running_execution);
        self.run_pending(vm);
        self.running_execution = outer;
        slept
    }

    /// Runs a function on the script machine's own context (a sleep there ends it).
    pub fn run_main(&mut self, vm: &mut Vm, f: w3_jass::FuncId) {
        let saved = std::mem::take(&mut self.ctx);
        match vm.run_main(self, f) {
            Outcome::Aborted(e) => log::warn!("script aborted: {e}"),
            Outcome::Sleeping(_) => log::warn!("script slept on the machine's own context"),
            Outcome::Finished(_) => {}
        }
        self.ctx = saved;
        self.destroy_dropped(vm);
        self.run_pending(vm);
    }

    /// Destroys the objects whose handles' last reference a script's store took
    /// (`Vm::dropped`): the handle free at once, the object's agent released as an event
    /// due at once (traced: Mafarazzo TD's first `bj_lastStartedTimer` freed after the
    /// Timer trigger's timer dialog, before its execution).
    fn destroy_dropped(&mut self, vm: &mut Vm) {
        for h in std::mem::take(&mut vm.dropped) {
            let handler = match self.handles.get(h) {
                Some(Obj::Timer(t)) => t.handler,
                Some(Obj::Group(_)) => None,
                // (Blizzard.j's initializers make only timers and groups.)
                _ => continue,
            };
            self.handles.release(h);
            if let Some(s) = self.tags.handle_slots.remove(&h) {
                self.tags.doom(s);
            }
            if let Some(s) = handler {
                self.tags.doom(s);
            }
        }
    }

    fn run_pending(&mut self, vm: &mut Vm) {
        while !self.pending.is_empty() {
            let batch = std::mem::take(&mut self.pending);
            for (t, ctx) in batch {
                self.run_thread(vm, t, ctx);
            }
        }
    }

    /// Fires every enabled trigger registered for events matching `pred`, evaluating
    /// conditions first.
    /// Runs one trigger for an event: its conditions, then its actions if they pass.
    /// The chat event registrations a player's line matches, in their order.
    pub fn chat_hearers(&self, player: u8, text: &str) -> Vec<u32> {
        self.events
            .iter()
            .copied()
            .filter(|&e| match self.handles.get(e) {
                Some(Obj::Event(r)) => matches!(&r.kind, EventKind::PlayerChat { player: p, text: t, exact } if *p == player && if *exact { t == text } else { text.contains(t.as_str()) }),
                _ => false,
            })
            .collect()
    }

    /// A trackable's hit (or track) event registrations, in their order.
    pub fn trackable_hearers(&self, trackable: u32, hit: bool) -> Vec<u32> {
        self.events
            .iter()
            .copied()
            .filter(|&e| matches!(self.handles.get(e), Some(Obj::Event(r)) if matches!(r.kind, EventKind::Trackable { trackable: t, hit: h } if t == trackable && h == hit)))
            .collect()
    }

    /// Whether a player has a registration for a player event.
    pub fn hears_player_event(&self, player: u8, event: i32) -> bool {
        self.events.iter().any(|&e| matches!(self.handles.get(e), Some(Obj::Event(r)) if matches!(r.kind, EventKind::Player { player: p, event: v, .. } if p == player && v == event)))
    }

    pub fn fire_trigger(&mut self, vm: &mut Vm, trig: u32, ctx: EventCtx) {
        if !self.trigger(trig).is_some_and(|t| t.enabled) {
            return;
        }
        self.count_fired(trig);
        let mut c = ctx;
        c.trigger = trig;
        let saved = std::mem::replace(&mut self.ctx, c.clone());
        let pass = self.trigger_evaluate(vm, trig);
        self.ctx = saved;
        if pass {
            self.tags.bump_prop(1, "texe");
            self.trigger_execute(vm, trig, c);
        }
    }

    /// A unit a script made or moved enters and leaves the watched regions at once: the
    /// filters are asked inside the native, the triggers run once the script goes on
    /// (measured: a unit made inside passes a filter by the custom value it has inside
    /// CreateUnit, while the action reads the one set on the script's next line).
    pub fn unit_placed(&mut self, vm: &mut Vm, h: u32) {
        let Some((x, y)) = self.unit(h).map(|u| (u.x, u.y)) else { return };
        let mut regions: Vec<u32> = self.region_inside.keys().copied().collect();
        regions.sort_unstable();
        for region in regions {
            let inside = self.region(region).is_some_and(|r| r.contains(x, y));
            let Some(list) = self.region_inside.get_mut(&region) else { continue };
            let was = list.contains(&h);
            if inside == was {
                continue;
            }
            let event_id = if inside {
                list.push(h);
                crate::event_ids::EVENT_GAME_ENTER_REGION
            } else {
                list.retain(|&u| u != h);
                crate::event_ids::EVENT_GAME_LEAVE_REGION
            };
            let regs: Vec<(u32, Option<u32>)> = self
                .events
                .iter()
                .filter_map(|&e| match self.handles.get(e) {
                    Some(Obj::Event(EventReg { kind: k @ EventKind::EnterRegion { region: r, .. }, .. })) if inside && *r == region => Some((e, event_filter(k))),
                    Some(Obj::Event(EventReg { kind: k @ EventKind::LeaveRegion { region: r, .. }, .. })) if !inside && *r == region => Some((e, event_filter(k))),
                    _ => None,
                })
                .collect();
            let mut passed = Vec::new();
            for (e, filter) in regs {
                if let Some(f) = filter.filter(|&f| f != 0) {
                    let saved = self.enum_ctx;
                    self.enum_ctx.filter_unit = h;
                    let ok = self.eval_boolexpr(vm, f);
                    self.enum_ctx = saved;
                    if !ok {
                        continue;
                    }
                }
                passed.push(e);
            }
            if !passed.is_empty() {
                self.queued_region_events.push((EventCtx { unit: h, region, event_id, ..Default::default() }, passed));
            }
        }
    }

    /// A walker's region events at a movement step: its cluster's step, before it
    /// plans or moves its members, takes each member's place at the step's clock to its
    /// cell (`FUN_6f16c150`, `FUN_6f16bc10`, CPoPosCl's vf 0x54 `FUN_6f16fa00`), the
    /// regions left told first, then those entered.  Each registration asks its filter
    /// at once and queues the event, its trigger run by a timer of no wait on the agent
    /// queue (`FUN_6f277bd0`, event 0x80275 to itself), so after the step, at its clock
    /// (`World::run_step_region_events`).  The regions of a cell are taken newest first,
    /// as each is put at its cell's head as it is made (read: Mafarazzo TD's plain-map
    /// creep entering WalkEnd at turn 681, its two triggers' regions made from the one
    /// rect, Losing life's trigger run, made after WalkEnd's, then WalkEnd's, its kill
    /// after its own execution), and oldest first after a load of an original's save
    /// remade them (read: the creep leaking in the LAN load's turn 144, WalkEnd's run
    /// first; `World::regions_reloaded`).
    pub(crate) fn step_regions(&mut self, vm: &mut Vm, h: u32) {
        self.note_block(h);
        let Some((x, y)) = self.unit(h).map(|u| (u.x, u.y)) else { return };
        let mut regions: Vec<u32> = self.region_inside.keys().copied().collect();
        regions.sort_unstable();
        if !self.regions_reloaded {
            regions.reverse();
        }
        let mut changes: Vec<(u32, bool)> = Vec::new();
        for region in regions {
            let inside = self.region(region).is_some_and(|r| r.contains(x, y));
            let Some(list) = self.region_inside.get_mut(&region) else { continue };
            let was = list.contains(&h);
            if inside == was {
                continue;
            }
            if inside {
                list.push(h);
            } else {
                list.retain(|&u| u != h);
            }
            changes.push((region, inside));
        }
        changes.sort_by_key(|&(_, inside)| inside);
        for (region, inside) in changes {
            log::debug!("step region: {h} {} {region} at step {} clock {:.6}", if inside { "enters" } else { "leaves" }, self.step_index + self.step_range.0 as u64, f32::from_bits(self.step_clocks.get(self.step_range.0).copied().unwrap_or(0)));
            let event_id = if inside { crate::event_ids::EVENT_GAME_ENTER_REGION } else { crate::event_ids::EVENT_GAME_LEAVE_REGION };
            let regs: Vec<(u32, Option<u32>)> = self
                .events
                .iter()
                .filter_map(|&e| match self.handles.get(e) {
                    Some(Obj::Event(EventReg { kind: k @ EventKind::EnterRegion { region: r, .. }, .. })) if inside && *r == region => Some((e, event_filter(k))),
                    Some(Obj::Event(EventReg { kind: k @ EventKind::LeaveRegion { region: r, .. }, .. })) if !inside && *r == region => Some((e, event_filter(k))),
                    _ => None,
                })
                .collect();
            for (e, filter) in regs {
                if let Some(f) = filter.filter(|&f| f != 0) {
                    let saved = self.enum_ctx;
                    self.enum_ctx.filter_unit = h;
                    let ok = self.eval_boolexpr(vm, f);
                    self.enum_ctx = saved;
                    if !ok {
                        continue;
                    }
                }
                let ctx = EventCtx { unit: h, region, event_id, ..Default::default() };
                match self.step_region_events.iter_mut().find(|(r, _)| *r == e) {
                    Some((_, q)) => q.push(ctx),
                    None => self.step_region_events.push((e, vec![ctx])),
                }
            }
        }
    }

    /// The step's region events, after it: each registration's timer in the order
    /// started, its queued events in turn, those of units gone left out
    /// (`FUN_6f2777c0`).  Orders given there are given between steps (their walks'
    /// old paths going at the next, `Tags::player_move_issued`); what they release at
    /// once goes as the step's tick ends, returned for then.
    pub(crate) fn run_step_region_events(&mut self, vm: &mut Vm) -> Vec<u32> {
        let doomed = self.tags.doomed.len();
        let after = std::mem::replace(&mut self.after_steps, true);
        log::debug!("step triggers at {:.3}: {:?}", self.time, self.step_region_events.iter().map(|(e, q)| (*e, q.iter().map(|c| c.unit).collect::<Vec<_>>())).collect::<Vec<_>>());
        for (e, queue) in std::mem::take(&mut self.step_region_events) {
            for ctx in queue {
                if self.unit(ctx.unit).is_some() {
                    self.fire_registrations(vm, ctx, vec![e], false);
                }
            }
        }
        self.burst_ends();
        self.after_steps = after;
        let n = self.tags.doomed.len();
        self.tags.doomed.split_off(doomed.min(n))
    }

    /// A unit come into another in-range search block (`World::detection_look`): noted
    /// with the next count, as it goes into that block's list.
    pub(crate) fn note_block(&mut self, h: u32) {
        let Some(origin) = self.pathing.as_ref().map(|p| p.origin) else { return };
        let Some(u) = self.unit(h) else { return };
        let b = (((u.y - u.collision - origin[1]) / 256.0).floor() as i32, ((u.x - u.collision - origin[0]) / 256.0).floor() as i32);
        if u.extra.block_entry.is_some_and(|e| e.0 == b) {
            return;
        }
        self.block_serial += 1;
        let n = self.block_serial;
        if let Some(u) = self.unit_mut(h) {
            u.extra.block_entry = Some((b, n));
        }
    }

    /// Starts keeping who is inside a region, if not yet kept.
    pub(crate) fn watch_region(&mut self, region: u32) {
        if self.region_inside.contains_key(&region) {
            return;
        }
        let Some(r) = self.region(region) else { return };
        let now: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| r.contains(u.x, u.y))).collect();
        self.region_inside.insert(region, now);
    }

    /// Region enter and leave events, and units coming in range: each moment, the
    /// units now inside each watched region against those inside at the last; a region
    /// first watched takes those already inside without events.  Only moving counts
    /// (measured: units made inside enter; dying, being removed, or hidden there
    /// leaves nothing, and shown again enters nothing).  The engine's walkers are told
    /// in their steps (`World::step_regions`), so here only what else moved them.
    fn update_region_events(&mut self, vm: &mut Vm) {
        let mut regions: Vec<u32> = Vec::new();
        let mut ranges: Vec<(u32, u32, f32)> = Vec::new();
        for &e in &self.events {
            match self.handles.get(e) {
                Some(Obj::Event(EventReg { kind: EventKind::EnterRegion { region, .. } | EventKind::LeaveRegion { region, .. }, .. })) => {
                    if !regions.contains(region) {
                        regions.push(*region);
                    }
                }
                Some(Obj::Event(EventReg { kind: EventKind::UnitInRange { unit, range, .. }, .. })) => ranges.push((e, *unit, *range)),
                _ => {}
            }
        }
        let present = |w: &World, h: u32| w.unit(h).is_some();
        for region in regions {
            let Some(r) = self.region(region) else { continue };
            let now: Vec<u32> = self.unit_order.iter().copied().filter(|&h| present(self, h) && self.unit(h).is_some_and(|u| r.contains(u.x, u.y))).collect();
            let Some(before) = self.region_inside.insert(region, now.clone()) else { continue };
            for &h in now.iter().filter(|h| !before.contains(h)) {
                let ctx = EventCtx { unit: h, region, event_id: crate::event_ids::EVENT_GAME_ENTER_REGION, ..Default::default() };
                self.fire(vm, ctx, move |_, k| matches!(k, EventKind::EnterRegion { region: r, .. } if *r == region));
            }
            let left: Vec<u32> = before.iter().copied().filter(|&h| !now.contains(&h) && self.unit(h).is_some()).collect();
            for h in left {
                let ctx = EventCtx { unit: h, region, event_id: crate::event_ids::EVENT_GAME_LEAVE_REGION, ..Default::default() };
                self.fire(vm, ctx, move |_, k| matches!(k, EventKind::LeaveRegion { region: r, .. } if *r == region));
            }
        }
        for (e, center, range) in ranges {
            let Some((cx, cy)) = self.unit(center).filter(|u| !u.dead).map(|u| (u.x, u.y)) else {
                self.in_range.remove(&e);
                continue;
            };
            let now: Vec<u32> = self.unit_order.iter().copied().filter(|&h| h != center && self.unit(h).is_some_and(|u| !u.dead && (u.x - cx).hypot(u.y - cy) <= range)).collect();
            let before = self.in_range.insert(e, now.clone()).unwrap_or_default();
            for &h in now.iter().filter(|h| !before.contains(h)) {
                let ctx = EventCtx { unit: h, event_id: IN_RANGE_EVENT_ID, ..Default::default() };
                self.fire_registrations(vm, ctx, vec![e], true);
            }
        }
    }

    pub fn fire(&mut self, vm: &mut Vm, ctx: EventCtx, pred: impl Fn(&World, &EventKind) -> bool) {
        let regs: Vec<u32> = self.events.iter().copied().filter(|&e| matches!(self.handles.get(e), Some(Obj::Event(r)) if pred(self, &r.kind))).collect();
        self.fire_registrations(vm, ctx, regs, true);
    }

    /// `fire_registrations` for the engine's other modules.
    pub(crate) fn fire_registrations_pub(&mut self, vm: &mut Vm, ctx: EventCtx, regs: Vec<u32>) {
        self.fire_registrations(vm, ctx, regs, true);
    }

    /// Runs the triggers of these event registrations whose filters and conditions pass.
    fn fire_registrations(&mut self, vm: &mut Vm, ctx: EventCtx, regs: Vec<u32>, filters: bool) {
        let regs: Vec<(u32, Option<u32>)> = regs
            .into_iter()
            .filter_map(|e| match self.handles.get(e) {
                Some(Obj::Event(r)) => Some((r.trigger, event_filter(&r.kind))),
                _ => None,
            })
            .collect();
        for (trig, filter) in regs {
            if !self.trigger(trig).is_some_and(|t| t.enabled) {
                continue;
            }
            // A registration's filter sees the unit as GetFilterUnit (a finished
            // training's the unit trained).
            if let Some(f) = filter.filter(|&f| filters && f != 0) {
                let saved = self.enum_ctx;
                self.enum_ctx.filter_unit = if ctx.event_id == crate::event_ids::EVENT_PLAYER_UNIT_TRAIN_FINISH { ctx.target_unit } else { ctx.unit };
                let ok = self.eval_boolexpr(vm, f);
                self.enum_ctx = saved;
                if !ok {
                    continue;
                }
            }
            let mut c = ctx.clone();
            c.trigger = trig;
            self.count_fired(trig);
            let saved = std::mem::replace(&mut self.ctx, c.clone());
            let pass = self.trigger_evaluate(vm, trig);
            self.ctx = saved;
            if pass {
                // (An execution from an event queues its actions, `FUN_6f298250`, taking
                // a count of the property module's; TriggerExecute's runs them at once and
                // takes none: read, the Day trigger at the melee setup's 8:00, not the
                // setup's own.)
                self.tags.bump_prop(1, "texe");
                self.trigger_execute(vm, trig, c);
            }
        }
    }

    // ---- time ----

    /// Advances game time: timers, sleeping threads, and time-based events.
    /// Rescue (CAbilityRescuable): a unit rescuable by a player, or owned by a player
    /// rescuable by it (ALLIANCE_RESCUABLE), raises EVENT_PLAYER_UNIT_RESCUED once one of
    /// that player's units comes within its rescue range (384 unless set); Blizzard.j
    /// then changes its owner.
    fn update_rescue(&mut self) {
        const ALLIANCE_RESCUABLE: usize = 8;
        let mut rescued = Vec::new();
        // Each owner's rescuers by alliance, and the units that could rescue.
        let masks: Vec<u16> = (0..self.players.len()).map(|o| (0..PLAYER_COUNT).filter(|&p| self.players[o].alliances[p][ALLIANCE_RESCUABLE]).fold(0, |m, p| m | 1 << p)).collect();
        let mut rescuers: Option<Vec<(u32, u8, f32, f32, f32)>> = None;
        for &h in &self.unit_order {
            let Some(u) = self.unit(h).filter(|u| !u.dead) else { continue };
            let by = u.extra.rescuable_by | masks.get(u.owner as usize).copied().unwrap_or(0);
            if by == 0 {
                continue;
            }
            let range = if u.extra.rescue_range > 0.0 { u.extra.rescue_range } else { 384.0 };
            let all = rescuers.get_or_insert_with(|| self.unit_order.iter().filter_map(|&r| self.unit(r).filter(|ru| !ru.dead && !ru.hidden).map(|ru| (r, ru.owner, ru.x, ru.y, ru.collision))).collect());
            let rescuer = all.iter().find(|&&(_, o, x, y, c)| o != u.owner && by & (1 << o) != 0 && (x - u.x).hypot(y - u.y) <= range + u.collision + c).map(|r| r.0);
            if let Some(r) = rescuer {
                rescued.push((h, r));
            }
        }
        for (h, r) in rescued {
            if let Some(u) = self.unit_mut(h) {
                u.extra.rescuable_by = 0;
            }
            use crate::event_ids::*;
            self.queue_unit_event(h, EVENT_PLAYER_UNIT_RESCUED, EVENT_UNIT_RESCUED, EventCtx { other_unit: r, ..Default::default() });
        }
    }

    /// A checksum of the game's state for network games to compare: the units' places
    /// and life, the players' states, and the random generator.
    pub fn checksum(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x100_0000_01b3);
        };
        for &u in &self.unit_order {
            if let Some(x) = self.unit(u) {
                mix(u as u64);
                mix(x.x.to_bits() as u64);
                mix(x.y.to_bits() as u64);
                mix(x.life.to_bits() as u64);
            }
        }
        for p in &self.players {
            let mut s: Vec<(&i32, &i32)> = p.state.iter().collect();
            s.sort();
            for (k, v) in s {
                mix(*k as u64);
                mix(*v as u64);
            }
        }
        mix(self.rng.state());
        h
    }

    /// An AI walking distance, remembered for 30 game seconds.
    pub(crate) fn ai_walk(&self, kind: u32, from: (f32, f32), to: (f32, f32), radius: f32, f: impl FnOnce() -> f32) -> f32 {
        let key = [kind, from.0.to_bits(), from.1.to_bits(), to.0.to_bits(), to.1.to_bits(), radius.to_bits()];
        if let Some(&(at, len)) = self.ai_walks.borrow().get(&key) {
            if self.time - at < 30.0 {
                return len;
            }
        }
        let len = f();
        let mut walks = self.ai_walks.borrow_mut();
        if walks.len() > 20000 {
            let now = self.time;
            walks.retain(|_, v| now - v.0 < 30.0);
        }
        walks.insert(key, (self.time, len));
        len
    }

    /// Runs `f`, adding its time to a W3PROF entry when profiling.
    pub(crate) fn prof_time<T>(&self, name: &'static str, f: impl FnOnce() -> T) -> T {
        if self.profile.is_none() {
            return f();
        }
        let t0 = std::time::Instant::now();
        let r = f();
        *self.prof_cells.borrow_mut().entry(name).or_insert(0.0) += t0.elapsed().as_secs_f64();
        r
    }

    /// Queues a unit event to fire with the VM (see `queued_events`).
    pub fn queue_unit_event(&mut self, unit: u32, player_event: i32, unit_event: i32, ctx: EventCtx) {
        self.queued_events.push((unit, player_event, unit_event, ctx));
    }

    pub fn flush_events(&mut self, vm: &mut Vm) {
        for (ctx, regs) in std::mem::take(&mut self.queued_region_events) {
            self.fire_registrations(vm, ctx, regs, false);
        }
        for (unit, pe, ue, ctx) in std::mem::take(&mut self.queued_events) {
            self.fire_unit_pair(vm, unit, pe, ue, ctx);
        }
        for h in std::mem::take(&mut self.cancelled_constructions) {
            self.uncover_mine(vm, h);
            crate::natives::units::remove_unit(self, h);
        }
    }

    /// The game's clocks carried on to `ms` of game time, as a loaded save of the
    /// original's goes on from its own (read: Mafarazzo TD's LAN load saved again at its
    /// turn 77, game time 61400, its main clock 61.379482, the engine's sum of ticks
    /// to then): the game's time, the engine's main clock at its tick, and the movement
    /// steps all taken to then on the agent queue (their dues summed by the engine's
    /// addition, the next due and count as the game's own would have them).
    pub(crate) fn carry_clocks_to(&mut self, ms: u32) {
        self.plan_steps(0, ms as i64);
        self.step_clocks.clear();
        self.step_agent.clear();
        self.step_ticks.clear();
        self.step_wraps.clear();
        self.wrap_step = None;
        self.game_ms = ms;
        self.time_exact = ms as f64 / 1000.0;
        self.time = self.time_exact as f32;
        let first = (ms as i64 + 4).div_euclid(5);
        let (c, w) = self.main_clock_at(first);
        (self.tags.clock, self.tags.clock_wraps, self.clock_wraps) = (c, w, w);
        self.tick_clocks = (first, vec![c]);
        self.tick_wraps = vec![w];
    }


    /// This tick's main clock ticks and movement steps.  The engine's main clock moves
    /// by 0.005s ticks; the movement steps are a timer every 0.03s on the agent queue,
    /// which runs one tick ahead of the main clock: while the main clock stands at a
    /// tick, the agent queue is brought to the next tick's clock, its events due by
    /// then taking place in time order (read: the agent queue's clock written to the
    /// main clock's next value at each tick, and to its events' times as they fire,
    /// 10.019943 between 10.019320 and 10.024319).  So step k, due at the sum of k
    /// 30ms, is taken at the last tick whose clock is short of it, and moves units by
    /// that tick's clock (read: step 2468, due 74.037529, at tick 14813, 74.037521;
    /// step 4390, due 131.695175, at tick 26351, the clock of 26352 its due); as the
    /// main clock trails the agent queue's more, a step comes
    /// a tick later from about 35 seconds in (read: step 1164 at main tick 6985, not
    /// 6984).  A tick of the game holds the engine's ticks that start within it (read:
    /// step 1223, taken at main tick 7339, in the turn of ticks 7320 to 7339).
    ///
    /// As the main clock reaches 300 seconds it and the agent queue's clock are set
    /// back by 300 (`motion::WRAP`), and so are the agent queue's events then due: a
    /// step due after is taken by the clock set back, its due set back, and the next
    /// counted from it; the dues and placings kept are set back as the first step
    /// after begins (`World::wrap_clocks`).
    fn plan_steps(&mut self, before_ms: i64, end_ms: i64) {
        let first = (before_ms + 4).div_euclid(5);
        let last = (end_ms + 4).div_euclid(5) - 1;
        let mut clocks = Vec::new();
        let mut wraps = Vec::new();
        for t in first..=last + 1 {
            let (c, w) = self.main_clock_at(t);
            clocks.push(c);
            wraps.push(w);
        }
        let abs = |c: u32, w: u32| f32::from_bits(c) as f64 + w as f64 * 300.0;
        let base = self.clock_wraps;
        self.step_clocks.clear();
        self.step_agent.clear();
        self.step_ticks.clear();
        self.step_wraps.clear();
        self.wrap_step = None;
        self.step_base = self.last_step_clock;
        self.step_index = self.steps_total;
        // The step's due in its base: the kept one's until set back.
        let mut due_wraps = base;
        while !(abs(clocks[clocks.len() - 1], wraps[wraps.len() - 1]) < abs(self.agent_step, due_wraps)) {
            let s = self.agent_step;
            let at = abs(s, due_wraps);
            let t = (first..=last).rev().find(|&t| abs(clocks[(t - first) as usize], wraps[(t - first) as usize]) < at).unwrap_or(first);
            let (c, w) = (clocks[(t - first) as usize], wraps[(t - first) as usize]);
            let s = if w > due_wraps {
                due_wraps = w;
                crate::efloat::sub(s, crate::motion::WRAP)
            } else {
                s
            };
            log::trace!("step clocks {:.6} {:.6}", f32::from_bits(c), f32::from_bits(s));
            self.step_clocks.push(c);
            self.step_agent.push(s);
            self.step_ticks.push(t);
            self.step_wraps.push(w);
            self.last_step_clock = c;
            self.agent_step = crate::efloat::add(s, crate::motion::STEP);
        }
        // The clocks set back in this tick: at its first step after, or at its end.
        if let Some(i) = wraps.iter().position(|&w| w > base) {
            let k = self.step_wraps.iter().position(|&w| w > base).unwrap_or(self.step_clocks.len());
            self.wrap_step = Some((k, crate::efloat::add(clocks[i], crate::motion::WRAP)));
            if due_wraps == base {
                self.agent_step = crate::efloat::sub(self.agent_step, crate::motion::WRAP);
            }
        }
        self.steps = self.step_clocks.len() as u32;
        self.steps_total += self.steps as u64;
        // (Provisional: objects made in the tick are stamped with its start's clock,
        // read for forces made by a timer at 2 seconds, 1.9999981, main tick 400.)
        self.tags.clock = clocks.first().copied().unwrap_or(0);
        self.tags.clock_wraps = wraps.first().copied().unwrap_or(0);
        self.tick_clocks = (first, clocks);
        self.tick_wraps = wraps;
    }

    /// The main clock (its single's bits) at a moment of this tick, its 5 ms tick's.
    /// The main clock at main tick `t` (seconds since the game began), within the
    /// tick's clocks.
    pub(crate) fn tick_main(&self, t: i64) -> Option<f64> {
        self.tick_abs(usize::try_from(t - self.tick_clocks.0).ok()?)
    }

    /// The main clock at the tick of player `p`'s AI thread running now.
    pub(crate) fn ai_tick_main(&self, p: u8) -> Option<f64> {
        self.ai.get(&p).and_then(|s| self.tick_main((s.clock as f64 * 200.0).round() as i64))
    }

    /// The main clock at which an AI thread due at `due` stops the walkers it orders: that
    /// of the first tick whose main clock is past the due less a tick (read: Twisted
    /// Meadows' human computer's harvest pass due 35.0999985 stopping a peasant walking
    /// home at tick 7021's clock, a fifth of a step past tick 7020's; its build order due
    /// 48.0999985 stopping its builder at tick 9622's, two ticks past the one the due
    /// rounds to; its passes due 2.0999999 to 7.0999999 and its build order due 18.1 at
    /// the ticks they round to, the main clock not yet lagging a tick behind the game's
    /// time; provisional: read only so).
    pub(crate) fn clock_at_thread(&self, due: f32) -> Option<u32> {
        let past = crate::efloat::sub(due.to_bits(), crate::motion::TICK);
        let clocks = &self.tick_clocks.1;
        clocks.iter().copied().find(|&c| f32::from_bits(past) < f32::from_bits(c)).or_else(|| clocks.last().copied())
    }

    pub(crate) fn clock_at_time(&self, t: f32) -> Option<u32> {
        let k = (t as f64 * 200.0).round() as i64;
        let (first, clocks) = (&self.tick_clocks.0, &self.tick_clocks.1);
        clocks.get(usize::try_from(k - *first).ok()?).copied()
    }

    /// The main clock at a tick (0 before the first), from the last read on, and the
    /// times it has been set back by then.
    fn main_clock_at(&mut self, t: i64) -> (u32, u32) {
        if t <= 0 {
            return (0, 0);
        }
        if t < self.main_clock.0 {
            self.main_clock = (0, 0);
            self.main_wraps = 0;
        }
        while self.main_clock.0 < t {
            let mut c = crate::efloat::add(self.main_clock.1, crate::motion::TICK);
            if !(f32::from_bits(c) < f32::from_bits(crate::motion::WRAP)) {
                c = crate::efloat::sub(c, crate::motion::WRAP);
                self.main_wraps += 1;
            }
            self.main_clock = (self.main_clock.0 + 1, c);
        }
        (self.main_clock.1, self.main_wraps)
    }

    /// The time of day moved on to the main clock at this tick's main tick `tick` (its
    /// last, without), the listeners it passes firing then (`time_of_day_moved`; read:
    /// dawn's triggers after a turn's first step, before the walk ends of its second).
    /// It moves on by the main clock, which falls behind the game's time (read: the
    /// time of day's trigger at dusk and midnight in turns 2004 and 3207, where the main
    /// clock reaches 200 and 320 seconds, not 2001 and 3201), counted in f64 from where
    /// it was last set.
    pub(crate) fn time_of_day_to(&mut self, vm: &mut Vm, tick: Option<i64>) {
        let n = self.tick_clocks.1.len();
        let i = match tick {
            Some(t) => (t - self.tick_clocks.0).clamp(0, n as i64 - 1).max(0) as usize,
            None => n.saturating_sub(1),
        };
        let clock = self.tick_abs(i).unwrap_or(self.time_exact);
        let moved = clock - self.time_of_day_clock;
        if moved <= 0.0 {
            return;
        }
        self.time_of_day_clock = clock;
        if self.time_of_day_suspended {
            return;
        }
        let hours = self.misc_f32("DayHours", 24.0) as f64;
        let rate = hours / self.misc_f32("DayLength", 480.0) as f64 * self.time_of_day_scale as f64;
        if self.time_of_day_exact as f32 != self.time_of_day {
            self.time_of_day_exact = self.time_of_day as f64;
        }
        let old = self.time_of_day;
        self.time_of_day_exact = (self.time_of_day_exact + moved * rate) % hours;
        self.time_of_day = self.time_of_day_exact as f32;
        let new = self.time_of_day;
        self.time_of_day_moved(vm, old, new, false);
    }

    /// The timed releases falling due by the main clock at this tick's main tick `tick`,
    /// freed as the step there begins (read: the objects of a change between day and
    /// night freed after a turn's first step, before an order given at its second).
    /// The computers' AI threads, then the structures' alarms, due by this tick's main
    /// tick `tick` run as the movement steps reach it (`World::ai_threads_to`,
    /// `World::alarms_to`).
    pub(crate) fn ai_threads_to_tick(&mut self, tick: Option<i64>) {
        let n = self.tick_clocks.1.len();
        let i = match tick {
            Some(t) => (t - self.tick_clocks.0).clamp(0, n as i64 - 1).max(0) as usize,
            None => n.saturating_sub(1),
        };
        if let Some(now) = self.tick_abs(i) {
            self.blight_checks_to(now);
            // (The threads' dues are game time, the tick's 5 ms each: `World::ai_tick_of`;
            // those due at a step's own tick run after its movement,
            // `World::ai_threads_at_tick`.)
            let t = self.tick_clocks.0 + i as i64;
            let before = if tick.is_some() { t - 1 } else { t };
            self.ai_threads_to((before as f64 * 0.005) as f32, Some(t));
            self.alarms_to(now);
            self.build_ends_to(now);
            self.captain_checks_to(now);
        }
    }

    /// The AI threads due at a movement step's own main tick, run after its movement
    /// (read: Forestwalk's undead computer's peon_assignment, due at the main tick
    /// 17.098131 with turn 172's first step, drawing after the step's walk end had
    /// drawn a wanderer's wait; the wanderer's due then 23.467, as the original's).
    /// Their orders' objects go with the step's walk ends', after them (read: turn
    /// 172's first step, a wanderer's walk end's tree freed before the computer's
    /// harvest order's seven, which took none of its slots).
    pub(crate) fn ai_threads_at_tick(&mut self, tick: Option<i64>) {
        if let Some(t) = tick {
            let held = std::mem::take(&mut self.tags.issued);
            self.ai_threads_to((t as f64 * 0.005) as f32, Some(t));
            for s in std::mem::replace(&mut self.tags.issued, held) {
                self.tags.release_in_step(s);
            }
        }
    }

    pub(crate) fn timed_frees_to(&mut self, tick: Option<i64>) {
        let n = self.tick_clocks.1.len();
        let i = match tick {
            Some(t) => (t - self.tick_clocks.0).clamp(0, n as i64 - 1).max(0) as usize,
            None => n.saturating_sub(1),
        };
        if let Some(now) = self.tick_abs(i) {
            self.tags.free_timed(self.steps_free_until.map_or(now, |c| now.min(c)));
        }
    }

    /// A kept clock reading (a due on the agent queue, a placing) in seconds since the
    /// game began.
    pub fn kept_abs(&self, v: u32) -> f64 {
        f32::from_bits(v) as f64 + self.clock_wraps as f64 * 300.0
    }

    /// This tick's step `k`'s main clock and agent due in seconds since the game began.
    pub fn step_abs(&self, k: usize) -> Option<(f64, f64)> {
        let w = *self.step_wraps.get(k)? as f64 * 300.0;
        Some((f32::from_bits(*self.step_clocks.get(k)?) as f64 + w, f32::from_bits(*self.step_agent.get(k)?) as f64 + w))
    }

    /// This tick's main tick `i` (from its first) in seconds since the game began.
    pub fn tick_abs(&self, i: usize) -> Option<f64> {
        Some(f32::from_bits(*self.tick_clocks.1.get(i)?) as f64 + *self.tick_wraps.get(i)? as f64 * 300.0)
    }

    /// The steps of this tick an event on the agent queue due at `at` (kept) falls
    /// after.
    pub fn steps_before(&self, at: u32) -> usize {
        let at = self.kept_abs(at);
        (0..self.step_agent.len()).filter(|&k| self.step_abs(k).is_some_and(|(_, a)| a < at)).count()
    }

    /// The main tick in which an event due at `at` (kept) on the agent queue takes
    /// place: the last of this tick's whose clock is short of it (the first, if none),
    /// or none if it falls due after this tick.
    pub fn agent_tick(&self, at: u32) -> Option<i64> {
        let (first, clocks) = &self.tick_clocks;
        let at = self.kept_abs(at);
        if clocks.is_empty() || self.tick_abs(clocks.len() - 1).is_some_and(|c| c < at) {
            return None;
        }
        Some((0..clocks.len() - 1).rev().find(|&k| self.tick_abs(k).is_some_and(|c| c < at)).map_or(*first, |k| first + k as i64))
    }

    /// The clocks kept set back with the main clock's (`plan_steps`), as the first step
    /// after it begins: the walkers' placings, the agent queue's dues (a wanderer's
    /// next walk, a worker's time in a mine or at its tree, its trip's timer), the last
    /// step's clock, and the wanderers' orders yet to come in this tick (`due`).
    pub(crate) fn wrap_clocks(&mut self, due: &mut [(usize, u32, u32)]) {
        let Some((k, old)) = self.wrap_step.take() else { return };
        let back = |v: u32| crate::efloat::sub(v, crate::motion::WRAP);
        self.clock_wraps += 1;
        if k >= self.step_clocks.len() {
            self.last_step_clock = back(self.last_step_clock);
        }
        self.step_base = back(self.step_base);
        for e in due.iter_mut() {
            e.1 = back(e.1);
        }
        let units: Vec<u32> = self.unit_order.clone();
        for h in units {
            let chop = self.unit(h).and_then(|u| u.extra.gold_run.as_ref()).and_then(|r| match r.phase {
                crate::goldrun::Phase::Chopping(_) => Some(r.chop_start),
                _ => None,
            });
            let fell = chop.and_then(|start| self.fells_at(h, start, Some(old)));
            let chop = chop.map(|start| self.chopped_at(h, start, Some(old)));
            let Some(u) = self.unit_mut(h) else { continue };
            if let Some(m) = u.extra.mover.as_mut() {
                m.placed_at = back(m.placed_at);
            }
            if let Some(w) = u.extra.wander_at.as_mut() {
                *w = back(*w);
            }
            if let Some(r) = u.extra.gold_run.as_mut() {
                if let Some(t) = r.timer_due.as_mut() {
                    *t = back(*t);
                }
                r.chop_start = back(r.chop_start);
                match &mut r.phase {
                    crate::goldrun::Phase::InMine(at) => *at = back(*at),
                    crate::goldrun::Phase::Chopping(at) => {
                        *at = chop.unwrap_or(back(*at));
                        if r.fells_at.is_some() {
                            r.fells_at = fell;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    pub fn tick(&mut self, vm: &mut Vm, dt: f32) {
        self.render_walks.clear();
        self.render_missiles.clear();
        self.tags.turn();
        self.tick_inner(vm, dt);
        // What was released during the turn goes at its end (its destruction falls due
        // within the same frame), after what fell due during it, by the main clock.
        let now = self.tick_abs(self.tick_clocks.1.len().saturating_sub(1)).unwrap_or(self.time_exact);
        self.tags.free_due(now);
        self.looks_after_deaths();
        self.last_tick_payouts(vm);
        // A structure's watch falling due in the game's first tick begins after that
        // tick's releases (read: Twisted Meadows' night elf computer's, due 0.081, its
        // `` `pil `` after the setup's paths and the game's first timer freed, over LAN
        // with the original; provisional: why).
        if self.tick_clocks.0 == 0 && !self.first_tick_done {
            self.first_tick_done = true;
            let n = self.tick_clocks.1.len();
            let at = n.checked_sub(2).and_then(|i| self.tick_abs(i)).unwrap_or(self.time as f64);
            self.alarms_to(at);
        }
    }

    fn tick_inner(&mut self, vm: &mut Vm, dt: f32) {
        self.after_steps = false;
        self.tech_cache.borrow_mut().clear();
        crate::natives::units::finish_removals(self);
        self.settle_paid_builds();
        // W3PROF: time per subsystem, printed every 60 game seconds.
        macro_rules! prof {
            ($w:expr, $name:expr, $e:expr) => {{
                let _z = crate::zones::zone($name);
                if $w.profile.is_some() {
                    let t0 = std::time::Instant::now();
                    let r = $e;
                    *$w.profile.as_mut().unwrap().entry($name).or_insert(0.0) += t0.elapsed().as_secs_f64();
                    r
                } else {
                    $e
                }
            }};
        }
        if self.profile.is_none() && std::env::var("W3PROF").is_ok() {
            self.profile = Some(HashMap::default());
        }
        if let Some(p) = self.profile.as_mut() {
            p.insert("find_target", self.prof_find.get());
            for (k, v) in self.prof_cells.borrow().iter() {
                p.insert(k, *v);
            }
            if let Some(pm) = self.pathing.as_ref() {
                let (calls, expanded, capped) = pm.search_stats();
                p.insert("searches(k)", calls as f64 / 1000.0);
                p.insert("expanded(M)", expanded as f64 / 1e6);
                p.insert("capped(k)", capped as f64 / 1000.0);
                let (hits, misses) = pm.memo_stats();
                p.insert("memo_hits(k)", hits as f64 / 1000.0);
                p.insert("memo_misses(k)", misses as f64 / 1000.0);
            }
            if (self.time / 5.0).floor() != ((self.time + dt) / 5.0).floor() {
                let mut v: Vec<(&&str, &f64)> = p.iter().collect();
                v.sort_by(|a, b| b.1.total_cmp(a.1));
                log::info!("profile at {:.0}s: {}", self.time, v.iter().take(40).map(|(k, t)| format!("{k} {:.2}s", t)).collect::<Vec<_>>().join(", "));
            }
        }
        // The engine's clocks are planned from the time in whole milliseconds (the f64
        // time drifts by a part of one, enough to move a step across a tick in time).
        let dt_ms = (dt as f64 * 1000.0).round() as u32;
        self.plan_steps(self.game_ms as i64, (self.game_ms + dt_ms) as i64);
        self.restart_aura_buff_timers();
        // Counted in f64 and read as f32: f32 adding 0.02s drifts, by seconds in an hour.
        self.time_exact = self.time_exact.max(self.time as f64) + dt as f64;
        self.time = self.time_exact as f32;
        self.tick_dt = dt;
        self.game_ms = self.game_ms.wrapping_add(dt_ms);
        self.steps_free_until = self.first_missile_point(dt);
        self.plan_mana_listeners(dt);
        self.camera.update(dt);
        // A camera following a unit keeps its target on it.
        if let Some((u, ox, oy)) = self.camera.follow {
            match self.unit(u) {
                Some(unit) => {
                    // With orientation the offset is the unit's own, turned with it, and
                    // the view looks the way it faces (FUN_6f35f3a0 with the controller's +0x48).
                    let (ox, oy) = if self.camera.follow_orient {
                        let a = unit.facing.to_radians();
                        (ox * a.cos() - oy * a.sin(), ox * a.sin() + oy * a.cos())
                    } else {
                        (ox, oy)
                    };
                    let (x, y, facing) = (unit.x + ox, unit.y + oy, unit.facing);
                    self.camera.x = x;
                    self.camera.y = y;
                    if self.camera.follow_orient {
                        self.camera.set_field(crate::camera::FIELD_ROTATION, facing, 0.0);
                    }
                }
                None => self.camera.follow = None,
            }
        }
        prof!(self, "update_text_tags", self.update_text_tags(dt));
        prof!(self, "update_blight", self.update_blight(dt));
        prof!(self, "update_mines", self.update_mines());
        self.haunted_mine_payouts(vm, dt);
        // Once a second, the art upgrades show (CAbilitySpiked, CAbilityReinforce).
        if (self.time - dt).floor() != self.time.floor() {
            self.update_upgrade_art();
        }
        prof!(self, "update_moon_wells", self.update_moon_wells());
        prof!(self, "update_forms", self.update_forms(dt));
        prof!(self, "update_deformations", self.update_deformations(dt));
        prof!(self, "update_cargo", self.update_cargo(vm));
        prof!(self, "update_morphs", self.update_morphs(dt));
        prof!(self, "update_autocast", self.update_autocast(dt));
        self.update_cannibalize(dt);
        prof!(self, "update_periodic_attacks", self.update_periodic_attacks(vm, dt));
        prof!(self, "update_devoured", self.update_devoured(vm, dt));
        prof!(self, "update_undead_auras", self.update_undead_auras(vm, dt));
        prof!(self, "update_permanent_immolation", self.update_permanent_immolation(vm, dt));
        prof!(self, "update_corpse_makers", self.update_corpse_makers(dt));
        // A turn's first movement step comes before its logic (traced in the original:
        // a wanderer's order is given after it, a walk's end found in it handled then).
        { let _z = crate::zones::zone("t train"); self.train_before_steps(vm, dt); }
        self.update_wander(true);
        self.plan_detection_looks(dt);
        self.plan_aura_scans(dt);
        { let _z = crate::zones::zone("t first_steps"); self.first_steps(vm); }
        self.step_range = (1, self.step_clocks.len());
        prof!(self, "update_wander", self.update_wander(false));
        { let _z = crate::zones::zone("t step_walkers"); self.step_walkers(vm); }
        self.after_steps = true;
        prof!(self, "computer_idle_workers", self.computer_idle_workers(dt));
        prof!(self, "update_guards", self.update_guards());
        prof!(self, "update_creep_sleep", self.update_creep_sleep(dt));
        prof!(self, "update_waygates", self.update_waygates());
        prof!(self, "update_mines_armed", self.update_mines_armed(vm));
        prof!(self, "update_swarms", self.update_swarms());
        prof!(self, "update_tornadoes", self.update_tornadoes(vm, dt));
        prof!(self, "update_factories", self.update_factories(dt));
        prof!(self, "update_incinerations", self.update_incinerations(vm));
        prof!(self, "update_volcanoes", self.update_volcanoes(vm, dt));
        prof!(self, "update_spell_watch", self.update_spell_watch());
        prof!(self, "update_ai_timers", self.update_ai_timers());
        for (u, slot, target) in std::mem::take(&mut self.ai_item_uses) {
            let (x, y) = self.widget_pos(target).unwrap_or((0.0, 0.0));
            self.use_item(vm, u, slot, target, x, y);
        }
        let now = self.time;
        let due: Vec<(f32, u32, u32)> = self.pending_entangles.iter().copied().filter(|e| e.0 <= now).collect();
        self.pending_entangles.retain(|e| e.0 > now);
        for (_, caster, mine) in due {
            self.entangle(caster, mine, false);
        }
        let landing: Vec<_> = self.pending_infernos.iter().copied().filter(|e| e.0 <= now).collect();
        self.pending_infernos.retain(|e| e.0 > now);
        for (_, caster, a, lvl, x, y, infernal) in landing {
            if let Some(u) = self.unit_mut(infernal) {
                u.paused = false;
            }
            self.inferno_impact(vm, caster, a, lvl, x, y);
        }
        let landing: Vec<_> = self.pending_mirrors.iter().copied().filter(|e| e.0 <= now).collect();
        self.pending_mirrors.retain(|e| e.0 > now);
        for (_, caster, a, lvl) in landing {
            self.mirror_land(caster, a, lvl);
        }
        self.update_impales(vm);
        // TimerDialogSetRealTimeRemaining counts down in the dialog itself.
        self.handles.for_kind_mut(crate::types::kind::TIMER_DIALOG, |_, o| {
            if let Obj::TimerDialog(d) = o {
                if let Some(t) = d.real_time.as_mut() {
                    *t -= dt;
                }
            }
        });
        if self.cinematic.scene.as_ref().is_some_and(|s| s.ends <= self.time) {
            self.cinematic.scene = None;
        }

        prof!(self, "update_food", self.update_food());
        prof!(self, "update_units", self.update_units(vm, dt));
        prof!(self, "update_region_events", self.update_region_events(vm));
        prof!(self, "regenerate", self.regenerate(dt));
        prof!(self, "update_buffs", self.update_buffs(vm, dt));
        prof!(self, "update_fires", self.update_fires(dt));
        prof!(self, "update_area_buffs", self.update_area_buffs(vm, dt));
        prof!(self, "update_traps", self.update_traps(vm));
        prof!(self, "update_splits", self.update_splits(dt));
        self.update_bolts(vm, dt);
        // Owls leave fallen trees.
        let standing: Vec<bool> = self.sentinels.iter().map(|s| self.is_tree_pub(s.tree)).collect();
        let fallen: Vec<u32> = self.sentinels.iter().zip(&standing).filter(|(_, ok)| !**ok).map(|(s, _)| s.effect).collect();
        let mut k = 0;
        self.sentinels.retain(|_| {
            k += 1;
            standing[k - 1]
        });
        for e in fallen {
            if let Some(Obj::Effect(x)) = self.handles.get_mut(e) {
                x.destroyed = true;
            }
        }
        prof!(self, "update_channels", self.update_channels(vm, dt));
        prof!(self, "update_ground_effects", self.update_ground_effects(vm, dt));
        prof!(self, "update_reincarnation", self.update_reincarnation(dt));
        prof!(self, "update_fog", self.update_fog(dt));
        prof!(self, "update_shops", self.update_shops(dt));
        // The AI's orders' objects that go with the tick's orders go at its end, before
        // what the tick makes next (traced: Forestwalk's computer's wake, its orders'
        // frees before the turn's `` `pil ``).
        let issued = self.tags.issued.len();
        self.ai_after_steps = true;
        prof!(self, "update_ai", self.update_ai(dt));
        self.ai_after_steps = false;
        for s in self.tags.issued.split_off(issued.min(self.tags.issued.len())) {
            self.tags.release(s);
        }
        // Structures' alarm watches, a computer's alone, after its AI (traced: the
        // undead computer's first watch's `` `pil `` after its AI's 0.1-second wake and
        // its orders' frees, in the same turn).
        { let _z = crate::zones::zone("t alarms"); self.alarms(dt); }
        for s in std::mem::take(&mut self.tags.tick_end) {
            self.tags.release(s);
        }
        self.ai_zeppelin_tick(vm);
        { let _z = crate::zones::zone("t sweep"); self.sweep_handles(vm, dt); }
        prof!(self, "update_rescue", self.update_rescue());
        { let _z = crate::zones::zone("t flush_events"); self.flush_events(vm); }

        // Timers.
        let mut expired = Vec::new();
        // (The timers alone, in handle order: walking every handle each step was most
        // of MiniRPG's step on a phone.)
        self.handles.for_kind_mut(crate::types::kind::TIMER, |id, o| {
            if let Obj::Timer(t) = o {
                if !t.running {
                    return;
                }
                t.remaining -= dt as f64;
                // A timer goes off on the first step after its time, what f32 leaves of
                // a step being no time (traced: Booty Bay's melee setup's 2-second timer
                // goes off in the turn after 2.0 seconds, as do events due exactly at a
                // turn's end; a 2-second timer read with another's elapsed shows 2.00, at
                // two decimals, in the original).
                if t.remaining < -1e-4 {
                    expired.push((t.remaining, t.seq, id, t.callback));
                    if t.periodic && t.timeout > 0.0 {
                        // A resumed run done, the timer goes on by its timeout.
                        t.period = t.timeout as f64;
                        t.remaining += t.timeout as f64;
                    } else {
                        t.running = false;
                        t.remaining = 0.0;
                    }
                }
            }
        });
        expired.sort_by_key(|e| e.2);
        { let _z = crate::zones::zone("t timers"); self.fire_timers(vm, expired); }

        { let _z = crate::zones::zone("t sleepers"); self.wake_sleepers(vm, dt); }

        { let _z = crate::zones::zone("t tod"); self.time_of_day_to(vm, None); }
        { let _z = crate::zones::zone("t state_events"); self.check_state_events(vm); }
    }

    /// The timers due by the turn's start, its time exactly at the last turn's end, go
    /// off as it starts, after its first main tick's mana listeners and blight checks
    /// and before its steps (read: Forestwalk's melee setup's 2-second timer's forces
    /// made at 1.999998 on the main clock, turn 21's first main tick, after the blight
    /// checks' four `` `rcm `` then and before its first step at 2.009998 freed a
    /// walk's path).
    pub(crate) fn timers_at_turn_start(&mut self, vm: &mut Vm) {
        let mut expired = Vec::new();
        // (The timers alone, in handle order.)
        self.handles.for_kind_mut(crate::types::kind::TIMER, |id, o| {
            if let Obj::Timer(t) = o {
                if !t.running || t.remaining > 1e-4 {
                    return;
                }
                expired.push((t.remaining, t.seq, id, t.callback));
                if t.periodic && t.timeout > 0.0 {
                    t.period = t.timeout as f64;
                    t.remaining += t.timeout as f64;
                } else {
                    t.running = false;
                    t.remaining = 0.0;
                }
            }
        });
        self.fire_timers(vm, expired);
    }

    /// Timers gone off, run: in the order they expire, those expiring together in the
    /// order their runs began (measured: two periodic timers started for 0.5 seconds,
    /// one after the other, go off in that order each time); a periodic one's next run
    /// begins as it goes off.
    fn fire_timers(&mut self, vm: &mut Vm, mut expired: Vec<(f64, u64, u32, Option<w3_jass::value::FuncId>)>) {
        expired.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for &(_, _, id, _) in &expired {
            self.timer_seq += 1;
            let seq = self.timer_seq;
            if let Some(Obj::Timer(t)) = self.handles.get_mut(id) {
                if t.running {
                    t.seq = seq;
                }
            }
        }
        for (_, _, timer, callback) in expired {
            let ctx = EventCtx { timer, ..Default::default() };
            if let Some(f) = callback {
                let mut t = vm.new_thread(f, &[], false);
                // The timer keeps its thread should it stop (a sleep, SaveGame), for good.
                t.kept = true;
                self.run_thread(vm, t, ctx.clone());
            }
            // (Its triggers' event, EVENT_GAME_TIMER_EXPIRED: read, the original's save of
            // a timer event's trigger waiting, its context's event id 4.)
            let ctx = EventCtx { event_id: crate::event_ids::EVENT_GAME_TIMER_EXPIRED, ..ctx };
            let regs: Vec<u32> = self.events.iter().copied().filter(|&e| matches!(self.handles.get(e), Some(Obj::Event(r)) if matches!(r.kind, EventKind::TimerExpire(t) if t == timer))).collect();
            for e in regs {
                // A script's expiry registration (TriggerRegisterTimerExpireEvent) makes
                // the event's data and gives it a handle, which it lets go as its trigger
                // is done; the data goes at the turn's end, after the execution
                // (CTimerExpireEventReg::vf3_6f27cfe0; traced: Mafarazzo TD's New_Round on
                // its timer's expiry).  A timer event's (TriggerRegisterTimerEvent) makes
                // none (traced: the same map's two).
                let timer_event = self.tags.handle_ids.get(&e).and_then(|(s, _)| self.tags.live.get(s)).is_some_and(|c| &c.0 == codes::class::TIMER_EVENT);
                let data = (!timer_event).then(|| (self.tags.take(codes::class::TIMER_EXPIRED_DATA), self.handles.insert(Obj::Opaque("timer expiry event data".into()))));
                self.fire_registrations(vm, ctx.clone(), vec![e], true);
                if let Some((d, h)) = data {
                    self.handles.release(h);
                    if self.exec_at_tick_end {
                        self.tags.issued.push(d);
                    } else {
                        self.tags.doom(d);
                    }
                }
            }
        }
    }

    /// Advances the sleep clock: with the game, and alone while a game played alone is
    /// paused by PauseGame, as the original's sleep queue goes on then (CGameUI's
    /// FUN_6f36ab40 advances it) though not under its menus.  Sleeping threads resume on a poll every SLEEP_POLL seconds,
    /// at times SLEEP_POLL_PHASE past a multiple: those more than their sleep and
    /// SLEEP_SLACK past their start (measured from the original: TriggerSleepAction(0.5)
    /// lasts 0.6, (1) 1.1, and (0) until the next poll).
    pub fn wake_sleepers(&mut self, vm: &mut Vm, dt: f32) {
        self.sleep_exact = self.sleep_exact.max(self.sleep_time as f64) + dt as f64;
        self.sleep_time = self.sleep_exact as f32;
        let poll = |t: f32| ((t - SLEEP_POLL_PHASE) / SLEEP_POLL).floor();
        let polled = poll(self.sleep_time) > poll(self.sleep_time - dt);
        let now = SLEEP_POLL_PHASE + poll(self.sleep_time) * SLEEP_POLL;
        let mut i = 0;
        while polled && i < self.sleepers.len() {
            if self.sleepers[i].held {
                i += 1;
                continue;
            }
            // A wait for a sound ends too once the sound is stopped (measured: Escape
            // during NightElf07's Furion transmission, whose wait is WaitForSoundBJ,
            // stops it by CancelCineSceneBJ and the script goes on at once in the
            // original, its game timer 5 seconds sooner than ours, which slept the
            // sound's whole length).
            let sound = self.sleepers[i].sound;
            let stopped = sound != 0 && crate::natives::presentation::sound_position(self, sound).is_none();
            if self.sleepers[i].wake_at < now || stopped {
                // In a network game a trigger's thread, its own wait done, waits on the
                // network's word: this computer sends its own (`Execution`).
                if self.net_sleeps() && self.sleepers[i].execution != 0 && self.executions.contains_key(&self.sleepers[i].execution) {
                    self.sleepers[i].held = true;
                    self.send_resume(self.sleepers[i].execution);
                    i += 1;
                    continue;
                }
                let s = self.sleepers.swap_remove(i);
                self.resume(vm, s);
            } else {
                i += 1;
            }
        }
    }

    /// A sleeping thread goes on; its execution's object goes as its thread ends.
    fn resume(&mut self, vm: &mut Vm, s: Sleeper) {
        let outer = std::mem::replace(&mut self.running_execution, s.execution);
        let slept = self.run_thread(vm, s.thread, s.ctx);
        self.running_execution = outer;
        if !slept && s.execution != 0 && !self.sleepers.iter().any(|o| o.execution == s.execution) {
            self.tags.doom(s.execution);
            self.executions.remove(&s.execution);
        }
    }

    /// Whether a trigger's sleep ends by the network's word (`Execution`): in a network
    /// game and in turns from one (a replay's, the tags example's).  A game played alone
    /// wakes them by its own clock (the original's sends its 0x62s there too, read in a
    /// replay of one; not yet modeled).
    pub fn net_sleeps(&self) -> bool {
        self.network || self.net_turns
    }

    /// This computer's word that an execution's wait is over: 0x62 with its id and count.
    fn send_resume(&mut self, execution: u32) {
        if let Some(e) = self.executions.get(&execution) {
            self.net_out.push(crate::replay::Command::ResumeTrigger { player: self.local_player, execution: (execution, e.birth), count: e.count });
        }
    }

    /// This computer's TriggerSyncReady in an execution: 0x63 with its id.
    pub fn send_sync_ready(&mut self, execution: u32) {
        if let Some(e) = self.executions.get(&execution) {
            self.net_out.push(crate::replay::Command::TriggerSyncReady { player: self.local_player, execution: (execution, e.birth) });
        }
    }

    /// A player's word that an execution's wait is over, carried out (0x62,
    /// `FUN_6f299380`): the first with its count lets its thread go on and counts one
    /// more, whoever sent it; one whose count is gone by does nothing.
    pub fn resume_execution(&mut self, vm: &mut Vm, id: (u32, u32), count: u32) {
        if !self.net_sleeps() {
            return;
        }
        let Some(e) = self.executions.get_mut(&id.0).filter(|e| e.birth == id.1) else { return };
        if e.count != count {
            return;
        }
        e.count += 1;
        self.go_on(vm, id.0);
    }

    /// A player's TriggerSyncReady carried out (0x63, `FUN_6f299b80`): its execution
    /// waits on that player no more, nor on any neither a user nor playing; waiting on
    /// none, its thread goes on, its count as it was.
    pub fn sync_ready(&mut self, vm: &mut Vm, player: u8, id: (u32, u32)) {
        if !self.net_sleeps() {
            return;
        }
        let gone = (0..12).filter(|&p| self.players.get(p).is_some_and(|pl| pl.controller != map_control::USER && pl.slot_state != slot_state::PLAYING)).fold(0, |m, p| m | 1 << p);
        let Some(e) = self.executions.get_mut(&id.0).filter(|e| e.birth == id.1) else { return };
        e.waiting &= !(1 << (player & 31)) & !gone;
        if e.waiting == 0 {
            self.go_on(vm, id.0);
        }
    }

    /// An execution's thread goes on from its wait, whether or not this computer's own
    /// is done (`FUN_6f2975c0`); with none waiting, nothing.  (The port runs each of a
    /// trigger's actions on a thread of its own, the original one after another: the
    /// first waiting goes on.)
    fn go_on(&mut self, vm: &mut Vm, execution: u32) {
        if let Some(i) = self.sleepers.iter().position(|s| s.execution == execution) {
            let s = self.sleepers.remove(i);
            self.resume(vm, s);
        }
    }

    /// Unit state events (TriggerRegisterUnitStateEvent): each fires as its comparison
    /// becomes true, the first look only noting where it stands.  (Player state events
    /// are `check_player_states`'.)
    fn check_state_events(&mut self, vm: &mut Vm) {
        self.check_player_states(vm);
        let mut due = Vec::new();
        for &e in &self.events {
            let Some(Obj::Event(r)) = self.handles.get(e) else { continue };
            let (now, ctx) = match r.kind {
                EventKind::UnitState { unit, state, op, value } => {
                    let Some(u) = self.unit(unit) else { continue };
                    let v = match state {
                        0 => u.life,
                        1 => u.max_life,
                        2 => u.mana,
                        3 => u.max_mana,
                        _ => continue,
                    };
                    let ctx = EventCtx { unit, event_id: crate::event_ids::EVENT_UNIT_STATE_LIMIT, player: u.owner, has_player: true, ..Default::default() };
                    (compare(op, v, value), ctx)
                }
                _ => continue,
            };
            let before = self.state_seen.insert(e, now);
            if now && before == Some(false) {
                due.push((r.trigger, ctx));
            }
        }
        for (trig, ctx) in due {
            self.fire_state_event(vm, trig, ctx);
        }
    }

    /// Player state events (TriggerRegisterPlayerStateEvent).  The original's
    /// registration listens to the state's value (an IntegerListener, `FUN_6f056a60`),
    /// which is told at once as the value is set, if it changed (`FUN_6f056ae0`,
    /// `FUN_6f160e80`, `FUN_6f1610b0`); the registration (CPlayerStateEventReg,
    /// `FUN_6f27cd00`) then compares the value now (`FUN_6f1fdf80`) and fires its trigger
    /// if it passes.  So it fires on every change to a value its comparison passes, not
    /// only as the comparison becomes true, inside whatever changed it, the newest
    /// registration first (a listener is put first, `FUN_6f15e160`).  The port looks
    /// where it changes a state (a unit's death, SetPlayerState, a unit made by script)
    /// and at each tick's end for the rest: each registration whose state is not the
    /// value it last saw (that at its registration first) fires if the comparison
    /// passes.  (Which of two states fires first when both change at once is
    /// provisional: the newest registration's.)
    pub fn check_player_states(&mut self, vm: &mut Vm) {
        use crate::types::player_state as ps;
        let regs: Vec<(u32, u32, u8, i32, i32, f32)> = self
            .events
            .iter()
            .rev()
            .filter_map(|&e| match self.handles.get(e) {
                Some(Obj::Event(EventReg { trigger, kind: EventKind::PlayerState { player, state, op, value } })) => Some((e, *trigger, *player, *state, *op, *value)),
                _ => None,
            })
            .collect();
        if regs.is_empty() {
            return;
        }
        if regs.iter().any(|r| matches!(r.3, ps::RESOURCE_FOOD_USED | ps::RESOURCE_FOOD_CAP | ps::GOLD_UPKEEP_RATE | ps::LUMBER_UPKEEP_RATE)) {
            self.update_food();
        }
        let mut due = Vec::new();
        for (e, trig, player, state, op, value) in regs {
            let Some(now) = self.player_state_now(player, state) else { continue };
            let before = self.player_state_seen.insert(e, now);
            if before.is_some_and(|b| b != now) && compare(op, now as f32, value) {
                due.push((trig, EventCtx { player, has_player: true, state, event_id: crate::event_ids::EVENT_PLAYER_STATE_LIMIT, ..Default::default() }));
            }
        }
        for (trig, ctx) in due {
            // The registration makes its event's data first, kept by it (`FUN_6f276bb0`,
            // `FUN_6f224310`; read: Mafarazzo TD's End_Round's, never freed).
            self.tags.take(codes::class::PLAYER_STATE_EVENT_DATA);
            self.fire_state_event(vm, trig, ctx);
        }
    }

    /// A player's state as GetPlayerState reads it (the upkeep rates its taxes), food as
    /// last counted.
    pub fn player_state_now(&self, player: u8, state: i32) -> Option<i32> {
        use crate::types::player_state as ps;
        self.players.get(player as usize)?;
        Some(match state {
            ps::GOLD_UPKEEP_RATE => self.upkeep_tax(player).0,
            ps::LUMBER_UPKEEP_RATE => self.upkeep_tax(player).1,
            s => self.players[player as usize].get_state(s),
        })
    }

    /// Runs a state event's trigger, its conditions passing.
    fn fire_state_event(&mut self, vm: &mut Vm, trig: u32, ctx: EventCtx) {
        if !self.trigger(trig).is_some_and(|t| t.enabled) {
            return;
        }
        self.count_fired(trig);
        let mut c = ctx;
        c.trigger = trig;
        let saved = std::mem::replace(&mut self.ctx, c.clone());
        let pass = self.trigger_evaluate(vm, trig);
        self.ctx = saved;
        if pass {
            // (An execution from an event queues its actions, `FUN_6f298250`, taking
            // a count of the property module's; TriggerExecute's runs them at once and
            // takes none: read, the Day trigger at the melee setup's 8:00, not the
            // setup's own.)
            self.tags.bump_prop(1, "texe");
            self.trigger_execute(vm, trig, c);
        }
    }

    /// A pathing texture's size in texels (cells), loaded once.
    pub fn pathing_texture_size(&mut self, path_tex: &str) -> Option<(i32, i32)> {
        if path_tex.is_empty() || path_tex == "_" || path_tex.eq_ignore_ascii_case("none") {
            return None;
        }
        let key = path_tex.to_ascii_lowercase();
        if !self.pathing_textures.contains_key(&key) {
            let img = self.chain.read(path_tex).ok().and_then(|b| w3_formats::blp::decode_texture(path_tex, &b).ok()).and_then(|v| v.into_iter().next());
            self.pathing_textures.insert(key.clone(), img);
        }
        self.pathing_textures.get(&key).and_then(|i| i.as_ref()).map(|i| (i.width as i32, i.height as i32))
    }

    /// Cells blocked by a pathing texture (PathTextures\\*.tga) centered at a position.
    /// Red marks unwalkable cells; one texel is one 32x32 cell.  The texture turns with the
    /// object in quarter turns.
    pub fn pathing_cells(&mut self, path_tex: &str, x: f32, y: f32, facing_deg: f32) -> Vec<(i32, i32)> {
        self.pathing_cells_channel(path_tex, x, y, facing_deg, 0)
    }

    /// The cells a pathing texture marks unbuildable (blue), as `pathing_cells`: a
    /// structure's whole footprint, its margin included (12x12Simple marks all 144
    /// cells blue, the middle 64 red).
    pub fn build_cells(&mut self, path_tex: &str, x: f32, y: f32, facing_deg: f32) -> Vec<(i32, i32)> {
        self.pathing_cells_channel(path_tex, x, y, facing_deg, 2)
    }

    fn pathing_cells_channel(&mut self, path_tex: &str, x: f32, y: f32, facing_deg: f32, channel: usize) -> Vec<(i32, i32)> {
        if path_tex.is_empty() || path_tex == "_" || path_tex.eq_ignore_ascii_case("none") {
            return Vec::new();
        }
        let key = path_tex.to_ascii_lowercase();
        if !self.pathing_textures.contains_key(&key) {
            let img = self.chain.read(path_tex).ok().and_then(|b| w3_formats::blp::decode_texture(path_tex, &b).ok()).and_then(|v| v.into_iter().next());
            self.pathing_textures.insert(key.clone(), img);
        }
        let (Some(Some(img)), Some(p)) = (self.pathing_textures.get(&key), self.pathing.as_ref()) else { return Vec::new() };
        let (w, h) = (img.width as i32, img.height as i32);
        let quarter = ((facing_deg / 90.0).round() as i32).rem_euclid(4);
        let (cx, cy) = p.cell_of(x, y);
        let mut out = Vec::new();
        for ty in 0..h {
            for tx in 0..w {
                let i = ((ty * w + tx) * 4) as usize + channel;
                if img.rgba[i] == 0 {
                    continue;
                }
                // Texel offsets from the center, with texture rows running north to south.
                let (ox, oy) = (tx - w / 2, (h - 1 - ty) - h / 2);
                let (rx, ry) = match quarter {
                    0 => (ox, oy),
                    1 => (-oy - 1, ox),
                    2 => (-ox - 1, -oy - 1),
                    _ => (oy, -ox - 1),
                };
                out.push((cx + rx, cy + ry));
            }
        }
        out
    }

    /// Recomputes each player's food used and food cap from their living units.
    pub fn update_food(&mut self) {
        let mut used = [0i32; PLAYER_COUNT];
        let mut made = [0i32; PLAYER_COUNT];
        for &h in &self.unit_order {
            let Some(u) = self.unit(h) else { continue };
            // (One removed has given its food back already, as has a builder an Ancient
            // consumes, `FUN_6f5441e0`.)
            if self.pending_removals.contains(&h) || u.extra.consumed {
                continue;
            }
            // One reincarnating keeps its food and food made (the rising adds them
            // and takes them away again, `FUN_6f50e870`).
            if u.dead && u.reincarnate.is_none() {
                continue;
            }
            // (Each type's food read once: this runs for every unit every step.)
            let units = &self.objects.units;
            let fused = |id| units.cached(id, 1, |o| o.map_or(0, |o| o.int("fused") as i64)) as i32;
            if units.get(u.type_id).is_some() {
                if u.extra.use_food {
                    used[u.owner as usize % PLAYER_COUNT] += fused(u.type_id);
                }
                if u.constructing.is_none() {
                    made[u.owner as usize % PLAYER_COUNT] += units.cached(u.type_id, 2, |o| o.map_or(0, |o| o.int("fmade") as i64)) as i32;
                }
                // Queued units hold their food while training.
                for q in &u.queue {
                    used[u.owner as usize % PLAYER_COUNT] += fused(*q);
                }
            }
        }
        for (i, p) in self.players.iter_mut().enumerate() {
            p.food_units = (made[i], used[i]);
            let (made, used) = (made[i] + p.food_offsets.0, used[i] + p.food_offsets.1);
            p.state.insert(player_state::RESOURCE_FOOD_USED, used);
            let ceiling = p.get_state(player_state::FOOD_CAP_CEILING);
            let cap = if ceiling > 0 { made.min(ceiling) } else { made };
            p.state.insert(player_state::RESOURCE_FOOD_CAP, cap);
            p.score.food_max_used = p.score.food_max_used.max(used);
            p.score.food_max_made = p.score.food_max_made.max(cap);
        }
    }

    pub fn warn_unimplemented(&mut self, native: u32) {
        if self.warned.insert(native) {
            log::warn!(
                "native {} is not implemented yet",
                self.native_names.get(native as usize).map_or("?", |s| s.as_str())
            );
        }
    }
}

/// LIMIT_OP comparison (common.j: LESS_THAN = 0 ... NOT_EQUAL = 5).
pub fn compare(op: i32, a: f32, b: f32) -> bool {
    match op {
        0 => a < b,
        1 => a <= b,
        2 => a == b,
        3 => a >= b,
        4 => a > b,
        _ => a != b,
    }
}

impl Host for World {
    /// A native's call, with the handles scripts hold for unseen objects (units, made
    /// without one) as those objects' ids, and an unseen object it gives back given its
    /// handle then (read: a crypt the undead computer begins takes its handle after the
    /// force its trigger made first, in a save's handle table).
    fn call_native(&mut self, vm: &mut Vm, native: u32, args: &[Value]) -> NativeResult {
        self.destroy_dropped(vm);
        let translated: Vec<Value>;
        let args = if args.iter().any(|v| matches!(v, Value::Handle(h) if self.handles.is_alias(*h))) {
            translated = args.iter().map(|v| match v {
                Value::Handle(h) => Value::Handle(self.handles.resolve(*h)),
                v => v.clone(),
            }).collect();
            &translated[..]
        } else {
            args
        };
        match self.call_native_as_is(vm, native, args) {
            NativeResult::Return(Value::Handle(h)) if h >= crate::handles::UNSEEN_BASE => NativeResult::Return(Value::Handle(self.handles.handle(h))),
            r => r,
        }
    }
}

impl World {
    /// The time of day's monitor and listener, which its real links (`FUN_6f28bbf0`), in
    /// a game begun with the time of day running and none made: with three counts of the
    /// property module's before its modifier and one after its listener (`FUN_6f161800`
    /// from `FUN_6f28bc9d`'s making of them; traced).  None while it is suspended (read:
    /// Mafarazzo TD, its time of day suspended as its script's main runs, without them
    /// at the original's first turn).
    pub(crate) fn make_time_of_day_listeners(&mut self) {
        if !self.time_of_day_ready || self.time_of_day_suspended || self.time_of_day_listeners[0].is_some() {
            return;
        }
        self.tags.bump_prop(3, "setp");
        let rcm = self.tags.take(codes::class::CONTINUOUS_MODIFIER);
        let rtl = self.tags.take(codes::class::THRESHOLD_LISTENER);
        self.time_of_day_listeners = [Some(rcm), Some(rtl)];
        self.tags.bump_prop(1, "setq");
    }

    /// A weather effect added at the first free place of the weather list, its id.
    pub fn add_weather(&mut self, w: crate::types::Weather) -> u32 {
        let i = self.weathers.iter().position(|s| s.is_none()).unwrap_or(self.weathers.len());
        if i == self.weathers.len() {
            self.weathers.push(None);
        }
        self.weathers[i] = Some(w);
        i as u32
    }

    fn call_native_as_is(&mut self, vm: &mut Vm, native: u32, args: &[Value]) -> NativeResult {
        if let Some(p) = self.ai_current {
            let f = self.ai.get(&p).and_then(|a| a.natives.get(native as usize).copied().flatten());
            return match f {
                Some(f) => f(self, vm, args),
                None => {
                    let ret = vm.module.natives[native as usize].ret_base;
                    NativeResult::Return(ret.map_or(Value::Null, |b| b.default_value()))
                }
            };
        }
        log::trace!("{}{:?} born {}", self.native_names.get(native as usize).map_or("?", |s| s.as_str()), args, self.tags.born);
        match self.natives.get(native as usize).copied().flatten() {
            Some(f) => {
                let r = f(self, vm, args);
                // A build order a native ends is refunded within the call (measured: the
                // gold is back as soon as IssueImmediateOrder stop or KillUnit returns).
                if !self.paid_builds.is_empty() {
                    self.settle_paid_builds();
                }
                r
            }
            None => {
                self.warn_unimplemented(native);
                let ret = vm.module.natives[native as usize].ret.clone();
                NativeResult::Return(match ret {
                    None => Value::Null,
                    Some(t) => vm.module.base_type(&t).default_value(),
                })
            }
        }
    }
}

pub fn func_of(v: &Value) -> Option<FuncId> {
    v.code()
}

impl World {
    /// The text a timer dialog shows: its timer's remaining time (or its own countdown)
    /// times its speed, rounded to whole seconds, as hours:minutes:seconds; 00:00:00
    /// once it reaches zero.
    pub fn timer_dialog_text(&self, d: &TimerDialog) -> String {
        let remaining = d.real_time.unwrap_or_else(|| match self.handles.get(d.timer) {
            Some(Obj::Timer(t)) => t.remaining_now(),
            _ => 0.0,
        });
        if remaining <= 0.0 {
            return "00:00:00".to_string();
        }
        let t = (d.speed * remaining + 0.5) as i64 as f32;
        let h = (t / 3600.0) as i64;
        let rest = t - (h * 3600) as f32;
        let m = (rest / 60.0) as i64;
        let s = (rest - (m * 60) as f32) as i64;
        format!("{h:02}:{m:02}:{s:02}")
    }
}

fn opaque_white() -> [u8; 4] {
    [255; 4]
}

fn yes() -> bool {
    true
}

fn yes2() -> (bool, bool) {
    (true, true)
}

fn light2() -> (i32, i32) {
    (1, 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::Command;

    const SCRIPT: &str = "type agent extends handle
type trigger extends agent
type triggeraction extends agent
native CreateTrigger takes nothing returns trigger
native TriggerAddAction takes trigger whichTrigger, code actionFunc returns triggeraction
native TriggerExecute takes trigger whichTrigger returns nothing
native TriggerSleepAction takes real timeout returns nothing
native TriggerSyncStart takes nothing returns nothing
native TriggerSyncReady takes nothing returns nothing
globals
    integer stage = 0
endglobals
function Sleeps takes nothing returns nothing
    set stage = 1
    call TriggerSleepAction(2.0)
    set stage = 2
    call TriggerSleepAction(4.0)
    set stage = 3
endfunction
function Syncs takes nothing returns nothing
    set stage = 10
    call TriggerSyncStart()
    set stage = 11
    call TriggerSyncReady()
    set stage = 12
endfunction
function Run takes code f returns nothing
    local trigger t = CreateTrigger()
    call TriggerAddAction(t, f)
    call TriggerExecute(t)
endfunction
function StartSleeps takes nothing returns nothing
    call Run(function Sleeps)
endfunction
function StartSyncs takes nothing returns nothing
    call Run(function Syncs)
endfunction
";

    /// A network game's world with the script above, players 0 and 1 users playing.
    fn world() -> (World, Vm) {
        let mut vm = Vm::new(w3_jass::compile([("test.j", SCRIPT)]).unwrap());
        let mut w = World::new(Arc::new(Chain::default()), ObjectDb::default());
        w.bind_natives(&vm);
        vm.init_globals(&mut w).unwrap();
        for p in 0..2 {
            w.players[p].controller = map_control::USER;
            w.players[p].slot_state = slot_state::PLAYING;
        }
        w.network = true;
        (w, vm)
    }

    fn stage(vm: &Vm) -> Option<Value> {
        vm.global("stage")
    }

    /// Runs a function and returns the id of the execution it left waiting.
    fn start(w: &mut World, vm: &mut Vm, name: &str) -> (u32, u32) {
        let f = vm.module.function(name).unwrap();
        w.run_main(vm, f);
        let (&slot, e) = w.executions.iter().next().unwrap();
        (slot, e.birth)
    }

    /// A trigger's sleep in a network game: its end by this computer's clock sends 0x62
    /// once and holds the thread; the first 0x62 with the execution's count lets it go
    /// on, one with a count gone by does nothing, and one before this computer's sleep
    /// is done lets it go on too (`FUN_6f299380`).
    #[test]
    fn a_network_games_sleep_ends_by_the_first_word() {
        let (mut w, mut vm) = world();
        let id = start(&mut w, &mut vm, "StartSleeps");
        assert_eq!(stage(&vm), Some(Value::Int(1)));
        for _ in 0..60 {
            w.wake_sleepers(&mut vm, 0.05);
        }
        assert_eq!(std::mem::take(&mut w.net_out), vec![Command::ResumeTrigger { player: w.local_player, execution: id, count: 1 }]);
        assert_eq!(stage(&vm), Some(Value::Int(1)));
        w.resume_execution(&mut vm, id, 1);
        assert_eq!(stage(&vm), Some(Value::Int(2)));
        w.resume_execution(&mut vm, id, 1);
        assert_eq!(stage(&vm), Some(Value::Int(2)));
        w.resume_execution(&mut vm, id, 2);
        assert_eq!(stage(&vm), Some(Value::Int(3)));
        assert!(w.executions.is_empty() && w.sleepers.is_empty() && w.net_out.is_empty());
    }

    /// TriggerSyncStart sends 0x62 at once and waits for one; TriggerSyncReady sends 0x63
    /// and goes on once every user playing has said it (`FUN_6f299b80`).
    #[test]
    fn sync_ready_waits_on_every_user() {
        let (mut w, mut vm) = world();
        let id = start(&mut w, &mut vm, "StartSyncs");
        assert_eq!(stage(&vm), Some(Value::Int(10)));
        assert_eq!(std::mem::take(&mut w.net_out), vec![Command::ResumeTrigger { player: w.local_player, execution: id, count: 1 }]);
        w.resume_execution(&mut vm, id, 1);
        assert_eq!(stage(&vm), Some(Value::Int(11)));
        assert_eq!(std::mem::take(&mut w.net_out), vec![Command::TriggerSyncReady { player: w.local_player, execution: id }]);
        w.sync_ready(&mut vm, 1, id);
        assert_eq!(stage(&vm), Some(Value::Int(11)));
        w.sync_ready(&mut vm, 0, id);
        assert_eq!(stage(&vm), Some(Value::Int(12)));
        assert!(w.executions.is_empty());
    }

    /// A game played alone wakes a trigger's sleep by its own clock, sending nothing.
    #[test]
    fn a_game_played_alone_sleeps_by_its_clock() {
        let (mut w, mut vm) = world();
        w.network = false;
        start(&mut w, &mut vm, "StartSleeps");
        for _ in 0..60 {
            w.wake_sleepers(&mut vm, 0.05);
        }
        assert_eq!(stage(&vm), Some(Value::Int(2)));
        assert!(w.net_out.is_empty());
    }
}
