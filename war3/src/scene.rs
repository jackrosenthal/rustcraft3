//! A loaded map: terrain, doodads, and destructables, ready to draw.

// (FNV: the scene looks its views up by handle thousands of times a frame.)
type HashMap<K, V> = w3_game::collections::FastMap<K, V>;
use std::sync::Arc;

use anyhow::Context;
use glam::{Mat4, Quat, Vec3};
use w3_formats::map::{Doodads, MapInfo, Terrain, fourcc_str};
use w3_formats::slk::Table;
use w3_render::camera::Camera;
use w3_render::model::{ModelGpu, ModelInstance, ModelRenderer, default_globals};
use w3_render::terrain::TerrainRenderer;
use w3_render::texture::TextureCache;

use crate::data::{DataSet, GameData, PRIORITY_MAP};
use w3_game::codes;
use crate::presentation::{Presentation, Snapshot};

pub struct Assets {
    pub textures: TextureCache,
    pub frames: w3_ui::FrameDb,
    models: HashMap<String, Option<Arc<ModelGpu>>>,
}

impl Assets {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, data: &GameData) -> Self {
        let mut frames = w3_ui::FrameDb::load(&data.chain);
        frames.version = if data.version == crate::data::Version::FrozenThrone { 1 } else { 0 };
        Assets { textures: TextureCache::new(device, queue, data.chain.clone()), frames, models: HashMap::default() }
    }

    /// Loads a model by path.  Model references often name `.mdl` files, which ship
    /// only as `.mdx`.
    /// Forgets the models loaded, whose textures may have come from another tileset's
    /// archive.
    pub fn clear_models(&mut self) {
        self.models.clear();
    }

    pub fn model(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, path: &str) -> Option<Arc<ModelGpu>> {
        self.load_model(device, queue, path, path.to_ascii_lowercase(), |_| {})
    }

    /// A model changed by `edit` before it is uploaded, cached apart from the unchanged
    /// one under `tag`.
    pub fn model_edited(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, path: &str, tag: &str, edit: impl FnOnce(&mut w3_formats::mdx::Model)) -> Option<Arc<ModelGpu>> {
        self.load_model(device, queue, path, format!("{}#{tag}", path.to_ascii_lowercase()), edit)
    }

    fn load_model(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, path: &str, key: String, edit: impl FnOnce(&mut w3_formats::mdx::Model)) -> Option<Arc<ModelGpu>> {
        if let Some(m) = self.models.get(&key) {
            return m.clone();
        }
        let mut names = vec![path.to_string()];
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".mdl") {
            names.insert(0, format!("{}.mdx", &path[..path.len() - 4]));
        } else if !lower.ends_with(".mdx") {
            names.insert(0, format!("{path}.mdx"));
        }
        let mut edit = Some(edit);
        let m = names.iter().find_map(|n| {
            let bytes = self.textures.chain.read(n).ok()?;
            match w3_formats::mdx::Model::parse(&bytes) {
                Ok(mut mdx) => {
                    if let Some(edit) = edit.take() {
                        edit(&mut mdx);
                    }
                    Some(Arc::new(ModelGpu::new(device, queue, &mut self.textures, n, mdx)))
                }
                Err(e) => {
                    log::warn!("{n}: {e}");
                    None
                }
            }
        });
        if m.is_none() {
            log::debug!("missing model {path}");
        }
        self.models.insert(key, m.clone());
        m
    }
}

/// A name without its codes (FUN_6f2bff20): FUN_6f123190 (flags 0x600) drops its color
/// codes, line breaks, and "||" pairs, again until it finds none.
fn strip_color_codes(s: &str) -> String {
    let mut s = s.to_string();
    loop {
        let (mut out, mut dropped, mut i) = (String::new(), false, 0);
        while let Some((t, n)) = w3_ui::text_token(&s[i..]) {
            match t {
                w3_ui::TextToken::Char(_) => out.push_str(&s[i..i + n]),
                _ => dropped = true,
            }
            i += n;
        }
        if !dropped {
            return out;
        }
        s = out;
    }
}

/// The color a player's unit shows in the world: its own, or under the ally color
/// mode's second state the filter's (FUN_6f33c920 with FUN_6f36abf0).
fn world_color(w: &w3_game::World, owner: u8, color: i32) -> u8 {
    let c = if w.ally_color_filter == 2 { w3_game::natives::players::filter_color(w, owner, color) } else { color };
    c.clamp(0, 15) as u8
}

fn team_colors(chain: &w3_mpq::Chain) -> [[f32; 3]; 16] {
    let mut out = [[1.0; 3]; 16];
    for (i, c) in out.iter_mut().enumerate() {
        let path = format!("ReplaceableTextures\\TeamColor\\TeamColor{i:02}.blp");
        if let Some(img) = chain.read(&path).ok().and_then(|b| w3_formats::blp::decode_texture(&path, &b).ok()).and_then(|v| v.into_iter().next()) {
            *c = [img.rgba[0] as f32 / 255.0, img.rgba[1] as f32 / 255.0, img.rgba[2] as f32 / 255.0];
        }
    }
    out
}

/// A unit's command card: the local player's own buttons (and goods), or a neutral
/// shop's goods, which show to everyone.
fn card_of(commands: &crate::card::Commands, db: &w3_ui::FrameDb, w: &w3_game::World, h: u32, page: crate::card::Page) -> Vec<crate::card::Button> {
    if w3_game::natives::players::controls(w, w.local_player, h) {
        let mut card = commands.card(db, w, h, page);
        if page == crate::card::Page::Main {
            card.extend(commands.shop_card(db, w, h));
        }
        card
    } else if w.ability_with_code(h, codes::ability::NEUTRAL_BUILDING).or_else(|| w.ability_with_code(h, codes::ability::NEUTRAL_BUILDING_ANY_UNIT)).is_some() {
        commands.shop_card(db, w, h)
    } else {
        Vec::new()
    }
}

/// A special effect's model: born, standing, and dying once destroyed.
/// The interface's own art in `Scene::effects`, apart from the game's handles: keys from
/// `LOCAL_FX` up.
const LOCAL_FX: u32 = 0xf000_0000;

/// The level-up art a hero shows (FUN_6f528110's eye candy; no data file names it).
const LEVELUP_ART: &str = "Abilities\\Spells\\Other\\Levelup\\Levelupcaster.mdl";

/// Level-up art asked for and playing: each one's key in `Scene::effects` and its hero.
#[derive(Default)]
struct LevelFx {
    pending: Vec<u32>,
    on: Vec<(u32, u32)>,
    next: u32,
}

pub struct EffectView {
    pub inst: ModelInstance,
    /// The animation props of the unit it is attached to (Attachmentanimprops: a
    /// building's "medium" or "large"), which pick among its sequences.
    props: String,
    /// Whether its destruction has been seen (its death playing).
    dying: bool,
    /// Finished and no longer drawn.
    done: bool,
}

/// An indicator on a widget (CWorldFrameWar3 +0x378, eight at most, the oldest
/// replaced: UnitAddIndicator's, and an order's target's, FUN_6f3814e0 and
/// FUN_6f3818b0): a circle under it for 1.1 seconds (0x6fce5a04) that blinks, shown
/// while the seconds since, over 0.3 and truncated, are even (FUN_6f38da30).
struct Indicator {
    widget: u32,
    color: [f32; 4],
    start: f32,
    /// The color its model takes while the circle shows, its own between
    /// (FUN_6f380df0: a destructable's).
    flash: Option<[f32; 4]>,
    /// Its circle's width, when not the widget's selection circle's (a destructable's
    /// fog ghost's).
    size: Option<f32>,
}

impl Indicator {
    /// Whether it shows at a time, and has not ended.
    fn shown(&self, now: f32) -> bool {
        let t = now - self.start;
        (0.0..1.1).contains(&t) && (t / 0.3) as u32 % 2 == 0
    }
}

/// The interface's models answering orders and the selection (CWorldFrameWar3's): the
/// point an order went to, the lead unit's orders given with Shift, and the rally
/// points of the structures selected.
#[derive(Default)]
struct Feedback {
    /// TargetPointConfirm (+0x58c): one model, played again at each point ordered to,
    /// and the point and color it waits to be played at.
    confirm: Option<ModelInstance>,
    confirm_at: Option<(f32, f32, [f32; 4])>,
    /// The unit whose queued orders show the race's WaypointIndicator (+0x598: the
    /// local leader's, FUN_6f38c0d0), and each order's flag.
    lead: Option<u32>,
    waypoints: Vec<((i32, f32, f32, u32), ModelInstance)>,
    /// The race's RallyIndicatorDst on each selected unit's rally point (+0x3b8,
    /// sixteen: FUN_6f3800f0 and FUN_6f380460): the unit, where its rally is (its
    /// widget, else its point), and the flag.
    rallies: Vec<(u32, (u32, (f32, f32)), ModelInstance)>,
    /// Destructables an indicator tinted, to take their own color back.
    tinted: Vec<u32>,
}

/// Plays a sequence by name with animation props ("stand" with "large" is "Stand
/// Large"), or the plain one when the model has none so tagged.
fn play_with_props(inst: &mut ModelInstance, name: &str, props: &str) {
    if !props.trim().is_empty() {
        let full = format!("{name} {props}");
        if let Some(&s) = w3_render::anim::sequences_named(&inst.model.mdx, &full).first() {
            inst.set_sequence(Some(s));
            return;
        }
    }
    inst.play(name);
}

/// An attachment point of a model instance in world space: the attachment node whose
/// name (less "Ref") has the same words as `name` ("hand,left" is "Hand Left Ref"), else
/// one with all of them; the origin for "origin", for no name, or when none matches.
/// The height a unit stands at before its flying height: the ground's, or for one that
/// floats the water's surface where that is higher (measured: UndeadX04's frigates and
/// transports ride its sea in the original; ours sat on the sea floor, under the water).
fn stand_z(terrain: &w3_render::terrain::TerrainRenderer, w: &w3_game::World, u: &w3_game::types::Unit) -> f32 {
    let ground = terrain.height_at(u.x, u.y);
    if w.move_kind(u.handle) == w3_game::pathing::Move::Float {
        if let Some(water) = terrain.water_at(u.x, u.y) {
            return ground.max(water);
        }
    }
    ground
}

pub fn attachment_point(inst: &ModelInstance, name: &str) -> Vec3 {
    // (The node found once for a model and a name: effects on units ask every frame.)
    thread_local! {
        static NODES: std::cell::RefCell<HashMap<(usize, String), Option<usize>>> = std::cell::RefCell::new(HashMap::default());
    }
    let key = (Arc::as_ptr(&inst.model) as usize, name.to_string());
    let node = NODES.with(|n| n.borrow().get(&key).copied());
    let node = match node {
        Some(n) => n,
        None => {
            let n = attachment_node(inst, name);
            NODES.with(|m| {
                let mut m = m.borrow_mut();
                // (Models come and go with maps: a bound keeps the table small.)
                if m.len() > 4096 {
                    m.clear();
                }
                m.insert(key, n);
            });
            n
        }
    };
    let origin = inst.transform.w_axis.truncate();
    let Some(id) = node else { return origin };
    let mdx = &inst.model.mdx;
    let pivot = mdx.pivots.get(id).map_or(Vec3::ZERO, |p| Vec3::from_array(*p));
    let local = inst.skeleton.world.get(id).copied().unwrap_or(Mat4::IDENTITY).transform_point3(pivot);
    inst.transform.transform_point3(local)
}

/// The node of a model's attachment by its name's words ("overhead", "chest mount").
fn attachment_node(inst: &ModelInstance, name: &str) -> Option<usize> {
    let want: Vec<String> = name.split([' ', ',']).filter(|s| !s.is_empty()).map(|s| s.to_ascii_lowercase()).collect();
    if want.is_empty() {
        return None;
    }
    let words = |n: &str| -> Vec<String> { n.split_whitespace().map(|s| s.to_ascii_lowercase()).filter(|s| s != "ref").collect() };
    let mdx = &inst.model.mdx;
    let same = |n: &str| {
        let w = words(n);
        w.len() == want.len() && want.iter().all(|x| w.contains(x))
    };
    let has = |n: &str| {
        let w = words(n);
        want.iter().all(|x| w.contains(x))
    };
    let a = mdx.attachments.iter().find(|a| same(&a.node.name)).or_else(|| mdx.attachments.iter().find(|a| has(&a.node.name)))?;
    Some(a.node.object_id as usize)
}

/// Draws the models on a view's attachment nodes: each shown while its attachment's
/// visibility track (KATV) is on, at the node, playing the sequence named like the
/// parent's at the same point.
fn submit_children(models: &mut w3_render::model::ModelRenderer, v: &mut UnitView, eye: Vec3, rot: Quat) {
    if v.children.is_empty() || !v.inst.visible {
        return;
    }
    let parent = &v.inst;
    let mdx = &parent.model.mdx;
    let time = parent.time();
    let seq = parent.sequence.and_then(|s| mdx.sequences.get(s));
    for (ai, child) in &mut v.children {
        let Some(a) = mdx.attachments.get(*ai) else { continue };
        let shown = w3_render::anim::sample(a.tracks.f32(b"KATV"), &time, &mdx.global_sequences, 1.0) > 0.0;
        child.visible = shown;
        if !shown {
            continue;
        }
        let id = a.node.object_id as usize;
        let pivot = mdx.pivots.get(id).map_or(Vec3::ZERO, |p| Vec3::from_array(*p));
        let node = parent.skeleton.world.get(id).copied().unwrap_or(Mat4::IDENTITY);
        child.transform = parent.transform * node * Mat4::from_translation(pivot);
        if let Some(s) = seq {
            let name = s.name.split_whitespace().next().unwrap_or("stand").to_string();
            let want = w3_render::anim::find_sequence(&child.model.mdx, &name);
            if want.is_some() && child.sequence != want {
                child.set_sequence(want);
            }
            if let Some(cs) = child.sequence.and_then(|c| child.model.mdx.sequences.get(c)) {
                let plen = (s.end - s.start).max(1) as f32;
                child.frame = parent.frame / plen * (cs.end - cs.start) as f32;
            }
        }
        child.global_time = parent.global_time;
        models.submit(child, eye, rot);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum LoopKey {
    Moving(u32),
    Building(u32),
    /// A burning structure's fire.
    Fire(u32),
    Doodad(usize),
}

pub struct UnitView {
    pub inst: ModelInstance,
    /// The unit type the model is for (a morph changes it).
    pub type_id: [u8; 4],
    /// Models on attachment nodes that name one (a structure's "BirthLink"), by
    /// attachment index.
    pub children: Vec<(usize, ModelInstance)>,
    serial: u32,
    requested: String,
    anim: String,
    rng: u32,
    /// How many of QueueUnitAnimation's animations have played.
    queued: usize,
}

impl UnitView {
    fn pick(&mut self, name: &str) {
        // SetUnitAnimationByIndex: the model's sequence of that number.
        if let Some(n) = name.strip_prefix('#').and_then(|n| n.parse::<usize>().ok()) {
            if n < self.inst.model.mdx.sequences.len() {
                self.inst.set_sequence(Some(n));
                return;
            }
        }
        let mut seqs = w3_render::anim::sequences_named(&self.inst.model.mdx, name);
        // Else one carrying more words besides (as the original shows a Scout Tower's
        // "Stand Ready Attack" standing; ours fell back to its Birth, the scaffolding).
        if seqs.is_empty() {
            seqs = w3_render::anim::sequences_containing(&self.inst.model.mdx, name);
        }
        if seqs.is_empty() {
            // Drop qualifiers ("walk gold" -> "walk") before falling back to stand.
            match name.rsplit_once(' ') {
                Some((base, _)) => self.pick(base),
                None if name != "stand" => self.pick("stand"),
                None => {}
            }
            return;
        }
        self.rng = self.rng.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let s = seqs[(self.rng >> 16) as usize % seqs.len()];
        self.inst.set_sequence(Some(s));
    }

    /// Whether `pick` finds the model a sequence for the name, short of falling back to
    /// stand ("decay bone" is a Marine's "Decay").
    fn has(&self, name: &str) -> bool {
        let mdx = &self.inst.model.mdx;
        if !w3_render::anim::sequences_named(mdx, name).is_empty() || !w3_render::anim::sequences_containing(mdx, name).is_empty() {
            return true;
        }
        name.rsplit_once(' ').is_some_and(|(base, _)| self.has(base))
    }

    /// Follows the game's animation requests; returns to stand variants when a one-shot
    /// animation ends, and lets corpses decay.
    fn update(&mut self, anim: &str, serial: u32, queue: &[String], hero: bool) {
        if serial != self.serial || anim != self.requested {
            self.serial = serial;
            self.requested = anim.to_string();
            self.anim = anim.to_string();
            self.queued = 0;
            self.pick(anim);
            return;
        }
        if self.inst.finished {
            // QueueUnitAnimation: the queued ones play in turn.
            if let Some(next) = queue.get(self.queued) {
                self.queued += 1;
                self.anim = next.clone();
                self.pick(next);
                return;
            }
            // A stand of any kind ("stand work gold") plays again.
            let again = self.requested.starts_with("stand").then(|| self.requested.clone());
            let next = match self.anim.as_str() {
                // A hero's body dissipates once its death has played (the original shows
                // its Dissipate before it is gone, DissipateTime after its death).  Only
                // a hero's: another unit on a hero's model (Mafarazzo TD's Forest
                // Sentinel, on Malfurion's) lies as a corpse, and rose in the Dissipate.
                "death" if hero && !w3_render::anim::sequences_named(&self.inst.model.mdx, "dissipate").is_empty() => Some("dissipate".to_string()),
                "dissipate" => None,
                // A corpse whose model has no decay keeps the pose its death left it in
                // (it stood up again, falling back to stand, as the Sentinel's did).
                "death" => Some("decay flesh".to_string()).filter(|n| self.has(n)),
                "decay flesh" => Some("decay bone".to_string()).filter(|n| self.has(n)),
                "decay bone" => None,
                _ => Some(again.unwrap_or_else(|| "stand".to_string())),
            };
            if let Some(n) = next {
                self.anim = n.clone();
                self.pick(&n);
            }
        } else if self.inst.looped && (self.anim == "stand" || self.anim == "walk") {
            // A stand, or a walk, draws its variant anew each time round (measured
            // under Wine: an Albatross sent on one long straight flight beats its wings
            // (Walk, Walk - 2) and now and then glides a second (Walk - 3's held
            // wings); ours kept the variant the walk began with, so a gull either
            // flapped all the way or glided and beat by turns all the way).
            self.inst.looped = false;
            let anim = self.anim.clone();
            self.pick(&anim);
        }
    }
}

pub struct Scene {
    pub game: Option<w3_game::Game>,
    /// Render instances for game units, by handle.
    pub units: HashMap<u32, UnitView>,
    pub dests: HashMap<u32, (ModelInstance, bool)>,
    /// Each destructable's last script animation request and its speed.
    dest_anims: HashMap<u32, (u32, f32)>,
    /// Render instances for items lying on the ground.
    pub items: HashMap<u32, ModelInstance>,
    /// Special effects (AddSpecialEffect and ability art), by handle.
    pub effects: HashMap<u32, EffectView>,
    pub selection: Vec<u32>,
    /// A ground item or selectable destructable chosen with a click when no unit was,
    /// as the original chooses them: its circle, name, and model in the portrait.
    pub selected_widget: Option<u32>,
    selection_serial: u32,
    /// The world's blight count the ground was last built with.
    blight_serial: u32,
    /// The map's minimap image, and the blight it was last shaded for.
    minimap_image: Option<(u32, u32, Vec<u8>)>,
    minimap_blight_serial: Option<u32>,
    /// The world's terrain deformation count and water flag last given the terrain.
    deform_serial: (u64, bool),
    /// The world's painted ground count the terrain was last built from.
    ground_serial: u32,
    /// Splats\UberSplatData.slk, and when each splat (by unit or ubersplat handle)
    /// was first drawn.
    uber_slk: w3_formats::slk::Table,
    /// The map as the game was started with it, for saved games.
    pub map_path: String,
    /// Where saved games are kept.
    pub saves_dir: std::path::PathBuf,
    /// A saved game the player chose to load.
    pub load_requested: Option<std::path::PathBuf>,
    /// The game starts over (Restart, RestartGame).
    pub restart_requested: bool,
    /// The setup the game started with, for restarting it.
    pub lobby: Option<Vec<w3_game::LobbySlot>>,
    /// UI\\HelpStrings.txt, and UI\\TipStrings.txt's tips and the one shown.
    help_text: String,
    tips: Vec<String>,
    tip: usize,
    /// The player's options, the options page open in the game menu, whether this is a
    /// campaign mission (the options show its difficulty), and the window's size.
    pub options: crate::options::Options,
    options_page: &'static str,
    campaign: bool,
    screen: (u32, u32),
    /// A game menu slider being dragged; an options page to fill in.
    menu_drag: bool,
    /// The replay being watched, if any.
    pub playback: Option<w3_game::replay::Playback>,
    /// Game time not yet stepped in a game played alone, under a millisecond.
    step_owed: f32,
    /// Display authoritative LAN turns on the original game clock.
    presentation: Presentation,
    /// Whether the game ended by its script (EndGame: the victory or defeat dialog's
    /// button) rather than through the game menu, for the replay's last leave.
    left_by_script: bool,
    /// Whether the game menu's pause and a script dialog's are noted for the replay
    /// (`Game::note`).
    menu_noted: bool,
    dialog_noted: bool,
    /// The network game this is, if any.
    pub net: Option<crate::net::Session>,
    /// The players the host waits on, and whether the host is silent.
    net_waiting: (Vec<u8>, bool),
    /// Mafarazzo TD's web dashboard, served by the host (or a game played alone), and
    /// whether the game has been looked at for it.
    tddash: Option<crate::tddash::Dashboard>,
    tddash_checked: bool,
    /// The Allies button was pressed; the dialog opens with the next interface update.
    alliance_requested: bool,
    /// The chat recipient the chat dialog chose, once it has.
    chat_default: Option<u8>,
    /// The chat dialog opens with the next interface update.
    chat_dialog_requested: bool,
    /// The minimap's signal button was pressed: the next click signals there.
    signaling: bool,
    /// The trackable the mouse is on.
    tracked: Option<u32>,
    /// The places the space bar returns to (CCameraWar3's eight, FUN_6f363980), oldest
    /// first, with the one last returned to and when.
    quick: Vec<(f32, f32)>,
    quick_cursor: usize,
    quick_pressed: f32,
    /// Each attacked unit's last attack and last warning (FUN_6f36ac70), and when each
    /// kind of warning may come again: own units, own structures, allies' units, allies'
    /// structures, then the four second timers.
    attack_times: HashMap<u32, (f32, f32)>,
    attack_timers: [f32; 8],
    /// The game camera's zoom level (0 to 5) and rotation (0, or 1 and 2 while Insert or
    /// Delete is held), CCameraWar3 +0x20 and +0x24.
    zoom_level: usize,
    /// The touch camera's grip: the ground under each finger, their spread, and the
    /// camera's distance when they came down.
    touch_grip: Option<(Vec<Vec3>, f32, f32)>,
    /// What the cursor's look reads of the game, gathered by `render_prepare`: a unit
    /// under it, and the art of the item it holds.
    cursor_reads: (bool, Option<String>),
    /// The destructable last found under the pointer: frames counted, it, and where the
    /// pointer was.
    hover_dest: std::cell::Cell<(u32, Option<u32>, (f32, f32))>,
    /// Whether each unit was visible to the local player, at the game's time it was asked.
    seen_cache: HashMap<u32, (u32, bool)>,
    /// The game's effect handles, and the game's time and handle count they were listed
    /// at (`sync_effects`).
    effect_list: (Option<(u32, usize)>, Vec<u32>),
    /// Heroes' level-up art, the interface's own (`Request::LevelUp`).
    level_fx: LevelFx,
    /// What the minimap's fog was last made from (`FogMap::serial` and the switches).
    minimap_fog_key: Option<(u64, bool, bool, bool, u8)>,
    /// Which quarter of the destructables `sync_destructables` looks at this frame.
    dest_phase: usize,
    /// The fog of war as last drawn, and what it was made from (`FogMap::serial` and the
    /// fog's switches).
    fog_image: (Option<(u64, bool, bool, bool, u8)>, Option<(usize, usize, Vec<u8>)>),
    /// A game played alone steps on a second thread while the frame is handed to the
    /// display (`run_deferred_tick`), instead of within `update`.
    pub defer_tick: bool,
    /// The step owed for that, in seconds.
    tick_due: Option<f32>,
    /// Each unit type's blend time and lower-cased Animprops, read once (`sync_units`).
    unit_type_anim: HashMap<w3_game::objects::Id, (f32, Vec<String>)>,
    step_worker: Option<crate::stepthread::StepThread>,
    rotation_state: usize,
    /// Backspace's town halls: the one it went to and when (FUN_6f3613b0).
    hall_cursor: Option<(u32, f32)>,
    /// GlobalStrings' COLON_COMPLETED.
    completed_prefix: String,
    options_fill: bool,
    /// Structures' and destructables' shadows stamped into the terrain.
    shadows: crate::shadows::Shadows,
    /// The pointer's screen position, and whether Alt is held (health bars show).
    cursor: (f32, f32),
    pub alt_held: bool,
    /// Shift is down: orders queue after the ones under way.
    pub shift_held: bool,
    /// Ctrl is down: a click selects the unit's type on screen.
    pub ctrl_held: bool,
    /// The unit last clicked and when, for double-clicks.
    last_pick: Option<(u32, f32)>,
    weather: crate::weather::WeatherView,
    lightning: crate::lightning::LightningView,
    /// Ambient loops of enabled weather effects the camera is inside, by weather handle.
    weather_sounds: HashMap<u32, u64>,
    /// Doodads' looping sounds (Doodads.slk soundLoop) and where they are.
    doodad_loops: Vec<(String, [f32; 3])>,
    /// Playing looping sounds: units moving (MovementSoundLabel) or under construction
    /// (BuildingSoundLabel), and doodads in earshot; with their fade-out milliseconds.
    loops: HashMap<LoopKey, (u64, f32)>,
    splat_births: HashMap<u32, f32>,
    pub info: MapInfo,
    pub terrain: TerrainRenderer,
    pub models: ModelRenderer,
    pub instances: Vec<ModelInstance>,
    /// Each doodad instance's type.
    doodad_ids: Vec<[u8; 4]>,
    /// The cinematic camera model in use, by path.
    cine_camera: Option<(String, Option<w3_formats::mdx::Model>)>,
    /// The camera target last drawn, which CameraSetSmoothingFactor eases from, and the
    /// frame's length.
    smoothed_target: Option<Vec3>,
    frame_dt: f32,
    pub camera: Camera,
    pub time: f32,
    /// Direction from the light toward the world (UI\MiscData.txt [Light] Direction).
    pub light: Vec3,
    /// Terrain and unit day/night models.
    pub dnc: (Option<w3_formats::mdx::Model>, Option<w3_formats::mdx::Model>),
    dnc_paths: (String, String),
    pub hud: Option<crate::hud::Hud>,
    ui: w3_render::ui::UiRenderer,
    decals: w3_render::decal::DecalRenderer,
    pub drag: Option<((f32, f32), (f32, f32))>,
    /// A targeted order waiting for a world click.
    pub targeting: Option<i32>,
    /// Missiles in flight by id, and those that landed playing their death.
    missiles: HashMap<u32, EffectView>,
    /// The model of the structure being placed, under the pointer (CConstructUI).
    ghost: Option<(w3_game::objects::Id, ModelInstance)>,
    /// A structure waiting for a placement click.
    pub placing: Option<w3_game::objects::Id>,
    commands: crate::card::Commands,
    /// Player colors, read from the solid ReplaceableTextures\TeamColor images.
    team_rgb: [[f32; 3]; 16],
    portrait_renderer: ModelRenderer,
    /// The console's SPRITE frames (CTimeOfDayIndicator) and their renderer.
    hud_sprites: ModelRenderer,
    /// The sky (SetSkyModel): its model around the eye, drawn before everything else
    /// (CWorldFrameWar3's first layer), and its renderer.
    sky: Option<(String, ModelInstance)>,
    sky_renderer: ModelRenderer,
    /// Indicators blinking on widgets.
    indicators: Vec<Indicator>,
    /// The models answering orders and the selection.
    feedback: Feedback,
    /// The autocast indicator on each card slot whose autocast is on.
    quest_fx: Option<ModelInstance>,
    /// The race's cursor model, the sequence it plays, and the edge scroll direction the
    /// app last moved the camera in (x, y each -1, 0, or 1).
    cursor_model: Option<ModelInstance>,
    cursor_sequence: String,
    pub scroll_dir: (i32, i32),
    /// Minimap pings: where, until when, their color, and their model.
    pings: Vec<(f32, f32, f32, [f32; 4], Option<ModelInstance>)>,
    autocast_fx: HashMap<(u32, u32), ModelInstance>,
    /// CommandButtonCooldown over buttons cooling down, by slot.
    cooldown_fx: HashMap<(u32, u32), ModelInstance>,
    time_indicator: Option<ModelInstance>,
    portrait: Option<(u32, UnitView)>,
    /// ChangeLevel's next map, for the app to load.
    pub change_level: Option<String>,
    /// The transmission's portrait: its unit type and model.
    cine_portrait: Option<(w3_game::objects::Id, UnitView)>,
    fog: Option<Arc<w3_render::fog::FogTexture>>,
    /// Sound output; absent when running without audio.
    pub audio: Option<w3_audio::Audio>,
    /// Sound and music requests waiting for [`Scene::update_audio`].
    pending_audio: Vec<w3_game::world::Request>,
    /// Script sound handles to playing voices.
    voices: HashMap<u32, u64>,
    /// Drawn over the interface (the screen capture's message).
    pub overlay: Vec<w3_ui::Draw>,
    /// The voice of each stacked sound file playing (RegisterStackedSound).
    stacked_voices: HashMap<String, u64>,
    /// The game has ended (EndGame); the application returns to the menus.
    pub ended: bool,
    /// The scores to show when the game ends with the score screen.
    pub final_score: Option<crate::scorescreen::ScoreData>,
    /// Exit Program was chosen.
    pub exit: bool,
    menu_requested: bool,
    /// A menu key's button, pressed once the menu opens.
    menu_shortcut: Option<&'static str>,
    /// DisplayLoadDialog: the menu opens on its load panel.
    load_dialog_requested: bool,
    /// The quest log is to open (F9 or the Quests button).
    quests_requested: bool,
    /// An item waiting for the click on its target: the unit and the slot.
    item_target: Option<(u32, usize)>,
    /// An item picked up with a right-click to be moved, dropped, or handed over.
    held_item: Option<(u32, usize)>,
    /// Control groups 0 to 9, and the last one chosen and when (to look at it when
    /// chosen again soon after).
    groups: [Vec<u32>; 10],
    /// The left button (or a finger) went down on the minimap: the camera follows it
    /// over the minimap until it is let go.
    pub minimap_held: bool,
    /// The minimap's creep camps, made once from the creeps the map starts with: each
    /// camp's creeps, center, and level, kept as they were (a camp neither moves with its
    /// creeps chasing a hero nor takes in creeps a script makes later) until its creeps
    /// are all dead.
    minimap_camps: Option<Vec<(Vec<u32>, f32, f32, i32)>>,
    /// The game time of the last autosave (the Autosave option), from the game's start.
    last_autosave: Option<f32>,
    last_group: Option<(usize, f32)>,
    /// The message log is to open (F12 or the Log button).
    log_requested: bool,
    /// Acknowledgments: the unit last clicked, the consecutive "What" count (game.dll
    /// DAT_6fd707f0), and the playing line.
    ack_unit: u32,
    ack_clicks: usize,
    ack_voice: Option<u64>,
}

/// Waves along the shores (FUN_6f735ed0): a tile's corners with water more than [Water]
/// WavesDepth deep make a mask whose shape picks the tileset's shoreline model (two
/// beside each other the straight one, three the outside corner, one the inside corner),
/// turned to face the land, at the tile's middle on the water.  A tile across cliff
/// levels has waves only if the map shows them on cliff shores (w3i 0x800); any other
/// only on rolling shores (0x1000).  The model is shoreDir\File\File<variation>.
fn shore_waves(terrain: &Terrain, water_slk: &Table, misc: &w3_formats::profile::Profile, flags: u32, mut load: impl FnMut(&str) -> Option<Arc<ModelGpu>>) -> Vec<ModelInstance> {
    let (cliff_shores, rolling_shores) = (flags & 0x800 != 0, flags & 0x1000 != 0);
    if !cliff_shores && !rolling_shores {
        return Vec::new();
    }
    let row = format!("{}Sha", terrain.tileset as char);
    let field = |col: &str| text(water_slk, &row, col);
    let offset = num(water_slk, &row, "height") as f32 * 128.0;
    let depth = misc.get_str("Water", "WavesDepth").and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(25.0);
    let dir = field("shoreDir");
    // Straight, outside corner, inside corner: each kind's models.
    let kinds: Vec<Vec<Arc<ModelGpu>>> = [("shoreSFile", "shoreSVar"), ("shoreOCFile", "shoreOCVar"), ("shoreICFile", "shoreICVar")]
        .iter()
        .map(|(file, var)| {
            let (file, count) = (field(file), num(water_slk, &row, var) as u32);
            (0..count).filter_map(|k| load(&format!("{dir}\\{file}\\{file}{k}.mdl"))).collect()
        })
        .collect();
    // Corners (0, 0), (1, 0), (0, 1), (1, 1) set bits 2, 1, 8, 4; each mask's kind and
    // facing in degrees (DAT_6fb86aa8).
    const CORNERS: [(u32, u32, u8); 4] = [(0, 0, 2), (1, 0, 1), (0, 1, 8), (1, 1, 4)];
    const SHAPES: [(i32, f32); 16] = [(-1, 0.0), (2, 180.0), (2, 90.0), (0, 270.0), (2, 270.0), (0, 0.0), (-1, 0.0), (1, 0.0), (2, 0.0), (-1, 0.0), (0, 180.0), (1, 270.0), (0, 90.0), (1, 90.0), (1, 180.0), (-1, 0.0)];
    let mut out = Vec::new();
    for y in 0..terrain.height.saturating_sub(1) {
        for x in 0..terrain.width.saturating_sub(1) {
            let base = terrain.corner(x, y);
            let cliff = CORNERS[1..].iter().any(|&(dx, dy, _)| terrain.corner(x + dx, y + dy).layer_height != base.layer_height);
            if (cliff && !cliff_shores) || (!cliff && !rolling_shores) {
                continue;
            }
            let (mut mask, mut z) = (0usize, 0.0);
            for &(dx, dy, bit) in &CORNERS {
                let c = terrain.corner(x + dx, y + dy);
                let surface = c.water_height() + offset;
                if c.water && surface - c.height() > depth {
                    mask |= bit as usize;
                    z = surface;
                }
            }
            let (kind, facing) = SHAPES[mask];
            let Some(models) = usize::try_from(kind).ok().and_then(|k| kinds.get(k)).filter(|m| !m.is_empty()) else { continue };
            // A variation chosen by place (the original draws one at random).
            let model = models[((x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) as usize) % models.len()].clone();
            let mut inst = ModelInstance::new(model);
            let (wx, wy) = (terrain.offset[0] + x as f32 * 128.0 + 64.0, terrain.offset[1] + y as f32 * 128.0 + 64.0);
            inst.transform = Mat4::from_rotation_translation(Quat::from_rotation_z(facing.to_radians()), Vec3::new(wx, wy, z));
            inst.play("Stand");
            out.push(inst);
        }
    }
    out
}

fn num(t: &Table, row: &str, col: &str) -> f64 {
    match t.get(row, col) {
        Some(w3_formats::slk::Value::Num(n)) => *n,
        Some(w3_formats::slk::Value::Str(s)) => s.parse().unwrap_or(0.0),
        None => 0.0,
    }
}

fn text(t: &Table, row: &str, col: &str) -> String {
    t.get(row, col).map(|v| v.as_str()).unwrap_or_default()
}

/// Whether doodads and destructables out of view are skipped (`RC3_NO_CULL` turns it off, for tests).
fn cull_static() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RC3_NO_CULL").is_none())
}

/// What `Scene::render_prepare` read of the game for `Scene::render_encode`.
pub struct RenderPrep {
    globals: w3_render::model::Globals,
    eye: Vec3,
    rot: Quat,
    hour: f32,
    day: f32,
    decals: Vec<w3_render::decal::Decal>,
    /// The interface's draws, whether a cinematic shows, and the time of day, hours a
    /// day, and the clock's animation time.
    ui: Option<(Vec<w3_ui::Draw>, bool, (f32, f32, f32))>,
}

/// What a finger presses in touch mode (`Scene::touch_target_at`).
#[derive(Debug, Clone, PartialEq)]
pub enum TouchTarget {
    Button(crate::touch::Button),
    Upper(String),
}

/// The touch camera's nearest and farthest distance (the game's own levels run 1200 to 1650).
pub const TOUCH_ZOOM: (f32, f32) = (700.0, 4000.0);

impl Scene {
    pub fn load(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        color_format: wgpu::TextureFormat,
        data: &GameData,
        assets: &mut Assets,
        map_path: &std::path::Path,
        aspect: f32,
        lobby: Option<&[w3_game::LobbySlot]>,
        original: Option<w3_formats::w3z::SaveGame>,
        replay: Option<w3_game::replay::Replay>,
    ) -> anyhow::Result<Scene> {
        // A replay plays its own setup and profile.
        let replay_lobby = replay.as_ref().and_then(|r| r.lobby.clone());
        let lobby = if replay.is_some() { replay_lobby.as_deref() } else { lobby };
        // A save of the original's, loaded alone, starts its map with the setup it was
        // played with (its slot table, the races drawn), its computers' AI scripts
        // among it, before it loads.
        let original_lobby = original.as_ref().filter(|_| lobby.is_none()).map(|s| w3_game::save::original_lobby(s)).filter(|l| !l.is_empty());
        let lobby = lobby.or(original_lobby.as_deref());
        let campaign = replay.as_ref().map_or(data.campaign_game.get(), |r| r.campaign);
        let setup_flags = if original_lobby.is_some() { crate::advanced::DEFAULT_FLAGS } else { replay.as_ref().map_or(data.setup_flags.get(), |r| r.flags) };
        let seed = replay.as_ref().map_or(data.setup_seed.get(), |r| r.seed);
        data.chain.unmount(PRIORITY_MAP);
        // A map on disk, or one inside the game's archives (the campaigns' maps).
        let archive = if map_path.is_file() {
            w3_mpq::Archive::open(map_path).with_context(|| format!("opening map {}", map_path.display()))?
        } else {
            let name = map_path.to_string_lossy().replace('/', "\\");
            let bytes = data.chain.read(&name).with_context(|| format!("reading map {name}"))?;
            w3_mpq::Archive::from_bytes(map_path, bytes).with_context(|| format!("opening map {name}"))?
        };
        let archive = Arc::new(archive);
        data.chain.mount(archive, None, PRIORITY_MAP);
        let chain = &data.chain;
        let info = MapInfo::parse(&chain.read("war3map.w3i")?).context("war3map.w3i")?;
        // w3i flag 0x4 marks a melee map; others use the custom rule set.
        data.select_data_set(if info.flags & 0x4 != 0 { DataSet::Melee } else { DataSet::Custom });
        let mut terrain = Terrain::parse(&chain.read("war3map.w3e")?).context("war3map.w3e")?;
        // The tileset is the map's w3i's: its water and its textures' versions follow it
        // (measured: a Lordaeron map whose w3i alone says Barrens draws Barrens water).
        terrain.tileset = info.tileset;
        // The tileset's archive, and anything read from the last one forgotten.
        data.select_tileset(info.tileset);
        if assets.textures.set_tileset(Some(info.tileset)) {
            assets.clear_models();
        }

        let models = ModelRenderer::new(device, queue, &mut assets.textures, color_format);
        let terrain_slk = data.slk("TerrainArt\\Terrain.slk");
        let water_slk = data.slk("TerrainArt\\Water.slk");
        let cliff_slk = data.slk("TerrainArt\\CliffTypes.slk");
        let chain2 = data.chain.clone();
        let mut load_mdx = |path: &str| chain2.read(path).ok().and_then(|b| w3_formats::mdx::Model::parse(&b).ok());
        let terrain_r = TerrainRenderer::new(
            device,
            queue,
            &mut assets.textures,
            color_format,
            &models.globals_buf,
            models.lights.clone(),
            &terrain,
            &terrain_slk,
            &water_slk,
            &cliff_slk,
            &{
                // Light, blight, and other settings, with the tilesets' blight textures.
                let mut p = data.misc.clone();
                if let Ok(s) = chain.read_string("UI\\WorldEditData.txt") {
                    let we = w3_formats::profile::Profile::parse(&s);
                    if let Some(t) = we.sections.get("tilesets") {
                        p.sections.insert("tilesets".into(), t.clone());
                    }
                }
                p
            },
            &mut load_mdx,
            chain.read("war3map.shd").ok().as_deref(),
        );

        let mut instances = Vec::new();
        let mut doodad_ids = Vec::new();
        let mut doodad_loops = Vec::new();
        if let Ok(bytes) = chain.read("war3map.doo") {
            let doodads = Doodads::parse(&bytes).context("war3map.doo")?;
            let doodad_slk = data.slk("Doodads\\Doodads.slk");
            let dest_slk = data.slk("Units\\DestructableData.slk");
            // The doodad types as the map changes them (war3campaign.w3d, war3map.w3d).
            let mut doodad_types = w3_game::objects::ObjectTable::default();
            doodad_types.merge_slk(&doodad_slk);
            doodad_types.load_meta(&data.slk("Doodads\\DoodadMetaData.slk"));
            for name in ["war3campaign.w3d", "war3map.w3d"] {
                if let Ok(b) = chain.read(name) {
                    if let Err(e) = doodad_types.apply_mods(&b, None) {
                        log::warn!("{name}: {e}");
                    }
                }
            }
            for d in &doodads.doodads {
                let id = fourcc_str(d.id);
                // Destructables are game objects; the scene draws them from the world,
                // and here only those placed as scenery (flags 3, which the game does
                // not make).
                let is_dest = dest_slk.rows.contains_key(&id);
                if is_dest && d.flags != 3 {
                    continue;
                }
                let table = if is_dest { &dest_slk } else { &doodad_slk };
                let ty = doodad_types.get(d.id);
                let field = |f: &str| ty.map(|o| o.str(f)).unwrap_or_else(|| text(table, &id, f));
                let file = field("file");
                if file.is_empty() {
                    continue;
                }
                let nvar = field("numVar").trim().parse::<f32>().unwrap_or(0.0) as u32;
                let model = if nvar > 1 || is_dest {
                    assets
                        .model(device, queue, &format!("{file}{}", d.variation))
                        .or_else(|| assets.model(device, queue, &file))
                } else {
                    assets.model(device, queue, &file)
                };
                let Some(model) = model else { continue };
                let mut inst = ModelInstance::new(model);
                // The map's scale is over the type's defScale (measured: Orc01's Barrens
                // spire BRsp, defScale 0.36, placed at 1.11, shows about a third the size
                // of ours, which drew it at 1.11).
                let def_scale = field("defScale").trim().parse::<f32>().ok().filter(|v| *v > 0.0).unwrap_or(1.0);
                inst.transform = Mat4::from_scale_rotation_translation(
                    Vec3::from_array(d.scale) * def_scale,
                    Quat::from_rotation_z(d.angle),
                    Vec3::from_array(d.position),
                );
                if is_dest {
                    let tex_id = num(table, &id, "texID") as u32;
                    let tex_file = text(table, &id, "texFile");
                    if tex_id != 0 && !tex_file.is_empty() && tex_file != "_" {
                        let t = assets.textures.get_or_white(device, queue, &tex_file);
                        inst.replaceable.insert(tex_id, t);
                    }
                }
                // The type's color for this variation (vertR01 to vertB10) tints it
                // (measured: NightElfX03 zeroes its Magic Runes' blue, and the original
                // shows nothing of their blue glow).
                if is_dest {
                    let c = |f: &str| text(table, &id, f).trim().parse::<f32>().map_or(1.0, |v| v / 255.0);
                    inst.tint = glam::Vec4::new(c("colorR"), c("colorG"), c("colorB"), 1.0);
                } else if let Some(o) = doodad_types.get(d.id) {
                    let k = d.variation as usize + 1;
                    let c = |ch: &str| o.str(&format!("vert{ch}{k:02}")).trim().parse::<f32>().map_or(1.0, |v| v / 255.0);
                    inst.tint = glam::Vec4::new(c("R"), c("G"), c("B"), 1.0);
                }
                inst.play("Stand");
                instances.push(inst);
                doodad_ids.push(d.id);
                let sound = field("soundLoop");
                if !sound.is_empty() && sound != "_" && sound != "-" {
                    doodad_loops.push((sound, d.position));
                }
            }
        }

        // Waves along the shores (FUN_6f735ed0).
        for inst in shore_waves(&terrain, &water_slk, &data.misc, info.flags, |path| assets.model(device, queue, path)) {
            instances.push(inst);
            doodad_ids.push(*b"shor");
        }

        // Run the map script: config, then main with the local player in the first
        // user slot.  Other slots stay empty until computer players are implemented.
        // The customkeys option lays the player's CustomKeys.txt, beside the game's
        // archives, over the game's hotkeys, tips, and button positions.
        let options = crate::options::Options::load();
        let custom_keys = options.customkeys.then(|| std::fs::read(data.dir.join("CustomKeys.txt")).ok()).flatten().map(|b| w3_game::objects::custom_keys(&String::from_utf8_lossy(&b)));
        // The computers the game will start with, for the objects the engine makes for
        // them as the map loads: the lobby's, or as the slots are filled below, from the
        // map's player kinds (1 a user, 2 a computer), which its config script follows.
        let start = match lobby {
            Some(slots) => w3_game::Start::of(slots),
            None => w3_game::Start::without_setup(&info, campaign),
        };
        // The script's saved games' folder: the map's own, unless it is one of the game's
        // (read from the archives with no custom campaign open).  A custom campaign is
        // the game's only for its missions.
        let in_game_archives = !map_path.is_file();
        let custom_campaign = data.persist.borrow().custom_campaign.as_ref().filter(|_| campaign).map(|c| c.name.clone());
        let script_save_dir = |w: &w3_game::world::World| crate::data::script_save_dir(in_game_archives, custom_campaign.as_deref(), &w.map_path);
        let mut game = match w3_game::Game::load_for(data.chain.clone(), data.version as i32, custom_keys.as_ref(), start) {
            Ok(mut g) => {
                // Preferences are in place before config/main, so a map's filter
                // natives can override them for this game.
                g.world.ally_color_filter = options.ally_filter.min(2) as i32;
                g.world.creep_camp_filter = options.creep_filter;
                g.world.set_map_path(&map_path.to_string_lossy());
                g.world.saves_dir = script_save_dir(&g.world);
                g.world.preload.dir = crate::data::custom_map_data_dir();
                g.world.keepalive_modules = crate::net::data_modules(&data.chain);
                // The profile comes in before the script runs (InitGameCache reads saved
                // caches); campaign games take its difficulty.  A replay plays with the
                // profile as it is, the original's record holding none of it (a campaign
                // mission, which reads it most, has no replay: `replays::keep`).
                g.world.persist = data.persist.borrow().clone();
                if !campaign {
                    g.world.persist.custom_campaign = None;
                }
                // A custom campaign's missions take the difficulty its own file keeps
                // (FUN_6f2de600).
                let difficulty = g.world.persist.custom_campaign.as_ref().and_then(|c| c.difficulty).unwrap_or(g.world.persist.difficulty);
                if campaign && difficulty > 0 {
                    g.world.difficulty = difficulty;
                }
                if let Err(e) = g.config() {
                    log::error!("config: {e:#}");
                }
                g.world.seed = seed;
                let res = match lobby {
                    Some(slots) => g.start_lobby(slots, setup_flags),
                    None => g.start_without_setup(campaign),
                };
                if let Err(e) = res {
                    log::error!("main: {e:#}");
                }
                // The loaded game's triggers hear it (EVENT_GAME_LOADED; provisional: when the
                // original's load fires it, unread).
                if let Some(s) = &original {
                    match g.restore_original(s) {
                        Ok(()) => g.game_event(w3_game::event_ids::EVENT_GAME_LOADED),
                        Err(e) => log::error!("loading the saved game: {e:#}"),
                    }
                }
                // Without a setup screen the local player is not the map's: a campaign's
                // goes by the profile's name (LOCAL_PLAYER without one), and a map loaded
                // directly is a test game, played as World Edit's test profile,
                // "WorldEdit" (as the original shows -loadfile).  A replay keeps the
                // recorder's.
                let local_name = match (lobby, replay.as_ref()) {
                    (Some(_), _) => None,
                    (None, Some(r)) => r.local_name.clone(),
                    (None, None) if campaign => {
                        let local = assets.frames.string("LOCAL_PLAYER");
                        Some(crate::data::Profiles::load().current().map(|p| p.name.clone()).unwrap_or(local))
                    }
                    (None, None) => Some("WorldEdit".to_string()),
                };
                if let Some(n) = &local_name {
                    let local = g.world.local_player as usize;
                    if let Some(p) = g.world.players.get_mut(local) {
                        p.name = n.clone();
                    }
                }
                // The game is recorded from its start; a replay's is locked to it.
                if replay.is_some() {
                    g.locked = true;
                } else {
                    // A game begun without a setup screen is recorded as the original's
                    // record has it: the slots and options the game began with.
                    let signed = crate::skirmish::strongly_signed(&map_path);
                    let net = lobby.is_none().then(|| g.loaded_record(signed));
                    g.recorder = Some(w3_game::replay::Recorder::new(w3_game::replay::Replay {
                        map: map_path.to_string_lossy().to_string(),
                        lobby: lobby.map(|l| l.to_vec()),
                        campaign,
                        version: data.version as i32,
                        flags: if lobby.is_some() { setup_flags } else { g.world.map_flags as u32 },
                        local_name,
                        frames: Vec::new(),
                        seed,
                        map_stat: crate::replays::map_stat(&data, &map_path),
                        game_name: None,
                        net,
                        signed,
                        left: 0,
                        games: crate::replays::game_begun(),
                        over: false,
                    }));
                }
                Some(g)
            }
            Err(e) => {
                log::error!("map script: {e:#}");
                None
            }
        };

        let mut camera = Camera::default();
        let start = info
            .players
            .first()
            .map(|p| p.start)
            .unwrap_or([terrain.offset[0] + terrain.width as f32 * 64.0, terrain.offset[1] + terrain.height as f32 * 64.0]);
        camera.target = Vec3::new(start[0], start[1], terrain_r.height_at(start[0], start[1]));
        // The game camera starts on the local player's start location unless the map's
        // script placed it.
        if let Some(g) = game.as_mut() {
            if g.world.camera.x == 0.0 && g.world.camera.y == 0.0 {
                let (sx, sy) = g.world.start_of(g.world.local_player);
                let (sx, sy) = if sx == 0.0 && sy == 0.0 { (start[0], start[1]) } else { (sx, sy) };
                g.world.camera.pan_to(sx, sy, 0.0);
            }
        }
        let dir: Vec<f32> = data.misc.get_list("Light", "Direction").iter().filter_map(|v| v.trim().parse().ok()).collect();
        let light = if dir.len() == 3 { Vec3::new(dir[0], dir[1], dir[2]) } else { Vec3::new(0.3, 0.3, -0.25) };
        let hud = game.as_ref().map(|g| {
            let race = g.world.players[g.world.local_player as usize].race;
            crate::hud::Hud::new(&mut assets.frames, aspect, race)
        });
        let mut hud = hud;
        if let Some(h) = hud.as_mut() {
            h.minimap_terrain = options.terrain_filter;
            h.formation = options.formations;
        }
        if let Some(h) = hud.as_mut() {
            let v: Vec<f32> = data.misc.get_list("Minimap", "MinimapColorBorder").iter().filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 4 {
                h.minimap_border = [v[1] / 255.0, v[2] / 255.0, v[3] / 255.0, v[0] / 255.0];
            }
            let c = info.camera_complements;
            let (ox, oy) = (terrain.offset[0], terrain.offset[1]);
            let (w, hgt) = ((terrain.width - 1) as f32 * 128.0, (terrain.height - 1) as f32 * 128.0);
            h.minimap_area = Some(crate::hud::MinimapArea {
                x0: ox + c[0] as f32 * 128.0,
                x1: ox + w - c[1] as f32 * 128.0,
                y0: oy + c[2] as f32 * 128.0,
                y1: oy + hgt - c[3] as f32 * 128.0,
            });
        }
        let ui = w3_render::ui::UiRenderer::new(device, color_format);
        let portrait_renderer = ModelRenderer::new(device, queue, &mut assets.textures, color_format);
        let hud_sprites = ModelRenderer::new(device, queue, &mut assets.textures, color_format);
        let sky_renderer = ModelRenderer::new(device, queue, &mut assets.textures, color_format);
        let decals = w3_render::decal::DecalRenderer::new(device, color_format, &models.globals_buf);
        // The map's interface settings (war3mapSkin.txt): command strings and errors, and
        // [CustomSkin] keys over the skins.
        let mut commands = crate::card::Commands::load(&data.chain, custom_keys.as_ref());
        let map_skin = game.as_ref().and_then(|g| g.world.chain.read_string("war3mapSkin.txt").ok()).unwrap_or_default();
        commands.profile.merge(&map_skin);
        let mut skin_sections = w3_formats::profile::Profile::parse(&map_skin).sections;
        assets.frames.custom_skin = skin_sections.remove("customskin").unwrap_or_default();
        // (Their values may be the map's strings, TRIGSTR_n, in war3map.wts.)
        assets.frames.map_strings = skin_sections
            .remove("framedef")
            .unwrap_or_default()
            .into_iter()
            .map(|(k, v)| {
                let v = v.trim().trim_matches('"').to_string();
                let v = game.as_ref().map_or_else(|| v.clone(), |g| g.world.localized(&v));
                (k, v)
            })
            .collect();
        let mut scene = Scene { game, units: HashMap::default(), dests: HashMap::default(), items: HashMap::default(), dest_anims: HashMap::default(), effects: HashMap::default(), selection: Vec::new(), selected_widget: None, selection_serial: 0, blight_serial: 0, minimap_image: None, minimap_blight_serial: None, deform_serial: (0, false), ground_serial: 0, uber_slk: data.slk("Splats\\UberSplatData.slk"), map_path: map_path.to_string_lossy().to_string(), saves_dir: crate::data::save_dir().unwrap_or_default(), load_requested: None, restart_requested: false, lobby: lobby.map(|l| l.to_vec()), help_text: data.chain.read_string("UI\\HelpStrings.txt").unwrap_or_default().replace('\r', ""), tips: load_tips(&data.chain), tip: 0, options, options_page: "OptionsPanel", campaign: data.campaign_game.get(), screen: (0, 0), menu_drag: false, options_fill: false, shadows: Default::default(), cursor: (-1.0, -1.0), alt_held: false, shift_held: false, ctrl_held: false, last_pick: None, weather: Default::default(), lightning: Default::default(), weather_sounds: HashMap::default(), doodad_loops, loops: HashMap::default(), splat_births: HashMap::default(), info, terrain: terrain_r, models, instances, doodad_ids, cine_camera: None, smoothed_target: None, frame_dt: 0.0, camera, time: 0.0, light, dnc: (None, None), dnc_paths: Default::default(), hud, ui, decals, drag: None, targeting: None, missiles: HashMap::default(), ghost: None, placing: None, commands, team_rgb: team_colors(&data.chain), portrait_renderer, hud_sprites, sky: None, sky_renderer, indicators: Vec::new(), feedback: Feedback::default(), quest_fx: None, cursor_model: None, cursor_sequence: String::new(), scroll_dir: (0, 0), pings: Vec::new(), autocast_fx: HashMap::default(), cooldown_fx: HashMap::default(), time_indicator: None, portrait: None, cine_portrait: None, change_level: None, fog: None, audio: None, pending_audio: Vec::new(), overlay: Vec::new(), voices: HashMap::default(), stacked_voices: HashMap::default(), ack_unit: 0, ack_clicks: 0, ack_voice: None, ended: false, final_score: None, exit: false, menu_requested: false, menu_shortcut: None, load_dialog_requested: false, quests_requested: false, item_target: None, held_item: None, groups: Default::default(), minimap_held: false, minimap_camps: None, last_autosave: None, last_group: None, log_requested: false, playback: replay.map(|r| w3_game::replay::Playback { replay: r, next: 0, owed: 0.0 }), step_owed: 0.0, presentation: Presentation::default(), left_by_script: false, menu_noted: false, dialog_noted: false, net: None, net_waiting: (Vec::new(), false), tddash: None, tddash_checked: false, alliance_requested: false, chat_default: None, chat_dialog_requested: false, signaling: false, tracked: None, quick: Vec::new(), quick_cursor: 0, quick_pressed: f32::NEG_INFINITY, attack_times: HashMap::default(), attack_timers: [0.0; 8], completed_prefix: assets.frames.string("COLON_COMPLETED"), zoom_level: 0, rotation_state: 0, hall_cursor: None, touch_grip: None, cursor_reads: (false, None), dest_phase: 0, minimap_fog_key: None, effect_list: (None, Vec::new()), seen_cache: HashMap::default(), hover_dest: std::cell::Cell::new((0, None, (-1.0, -1.0))), fog_image: (None, None), defer_tick: false, tick_due: None, unit_type_anim: HashMap::default(), step_worker: None, level_fx: LevelFx::default() };
        if let Some(f) = scene.game.as_ref().and_then(|g| g.world.fog.as_ref()) {
            let tex = Arc::new(w3_render::fog::FogTexture::new(device, queue, f.width as u32, f.height as u32));
            scene.terrain.set_fog(device, &tex);
            scene.models.set_fog(device, tex.clone());
            scene.fog = Some(tex);
        }
        // A replay's panel takes the command card's place.
        if let (Some(p), Some(h), Some(g)) = (scene.playback.as_ref(), scene.hud.as_mut(), scene.game.as_mut()) {
            h.show_replay(&assets.frames, &g.world, &scene.team_rgb, p.replay.length());
            if let Some(r) = h.replay.as_mut() {
                r.leave(&mut g.world);
            }
        }
        // The space bar's first place is the local player's start location
        // (FUN_6f363b20).
        if let Some(g) = scene.game.as_ref() {
            let start = g.world.start_of(g.world.local_player);
            scene.quick.push(start);
        }
        scene.apply_requests();
        Ok(scene)
    }

    /// A place for the space bar (FUN_6f363980): the newest of eight.
    fn add_quick(&mut self, x: f32, y: f32) {
        if self.quick.len() >= 8 {
            self.quick.remove(0);
        }
        self.quick.push((x, y));
        self.quick_pressed = f32::NEG_INFINITY;
    }

    /// Whether a group's point order moves it in formation (FUN_6f3dc4e0): the minimap's
    /// formation button, which Alt reverses with the Formation Toggle option.
    fn formation_on(&self) -> bool {
        let on = self.hud.as_ref().is_some_and(|h| h.formation);
        on != (self.options.formationtoggle && self.alt_held)
    }

    /// The space bar (CCameraWar3 key 0x20, FUN_6f361ac0): the camera goes to the newest
    /// place, or within a second of the last press to the one before.
    fn quick_jump(&mut self) {
        let count = self.quick.len();
        if count == 0 {
            return;
        }
        let now = self.time;
        let k = if now < self.quick_pressed + 1.0 { (self.quick_cursor + count - 1) % count } else { count - 1 };
        self.quick_pressed = now;
        self.quick_cursor = k;
        let (x, y) = self.quick[k];
        if let Some(g) = self.game.as_mut() {
            let (x, y) = g.world.clamp_to_camera_bounds(x, y);
            g.world.camera.pan_to(x, y, 0.0);
        }
        self.sync_camera();
    }

    /// A [PingColor] color of UI\MiscData.txt.
    fn ping_color(&self, key: &str) -> [f32; 4] {
        let v: Vec<f32> = self.game.as_ref().map(|g| g.world.misc.get_list("PingColor", key)).unwrap_or_default().iter().filter_map(|s| s.trim().parse().ok()).collect();
        if v.len() == 4 { [v[1] / 255.0, v[2] / 255.0, v[3] / 255.0, v[0] / 255.0] } else { [0.0, 1.0, 0.0, 1.0] }
    }

    /// A unit event's ping (FUN_6f3777b0): the minimap pings there in `color` and the
    /// space bar may return there.
    fn event_ping(&mut self, x: f32, y: f32, color: &str) {
        let c = self.ping_color(color);
        self.pings.push((x, y, self.time + 1.5, c, None));
        if self.pings.len() > 16 {
            self.pings.remove(0);
        }
        self.add_quick(x, y);
    }

    /// Whether the local player hears of `owner`'s units (FUN_6f1ea8b0): their own, or
    /// an ally's sharing units with them, or vision with full shared unit control.
    fn hears_of(w: &w3_game::World, owner: u8) -> bool {
        let me = w.local_player;
        if owner == me {
            return true;
        }
        let Some(a) = w.players.get(owner as usize).and_then(|p| p.alliances.get(me as usize)) else { return false };
        a[6] || (a[5] && w.map_flags & 0x10000 != 0)
    }

    /// An enemy damaged a unit (FUN_6f36ac70).  Its owner, or an ally asking for help,
    /// hears UnderAttackSound (TownAttackSound for structures, the Ally kinds for
    /// allies) and sees it pinged in PingAttackColor, unless the camera is within
    /// AttackNotifyRange (at most 1000) of it.  A unit warns again only after
    /// AttackNotifyDelay (at most 15 seconds, twice that for observers) times 1.2, or
    /// when it was left alone three seconds; each kind of warning waits its delay.
    fn attack_warning(&mut self, unit: u32) {
        let Some(g) = self.game.as_ref() else { return };
        let w = &g.world;
        let Some(u) = w.unit(unit) else { return };
        let me = w.local_player;
        let observer = w.players.get(me as usize).is_some_and(|p| p.get_state(w3_game::types::player_state::OBSERVER) != 0);
        let own = u.owner == me || observer;
        let kind = match (own, u.is_building) {
            (true, false) => 0,
            (true, true) => 1,
            (false, false) => 2,
            (false, true) => 3,
        };
        if !own {
            let passive = w3_game::natives::players::is_ally(w, u.owner, me);
            let help = w.players.get(me as usize).and_then(|p| p.alliances.get(u.owner as usize)).is_some_and(|a| a[1]);
            if !passive || !help || !u.is_building && !Self::hears_of(w, u.owner) {
                return;
            }
        }
        let (ux, uy) = (u.x, u.y);
        // An attacked hero's button flashes (FUN_6f3b0920): not an illusion's.
        if u.is_hero && u.extra.illusion.is_none() {
            if let Some(h) = self.hud.as_mut() {
                h.hero_flash.insert(unit, h.now);
            }
        }
        let Some(g) = self.game.as_ref() else { return };
        let w = &g.world;
        let delay = w.misc_f32("AttackNotifyDelay", 30.0).min(15.0) * if observer { 2.0 } else { 1.0 };
        let range = w.misc_f32("AttackNotifyRange", 1250.0).min(1000.0);
        let race = if observer { "Generic" } else { w.race_label(me) };
        let now = self.time;
        let (attacked, warned) = self.attack_times.get(&unit).copied().unwrap_or((f32::NEG_INFINITY, f32::NEG_INFINITY));
        let t = self.camera.target;
        if (ux - t.x).hypot(uy - t.y) <= range {
            self.attack_times.insert(unit, (now, now));
            return;
        }
        self.attack_times.insert(unit, (now, warned));
        if now - warned < delay * 1.2 && now - attacked <= 3.0 {
            return;
        }
        if self.attack_timers[kind + 4] > now || self.attack_timers[kind] > now {
            return;
        }
        self.event_ping(ux, uy, "PingAttackColor");
        self.attack_times.insert(unit, (now, now));
        let label = ["UnderAttack", "TownAttack", "AllyUnderAttack", "AllyTownUnderAttack"][kind];
        log::info!("[alert] {label}{race} at {ux:.0} {uy:.0}");
        self.ui_sound(&format!("{label}{race}"));
        self.attack_timers[kind] = now + delay;
        self.attack_timers[kind + 4] = now + (delay * 0.5).max(2.0);
    }

    /// Something finished at a unit (FUN_6f3777b0): for players who hear of its owner,
    /// COLON_COMPLETED and the name for 10 seconds, the sound, and a ping in PingColor.
    fn completed(&mut self, unit: u32, id: w3_game::objects::Id, level: u32, sound: &str) {
        let Some(g) = self.game.as_ref() else { return };
        let w = &g.world;
        let Some(u) = w.unit(unit) else { return };
        if !Self::hears_of(w, u.owner) {
            return;
        }
        let (x, y) = (u.x, u.y);
        let name = match w.objects.upgrades.get(id) {
            Some(o) => {
                let names = o.list("Name");
                names.get(level.max(1) as usize - 1).or(names.last()).cloned().unwrap_or_default()
            }
            None => w.objects.units.get(id).map(|o| o.str("Name")).unwrap_or_default(),
        };
        let name = strip_color_codes(&w.localized(&name));
        let text = format!("{}{name}", self.completed_prefix);
        log::info!("[alert] {text} ({sound})");
        if let Some(h) = self.hud.as_mut() {
            h.error(&text);
        }
        self.ui_sound(sound);
        self.event_ping(x, y, "PingColor");
    }

    /// A harvester's mine runs low or collapses (FUN_6f36d340): Goldminelow or
    /// Goldminedestroyed for 10 seconds, GoldMineLowSound or GoldMineCollapseSound, and a
    /// ping in PingAdvisorColor at the harvester, for players who hear of it.
    fn gold_mine_warning(&mut self, worker: u32, collapsed: bool) {
        let Some(g) = self.game.as_ref() else { return };
        let w = &g.world;
        let Some(u) = w.unit(worker) else { return };
        if !Self::hears_of(w, u.owner) {
            return;
        }
        let (x, y) = (u.x, u.y);
        let me = w.local_player;
        let race = w.players.get(me as usize).map_or(1, |p| p.race);
        let texts = self.commands.profile.get_list("Errors", if collapsed { "Goldminedestroyed" } else { "Goldminelow" });
        let i = match race { 2 => 1, 3 => 2, 4 => 3, _ => 0 };
        let text = w.localized(&texts.get(i).or(texts.first()).cloned().unwrap_or_default());
        let label = format!("{}{}", if collapsed { "GoldMineCollapse" } else { "GoldMineLow" }, w.race_label(me));
        if let Some(h) = self.hud.as_mut() {
            h.error(&text);
        }
        log::info!("[alert] {label}: {text}");
        self.ui_sound(&label);
        self.event_ping(x, y, "PingAdvisorColor");
    }

    /// Handles presentation requests from the game.
    fn apply_requests(&mut self) {
        let Some(g) = self.game.as_mut() else { return };
        let local = 1u32 << g.world.local_player;
        let now = g.world.time;
        for r in std::mem::take(&mut g.world.requests) {
            match r {
                w3_game::world::Request::DisplayText { players, x, y, text, duration } => {
                    log::info!("[text] {now:.2} {text}");
                    if players & local != 0 {
                        if let Some(h) = self.hud.as_mut() {
                            h.unit_message(&text, x, y, duration);
                        }
                    }
                }
                // "name: line", the name in the player's color (FUN_6f3735a0).
                w3_game::world::Request::PlayerLine { player, text, duration } => {
                    let Some(w) = self.game.as_ref().map(|g| &g.world) else { continue };
                    let p = &w.players[player as usize % w.players.len()];
                    let c = self.team_rgb[p.color as usize % 16].map(|v| (v * 255.0).round() as u8);
                    let line = format!("|c{:02x}{:02x}{:02x}{:02x}{}: |r{text}", 0xff, c[0], c[1], c[2], p.name);
                    if let Some(h) = self.hud.as_mut() {
                        h.chat_message(&line, duration);
                    }
                }
                // A chat line: "[All] name: line" in the player's color.
                w3_game::world::Request::Chat { player, text, to } => {
                    let Some(w) = self.game.as_ref().map(|g| &g.world) else { continue };
                    // Allies' lines reach the speaker and their allies only, a private line
                    // the speaker and its player.
                    let me = w.local_player;
                    if to == 1 && me != player && !w3_game::natives::players::is_ally(w, player, me) {
                        continue;
                    }
                    if to >= 3 && me != player && me + 3 != to {
                        continue;
                    }
                    // Squelched players are not heard.
                    if self.hud.as_ref().is_some_and(|h| h.squelched.contains(&player)) {
                        continue;
                    }
                    let recipient = w.localized(match to {
                        0 => "CHAT_RECIPIENT_ALL",
                        1 => "CHAT_RECIPIENT_ALLIES",
                        2 => "CHAT_RECIPIENT_OBSERVERS",
                        _ => "CHAT_RECIPIENT_PRIVATE",
                    });
                    let p = &w.players[player as usize % w.players.len()];
                    let c = self.team_rgb[p.color as usize % 16].map(|v| (v * 255.0).round() as u8);
                    let line = format!("{recipient} |c{:02x}{:02x}{:02x}{:02x}{}: |r{text}", 0xff, c[0], c[1], c[2], p.name);
                    log::info!("[chat] {line}");
                    if let Some(h) = self.hud.as_mut() {
                        h.chat_message(&line, -1.0);
                        h.chat_history.push(line);
                    }
                    self.chat_sound(&text);
                }
                // A pause or resume, told for ten seconds in the player's color (FUN_6f3719c0).
                w3_game::world::Request::PauseNotice { player, on, left } => {
                    let Some(w) = self.game.as_ref().map(|g| &g.world) else { continue };
                    let p = &w.players[player as usize % w.players.len()];
                    let c = self.team_rgb[p.color as usize % 16].map(|v| (v * 255.0).round() as u8);
                    let name = format!("|c{:02x}{:02x}{:02x}{:02x}{}|r", 0xff, c[0], c[1], c[2], p.name);
                    let line = match (on, left) {
                        (true, Some(n)) => w.localized("PAUSE_GAME_NOTIFY").replacen("%s", &name, 1).replacen("%u", &n.to_string(), 1),
                        (true, None) => w.localized("PAUSE_GAME_NOTIFY_NO_TIMEOUT").replacen("%s", &name, 1),
                        (false, _) => w.localized("RESUME_GAME_NOTIFY").replacen("%s", &name, 1),
                    };
                    if let Some(h) = self.hud.as_mut() {
                        h.chat_message(&line, 10.0);
                    }
                }
                w3_game::world::Request::DoodadAnimation { id, area, anim, random } => self.doodad_animation(id, &area, &anim, random),
                w3_game::world::Request::Indicator { widget, color } => self.widget_indicator(widget, Some(color.map(|c| c as f32 / 255.0))),
                // ForceUIKey: the interface acts on the key as if pressed; ForceUICancel
                // drops a targeting or placement in progress.
                w3_game::world::Request::ForceUIKey(k) => {
                    if let Some(c) = k.chars().next() {
                        self.key(c);
                    }
                }
                w3_game::world::Request::ForceUICancel => {
                    self.targeting = None;
                    self.placing = None;
                    self.ghost = None;
                }
                w3_game::world::Request::DisplayLoadDialog => {
                    self.menu_requested = true;
                    self.load_dialog_requested = true;
                }
                // A player's signal: five seconds in their color, for them and their
                // allies (unless /hideminimapsignals hides others').
                w3_game::world::Request::AllySignal { player, x, y } => {
                    let Some(w) = self.game.as_ref().map(|g| &g.world) else { continue };
                    let me = w.local_player;
                    let hidden = self.hud.as_ref().is_some_and(|h| h.hide_signals);
                    if me != player && (hidden || !w3_game::natives::players::is_ally(w, player, me)) {
                        continue;
                    }
                    let c = self.team_rgb[w.players[player as usize % w.players.len()].color as usize % 16];
                    self.pings.push((x, y, self.time + 5.0, [c[0], c[1], c[2], 1.0], None));
                    if self.pings.len() > 16 {
                        self.pings.remove(0);
                    }
                    // The space bar may return there (FUN_6f26ee00).
                    self.add_quick(x, y);
                }
                w3_game::world::Request::Attacked { unit } => self.attack_warning(unit),
                w3_game::world::Request::QuickPosition { x, y } => self.add_quick(x, y),
                // This computer's game cache value goes to everyone (SyncStored*).
                w3_game::world::Request::SyncCache { cache, mission, key, value } => {
                    if let Some(g) = self.game.as_mut() {
                        g.apply(w3_game::replay::Command::CacheValue { cache, mission, key, value });
                    }
                }
                w3_game::world::Request::UnitReady { unit } => {
                    let at = self.game.as_ref().and_then(|g| g.world.unit(unit).filter(|u| Self::hears_of(&g.world, u.owner)).map(|u| (u.x, u.y)));
                    if let Some((x, y)) = at {
                        self.event_ping(x, y, "PingColor");
                    }
                }
                w3_game::world::Request::Completed { unit, id, level, sound } => self.completed(unit, id, level, &sound),
                w3_game::world::Request::GoldMine { worker, collapsed } => self.gold_mine_warning(worker, collapsed),
                // A ping lasts its duration (1.5 seconds when none), in its color or
                // UI\MiscData.txt [PingColor] PingColor (FUN_6f3b0a30).
                w3_game::world::Request::Ping { x, y, duration, color } => {
                    let color = match color {
                        Some(c) => [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 1.0],
                        None => {
                            let v: Vec<f32> = self.game.as_ref().map(|g| g.world.misc.get_list("PingColor", "PingColor")).unwrap_or_default().iter().filter_map(|s| s.trim().parse().ok()).collect();
                            if v.len() == 4 { [v[1] / 255.0, v[2] / 255.0, v[3] / 255.0, v[0] / 255.0] } else { [0.0, 1.0, 0.0, 1.0] }
                        }
                    };
                    let until = self.time + if duration > 0.0 { duration } else { 1.5 };
                    self.pings.push((x, y, until, color, None));
                    if self.pings.len() > 16 {
                        self.pings.remove(0);
                    }
                }
                w3_game::world::Request::ClearText { players } if players & local != 0 => {
                    if let Some(h) = self.hud.as_mut() {
                        h.unit_messages.clear();
                    }
                }
                w3_game::world::Request::EndGame { score } => {
                    self.ended = true;
                    // (Left by the script's end, the victory or defeat dialog's button: a
                    // network game's LEAVEGAME says so too.)
                    self.left_by_script = true;
                    if let Some(s) = self.net.as_mut() {
                        s.over = true;
                        s.word = w3_net::packet::leave::OBSERVER;
                    }
                    if score {
                        self.final_score = self.score_data();
                    }
                }
                w3_game::world::Request::Restart => self.restart_requested = true,
                w3_game::world::Request::SaveGame(name) => {
                    if let Some(path) = self.game.as_ref().and_then(|g| g.world.save_path(&name)) {
                        self.write_save(&path);
                    }
                }
                w3_game::world::Request::LoadGame(name) => {
                    // FUN_6f1e7630 opens names ending in .w3z as saves and all
                    // other names as map archives, including names without an extension.
                    self.load_requested = self.game.as_ref().and_then(|g| g.world.save_path(&name)).filter(|p| {
                        p.is_file() && (crate::saveload::is_save(p) || w3_mpq::Archive::open(p).is_ok())
                    });
                }
                // (Not while a replay plays, which leaves the profile's files as they are.)
                w3_game::world::Request::SaveCustomCampaign if self.playback.is_none() => {
                    if let Some(c) = self.game.as_ref().and_then(|g| g.world.persist.custom_campaign.as_ref()) {
                        crate::data::save_custom_campaign(c);
                    }
                }
                w3_game::world::Request::ChangeLevel { map, score } => {
                    self.change_level = Some(map);
                    if score {
                        self.final_score = self.score_data();
                    }
                }
                r @ (w3_game::world::Request::PlaySound(_)
                | w3_game::world::Request::UiSound { .. }
                | w3_game::world::Request::WorldSound { .. }
                | w3_game::world::Request::Ack { .. }
                | w3_game::world::Request::StopSound { .. }
                | w3_game::world::Request::PlayMusic(_)
                | w3_game::world::Request::PlayThematic(_)
                | w3_game::world::Request::EndThematic
                | w3_game::world::Request::ResumeMusic
                | w3_game::world::Request::MusicVolume(_)
                | w3_game::world::Request::SoundEnvironment(_)
                | w3_game::world::Request::SoundOffset { .. }
                | w3_game::world::Request::SoundCone(_)
                | w3_game::world::Request::MusicOffset(_)
                | w3_game::world::Request::StopMusic(_)) => self.pending_audio.push(r),
                w3_game::world::Request::LevelUp { unit } => self.level_fx.pending.push(unit),
                _ => {}
            }
        }
    }

    /// Plays a unit's acknowledgment line (UnitAckSounds `<unitSound><kind>`), replacing
    /// the one playing.  Returns whether a line started.
    fn ack(&mut self, h: u32, kind: &str, variant: Option<usize>) -> bool {
        // The Unit Responses option.
        if !self.options.unit {
            return false;
        }
        let Some(g) = &self.game else { return false };
        let Some(u) = g.world.unit(h) else { return false };
        let Some(sound) = g.world.objects.units.get(u.type_id).map(|o| o.str("unitSound")).filter(|s| !s.is_empty()) else { return false };
        let pos = [u.x, u.y, g.world.ground_z(u.x, u.y)];
        let Some(audio) = self.audio.as_mut() else { return false };
        let label = format!("{sound}{kind}");
        if let Some(v) = self.ack_voice.take() {
            audio.stop(v);
        }
        self.ack_voice = match variant {
            Some(i) => audio.play_label_variant(&label, i, Some(pos)),
            None => audio.play_label(&label, Some(pos)),
        };
        self.ack_voice.is_some()
    }

    /// Selecting a unit: its "What" line, or after three in a row on the same unit, its
    /// "Pissed" lines in order (game.dll FUN_6f697c30 and FUN_6f690dd0).
    fn select_ack(&mut self, h: u32) {
        if h != self.ack_unit {
            self.ack_unit = h;
            self.ack_clicks = 0;
        }
        let playing = self.ack_voice.is_some_and(|v| self.audio.as_ref().is_some_and(|a| a.is_playing(v)));
        if playing {
            return;
        }
        if self.ack_clicks >= 3 {
            if self.ack(h, "Pissed", Some(self.ack_clicks - 3)) {
                self.ack_clicks += 1;
                return;
            }
            self.ack_clicks = 0;
        }
        if self.ack(h, "What", None) {
            self.ack_clicks += 1;
        }
    }

    /// Plays an interface sound label.
    pub fn ui_sound(&mut self, label: &str) {
        if let Some(a) = self.audio.as_mut() {
            a.play_label(label, None);
        }
    }

    /// Reports a command error: its text from Units\CommandStrings.txt [Errors] and the
    /// race's spoken warning.
    pub fn error(&mut self, key: &str) {
        if key.is_empty() {
            return;
        }
        let Some(g) = &self.game else { return };
        let race = g.world.players.get(g.world.local_player as usize).map_or(1, |p| p.race);
        let race_name = match race { 2 => "Orc", 3 => "Undead", 4 => "NightElf", _ => "Human" };
        // Per-race lists run Human, Orc, Undead, Night Elf.
        let texts = self.commands.profile.get_list("Errors", key);
        let i = match race { 2 => 1, 3 => 2, 4 => 3, _ => 0 };
        let text = texts.get(i).or(texts.first()).cloned().unwrap_or_default();
        let text = g.world.localized(&text);
        log::info!("[error] {text}");
        if let Some(h) = self.hud.as_mut() {
            h.error(&text);
        }
        let label = match key {
            "Nogold" => format!("NoGold{race_name}"),
            "Nolumber" => format!("NoLumber{race_name}"),
            "Nofood" => format!("NoFood{race_name}"),
            "Nomana" => format!("NoMana{race_name}"),
            "Cantplace" => format!("CantPlace{race_name}"),
            _ => "InterfaceError".to_string(),
        };
        self.ui_sound(&label);
    }

    /// Plays requested sounds and music and moves the listener with the camera.
    pub fn update_audio(&mut self, assets: &Assets) {
        let mut pending = std::mem::take(&mut self.pending_audio);
        // Acknowledgments of the local player's units.
        let local = self.game.as_ref().map_or(0, |g| g.world.local_player);
        let owned = |s: &Self, h: u32| s.game.as_ref().is_some_and(|g| w3_game::natives::players::controls(&g.world, local, h));
        let acks: Vec<(u32, &'static str)> = pending
            .iter()
            .filter_map(|r| match r {
                w3_game::world::Request::Ack { unit, kind } => Some((*unit, *kind)),
                _ => None,
            })
            .collect();
        pending.retain(|r| !matches!(r, w3_game::world::Request::Ack { .. }));
        for (h, kind) in acks {
            if owned(self, h) {
                self.ack(h, kind, None);
            }
        }
        let listener = self.camera.target;
        let Some(audio) = self.audio.as_mut() else { return };
        let Some(g) = self.game.as_mut() else { return };
        for r in pending {
            match r {
                w3_game::world::Request::PlaySound(h) => {
                    let Some(w3_game::types::Obj::Sound(s)) = g.world.handles.get(h) else { continue };
                    let s = (**s).clone();
                    let pos = if s.is_3d { s.position.map(|p| [p.0, p.1, p.2]) } else { None };
                    // CreateSound's stopWhenOutOfRange: a 3D sound beyond its cutoff from the
                    // listener does not play.
                    let cutoff = s.label.as_deref().and_then(|l| audio.def(l)).map_or(s.cutoff, |d| d.cutoff);
                    if let (true, Some(p)) = (s.stop_when_out_of_range && cutoff > 0.0, pos) {
                        if Vec3::from_array(p).distance(listener) > cutoff {
                            continue;
                        }
                    }
                    let id = match (&s.label, s.path.is_empty()) {
                        // A label supplies the file list and parameters unless a file is named.
                        (Some(l), true) => audio.play_label(l, pos),
                        _ => {
                            let def = s.label.as_deref().and_then(|l| audio.def(l)).cloned();
                            let d = def.map_or((s.min_dist, s.max_dist, s.cutoff), |d| (d.min_distance, d.max_distance, d.cutoff));
                            let id = audio.play_file(&s.path, s.volume.clamp(0, 127) as f32 / 127.0, s.pitch.max(0.01), pos, d, s.looping);
                            // Its channel (SetSoundChannel) puts it in a volume group.
                            audio.set_channel(id, s.channel)
                        }
                    };
                    if let Some(id) = id {
                        if let (Some((i, o, v)), Some(d)) = (s.cone, s.cone_dir) {
                            audio.set_cone(id, i, o, v, [d.0, d.1, d.2]);
                        }
                        self.voices.insert(h, id);
                    }
                }
                w3_game::world::Request::StopSound { sound, .. } => {
                    if let Some(id) = self.voices.remove(&sound) {
                        audio.stop(id);
                    }
                }
                w3_game::world::Request::PlayMusic(list) => {
                    // "Music" and similar names are war3skins.txt keys for the local race.
                    let list = if list.contains('\\') || list.contains('/') { list } else { assets.frames.skin_value(&list).unwrap_or(list) };
                    audio.play_music(&list, true, 0);
                }
                w3_game::world::Request::StopMusic(_) => audio.stop_music(),
                w3_game::world::Request::PlayThematic(path) => audio.play_thematic(&path),
                w3_game::world::Request::EndThematic => audio.end_thematic(),
                w3_game::world::Request::ResumeMusic => audio.resume_music(),
                w3_game::world::Request::MusicVolume(v) => audio.set_script_music_volume(v),
                w3_game::world::Request::SoundEnvironment(name) => audio.set_environment(&name),
                w3_game::world::Request::SoundOffset { sound, ms } => {
                    if let Some(&id) = self.voices.get(&sound) {
                        audio.seek(id, ms);
                    }
                }
                w3_game::world::Request::MusicOffset(ms) => audio.seek_music(ms),
                w3_game::world::Request::SoundCone(h) => {
                    if let (Some(&id), Some(w3_game::types::Obj::Sound(s))) = (self.voices.get(&h), g.world.handles.get(h)) {
                        if let (Some((i, o, v)), Some(d)) = (s.cone, s.cone_dir) {
                            audio.set_cone(id, i, o, v, [d.0, d.1, d.2]);
                        }
                    }
                }
                w3_game::world::Request::UiSound { players, label } if players & (1 << local) != 0 => {
                    audio.play_label(&label, None);
                }
                w3_game::world::Request::WorldSound { label, x, y, z } => {
                    if g.world.fog_state(x, y, local) == w3_game::fog::FOG_VISIBLE {
                        audio.play_label(&label, Some([x, y, z]));
                    }
                }
                _ => {}
            }
        }
        // Voices drop once done; the game itself times its sounds (GetSoundIsPlaying,
        // TriggerWaitForSound).
        self.voices.retain(|_, id| audio.is_playing(*id));
        // Animation sound events of units and doodads the local player can see.
        let mut events: Vec<([u8; 4], [f32; 3])> = Vec::new();
        let mut drain = |inst: &mut ModelInstance| {
            if inst.sound_events.is_empty() {
                return;
            }
            let p = inst.transform.w_axis;
            for e in inst.sound_events.drain(..) {
                if inst.visible {
                    events.push((e, [p.x, p.y, p.z]));
                }
            }
        };
        for v in self.units.values_mut() {
            drain(&mut v.inst);
        }
        for (inst, _) in self.dests.values_mut() {
            drain(inst);
        }
        for inst in &mut self.instances {
            drain(inst);
        }
        // A missile's impact sounds from its model's death, an effect's from its own.
        for v in self.missiles.values_mut() {
            drain(&mut v.inst);
        }
        for v in self.effects.values_mut() {
            drain(&mut v.inst);
        }
        for (code, pos) in events {
            let code = String::from_utf8_lossy(&code).to_ascii_uppercase();
            if let Some(label) = audio.anim_lookups.get(&code).cloned() {
                audio.play_label(&label, Some(pos));
            }
        }
        let t = self.camera.target;
        // Looping sounds: units moving or under construction that the local player sees,
        // and doodads, within the label's cutoff.
        let mut want: Vec<(LoopKey, String, [f32; 3], f32, f32)> = Vec::new();
        let in_range = |audio: &w3_audio::Audio, label: &str, p: [f32; 3]| {
            let Some(d) = audio.def(label) else { return false };
            let r = if d.cutoff > 0.0 { d.cutoff } else { d.max_distance };
            (p[0] - t.x).powi(2) + (p[1] - t.y).powi(2) + (p[2] - t.z).powi(2) <= r * r
        };
        for (&h, v) in &self.units {
            let Some(u) = g.world.unit(h) else { continue };
            if !v.inst.visible || u.dead {
                continue;
            }
            let Some(o) = g.world.objects.units.get(u.type_id) else { continue };
            let p = v.inst.transform.w_axis;
            let p = [p.x, p.y, p.z];
            let fades = (o.real("LoopingSoundFadeIn"), o.real("LoopingSoundFadeOut"));
            if let Some(label) = g.world.fire_sound(h).filter(|l| in_range(audio, l, p)) {
                want.push((LoopKey::Fire(h), label, p, 0.0, 0.0));
            }
            let (key, label) = if u.constructing.is_some() {
                (LoopKey::Building(h), o.str("BuildingSoundLabel"))
            } else if u.anim.starts_with("walk") && self.options.movement {
                (LoopKey::Moving(h), o.str("MovementSoundLabel"))
            } else {
                continue;
            };
            if !label.is_empty() && in_range(audio, &label, p) {
                want.push((key, label, p, fades.0, fades.1));
            }
        }
        // Doodads' and weather's ambient sounds go with the Ambient Sounds option.
        let ambient = self.options.ambient;
        for (i, (label, p)) in self.doodad_loops.iter().enumerate() {
            if ambient && in_range(audio, label, *p) {
                want.push((LoopKey::Doodad(i), label.clone(), *p, 0.0, 0.0));
            }
        }
        self.loops.retain(|k, (id, fade_out)| {
            let keep = want.iter().any(|w| w.0 == *k) && audio.is_playing(*id);
            if !keep {
                audio.fade_out(*id, *fade_out);
            }
            keep
        });
        for (key, label, p, fade_in, fade_out) in want {
            match self.loops.get(&key) {
                Some((id, _)) => audio.set_position(*id, p),
                None => {
                    if let Some(id) = audio.play_label_repeating(&label, Some(p)) {
                        if fade_in > 0.0 {
                            audio.fade_in(id, fade_in);
                        }
                        self.loops.insert(key, (id, fade_out));
                    }
                }
            }
        }
        // Weather ambience plays while the camera is inside an enabled effect's rect.
        let mut want = Vec::new();
        for (h, w) in g.world.weathers.iter().enumerate() {
            let Some(w) = w else { continue };
            let r = w.rect;
            if ambient && w.enabled && (r.min_x..=r.max_x).contains(&t.x) && (r.min_y..=r.max_y).contains(&t.y) {
                if let Some(label) = self.weather.ambient(w.id) {
                    want.push((h as u32, label));
                }
            }
        }
        self.weather_sounds.retain(|h, id| {
            let keep = want.iter().any(|(w, _)| w == h);
            if !keep {
                audio.stop(*id);
            }
            keep
        });
        for (h, label) in want {
            if !self.weather_sounds.contains_key(&h) {
                if let Some(id) = audio.play_label_looping(&label) {
                    self.weather_sounds.insert(h, id);
                }
            }
        }
        let (sound, music) = self.options.volumes();
        audio.set_volumes(sound, music);
        audio.set_environmental_effects(self.options.environmental);
        if let Some(g) = self.game.as_ref() {
            audio.set_channel_gains(g.world.channel_gains());
            // Each stacked sound plays once, from its place nearest the listener within
            // its cutoff: the listener's own spot inside a rect, else the rect's nearest
            // edge, or a unit (FUN_6f340d10, FUN_6f3411b0).
            let w = &g.world;
            let mut nearest: HashMap<String, (f32, [f32; 3], u32)> = HashMap::default();
            for st in &w.stacked_sounds {
                let Some(w3_game::types::Obj::Sound(s)) = w.handles.get(st.sound) else { continue };
                let (x, y) = match st.unit {
                    Some(u) => match w.unit(u) {
                        Some(u) if !u.hidden => (u.x, u.y),
                        _ => continue,
                    },
                    None => ((st.x - st.width * 0.5).max(t.x).min(st.x + st.width * 0.5), (st.y - st.height * 0.5).max(t.y).min(st.y + st.height * 0.5)),
                };
                let inside = st.unit.is_none() && (x, y) == (t.x, t.y);
                let z = if inside { t.z } else { w.ground_z(x, y) };
                let d = (x - t.x).powi(2) + (y - t.y).powi(2);
                let cutoff = s.label.as_deref().and_then(|l| audio.def(l)).map_or(s.cutoff, |d| d.cutoff);
                if cutoff > 0.0 && d > cutoff * cutoff {
                    continue;
                }
                let key = st.file.to_ascii_lowercase();
                if nearest.get(&key).is_none_or(|n| d < n.0) {
                    nearest.insert(key, (d, [x, y, z], st.sound));
                }
            }
            self.stacked_voices.retain(|k, id| {
                let keep = nearest.contains_key(k) && audio.is_playing(*id);
                if !keep {
                    audio.stop(*id);
                }
                keep
            });
            for (k, (_, p, h)) in nearest {
                match self.stacked_voices.get(&k) {
                    Some(&id) => audio.set_position(id, p),
                    None => {
                        let Some(w3_game::types::Obj::Sound(s)) = w.handles.get(h) else { continue };
                        let def = s.label.as_deref().and_then(|l| audio.def(l)).cloned();
                        let d = def.map_or((s.min_dist, s.max_dist, s.cutoff), |d| (d.min_distance, d.max_distance, d.cutoff));
                        let id = audio.play_file(&s.path, s.volume.clamp(0, 127) as f32 / 127.0, s.pitch.max(0.01), Some(p), d, true);
                        if let Some(id) = audio.set_channel(id, s.channel) {
                            self.stacked_voices.insert(k, id);
                        }
                    }
                }
            }
        }
        audio.update([t.x, t.y, t.z]);
    }

    fn load_dnc(chain: &w3_mpq::Chain, path: &str) -> Option<w3_formats::mdx::Model> {
        let p = if path.to_ascii_lowercase().ends_with(".mdl") { format!("{}.mdx", &path[..path.len() - 4]) } else { path.to_string() };
        chain.read(&p).ok().and_then(|b| w3_formats::mdx::Model::parse(&b).ok())
    }

    /// Ground splats (Splats\UberSplatData.slk): a structure's UnitUI uberSplat from the
    /// start of its construction until it decays after death, and scripts' ubersplats.
    /// Each fades from its start color to its middle over BirthTime, holds, and fades to
    /// its end over Decay once its owner is gone; it is twice its Scale across.
    fn ubersplat_decals(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, assets: &mut Assets) -> Vec<w3_render::decal::Decal> {
        let Some(g) = &self.game else { return vec![] };
        let w = &g.world;
        let local = w.local_player;
        let slk = &self.uber_slk;
        let num = |row: &str, col: &str| -> f32 {
            match slk.get(row, col) {
                Some(w3_formats::slk::Value::Num(n)) => *n as f32,
                Some(v) => v.as_str().trim().parse().unwrap_or(0.0),
                None => 0.0,
            }
        };
        let color = |row: &str, phase: &str| [num(row, &format!("{phase}R")), num(row, &format!("{phase}G")), num(row, &format!("{phase}B")), num(row, &format!("{phase}A"))].map(|v| (v / 255.0).clamp(0.0, 1.0));
        let mut wanted: Vec<(u32, String, f32, f32, Option<f32>, [f32; 4])> = Vec::new();
        for &h in &w.unit_order {
            let Some(u) = w.unit(h) else { continue };
            let Some(o) = w.objects.units.get(u.type_id) else { continue };
            let code = o.str("uberSplat");
            // An uprooted ancient leaves its splat behind it (measured: NightElf01's Tree
            // of Life, uprooted by its script, stands on bare grass).
            if code.is_empty() || u.hidden || u.extra.uprooted || w.fog_state(u.x, u.y, local) == w3_game::fog::FOG_MASKED {
                continue;
            }
            let dead_for = u.dead.then(|| w.time - u.death_time);
            wanted.push((h, code, u.x, u.y, dead_for, [1.0; 4]));
        }
        for (h, o) in w.handles.of_kind(w3_game::types::kind::UBERSPLAT) {
            if let w3_game::types::Obj::Ubersplat(s) = o {
                if s.shown && (s.render || s.render_always) && s.age.is_some() {
                    // CreateUbersplat's noBirthTime starts it past its birth.
                    if s.no_birth {
                        self.splat_births.entry(h).or_insert(f32::NEG_INFINITY);
                    }
                    wanted.push((h, s.name.clone(), s.x, s.y, None, s.color.map(|c| c as f32 / 255.0)));
                }
            }
        }
        let now = self.time;
        self.splat_births.retain(|h, _| wanted.iter().any(|x| x.0 == *h));
        let mut out = Vec::new();
        for (h, code, x, y, dead_for, tint) in wanted {
            if slk.rows.get(&code).is_none() {
                continue;
            }
            let born = *self.splat_births.entry(h).or_insert(now);
            let age = now - born;
            let (birth, decay) = (num(&code, "BirthTime").max(0.001), num(&code, "Decay").max(0.001));
            let (start, mid, end) = (color(&code, "Start"), color(&code, "Middle"), color(&code, "End"));
            let lerp = |a: [f32; 4], b: [f32; 4], t: f32| [0, 1, 2, 3].map(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0));
            let mut c = if age < birth { lerp(start, mid, age / birth) } else { mid };
            if let Some(d) = dead_for {
                if d >= decay {
                    continue;
                }
                c = lerp(mid, end, d / decay);
            }
            let c = [c[0] * tint[0], c[1] * tint[1], c[2] * tint[2], c[3] * tint[3]];
            let dir = slk.get(&code, "Dir").map(|v| v.as_str()).unwrap_or_default();
            let file = slk.get(&code, "file").map(|v| v.as_str()).unwrap_or_default();
            let texture = assets.textures.get_or_white(device, queue, &format!("{dir}\\{file}.blp"));
            let size = num(&code, "Scale") * 2.0;
            out.push(w3_render::decal::Decal { texture, center: [x, y, self.terrain.height_at(x, y)], size: [size, size], color: c, additive: num(&code, "BlendMode") != 0.0 });
        }
        out
    }

    /// Images (CreateImage) laid on the ground: those shown, rendered always
    /// (SetImageRenderAlways, flag 0x40) or rendered where not fogged (SetImageRender,
    /// 0x20); each spans its size from its position less its origin, in its color.
    fn image_decals(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, assets: &mut Assets) -> Vec<w3_render::decal::Decal> {
        let Some(g) = &self.game else { return vec![] };
        let w = &g.world;
        let mut out = Vec::new();
        for (_, o) in w.handles.of_kind(w3_game::types::kind::IMAGE) {
            let w3_game::types::Obj::Image(i) = o else { continue };
            let (x0, y0) = (i.pos[0] - i.origin[0], i.pos[1] - i.origin[1]);
            let (cx, cy) = (x0 + i.size[0] / 2.0, y0 + i.size[1] / 2.0);
            let seen = i.render && w.fog_state(cx, cy, w.local_player) == w3_game::fog::FOG_VISIBLE;
            if !i.shown || !(i.render_always || seen) {
                continue;
            }
            let texture = assets.textures.get_or_white(device, queue, &i.file);
            let z = i.constant_height.unwrap_or_else(|| self.terrain.height_at(cx, cy));
            out.push(w3_render::decal::Decal { texture, center: [cx, cy, z], size: [i.size[0], i.size[1]], color: i.color.map(|c| c as f32 / 255.0), additive: false });
        }
        out
    }

    /// Units' and items' shadow images on the ground (see crate::shadows).
    fn shadow_decals(&self, device: &wgpu::Device, queue: &wgpu::Queue, assets: &mut Assets) -> Vec<w3_render::decal::Decal> {
        let Some(g) = &self.game else { return vec![] };
        let w = &g.world;
        let color = crate::shadows::image_color(w);
        let mut out = Vec::new();
        let mut push = |name: &str, x: f32, y: f32, size: [f32; 2], at: [f32; 2]| {
            if name.is_empty() || name == "_" {
                return;
            }
            let texture = assets.textures.get_or_white(device, queue, &format!("ReplaceableTextures\\Shadows\\{name}.blp"));
            let (cx, cy) = (x - at[0] + size[0] / 2.0, y - at[1] + size[1] / 2.0);
            out.push(w3_render::decal::Decal { texture, center: [cx, cy, self.terrain.height_at(cx, cy)], size, color, additive: false });
        };
        for (&h, v) in &self.units {
            let Some(u) = w.unit(h) else { continue };
            if !v.inst.visible || u.dead || u.hidden {
                continue;
            }
            let Some(o) = w.objects.units.get(u.type_id) else { continue };
            push(&o.str("unitShadow"), u.x, u.y, [o.real("shadowW"), o.real("shadowH")], [o.real("shadowX"), o.real("shadowY")]);
        }
        let pair = |k: &str, d: f32| {
            let v: Vec<f32> = w.misc.get_list("Misc", k).iter().filter_map(|x| x.trim().parse().ok()).collect();
            [v.first().copied().unwrap_or(d), v.get(1).copied().unwrap_or(d)]
        };
        let (file, size, at) = (w.misc.get_str("Misc", "ItemShadowFile").unwrap_or_default(), pair("ItemShadowSize", 120.0), pair("ItemShadowOffset", 50.0));
        for (&h, inst) in &self.items {
            let Some(w3_game::types::Obj::Item(it)) = w.handles.get(h) else { continue };
            if inst.visible && it.visible && it.owner_unit == 0 {
                push(file.trim(), it.x, it.y, size, at);
            }
        }
        out
    }

    /// One of the eight indicator slots (CWorldFrameWar3 +0x378), replacing the oldest;
    /// one on the same widget starts again.
    fn add_indicator(&mut self, widget: u32, color: [f32; 4], flash: Option<[f32; 4]>, size: Option<f32>) {
        self.indicators.retain(|i| i.widget != widget);
        if self.indicators.len() >= 8 {
            self.indicators.remove(0);
        }
        self.indicators.push(Indicator { widget, color, start: self.time, flash, size });
    }

    /// An indicator on a widget (FUN_6f3818b0: for an order's target, and for
    /// UnitAddIndicator and AddIndicator, FUN_6f1f7850 and FUN_6f218210, with their
    /// color): its circle in the color given, else a unit's in its circle color at
    /// alpha 0xf0 and another widget's in [SelectionCircle] ColorNeutral; a
    /// destructable's model flashing in the color given, else in TargetingColors'
    /// SelTargetColor (FUN_6f380df0).
    fn widget_indicator(&mut self, target: u32, given: Option<[f32; 4]>) {
        let Some(g) = self.game.as_ref() else { return };
        let w = &g.world;
        let neutral = misc_argb(w, "SelectionCircle", "ColorNeutral", [1.0, 1.0, 0.0, 1.0]);
        let sel_target = misc_argb(w, "TargetingColors", "SelTargetColor", [240.0 / 255.0, 200.0 / 255.0, 0.0, 1.0]);
        let (color, flash) = match w.handles.get(target) {
            Some(w3_game::types::Obj::Unit(u)) => {
                let c = Self::circle_color(w, u);
                (given.unwrap_or([c[0], c[1], c[2], 240.0 / 255.0]), None)
            }
            Some(w3_game::types::Obj::Destructable(_)) => (given.unwrap_or(neutral), Some(given.unwrap_or(sel_target))),
            Some(_) => (given.unwrap_or(neutral), None),
            None => return,
        };
        self.add_indicator(target, color, flash, None);
    }

    /// The widget an order went to takes an indicator (FUN_6f3818b0).  One the local
    /// player does not see is clicked as its fog ghost (FUN_6f392fa0 and FUN_6f3a9020
    /// give it to FUN_6f3814e0): a unit's circle in how the local player stands toward
    /// its owner at alpha 0xf0; a destructable's (its ghost's word +0x48 0x400,
    /// FUN_6f6da850) in ColorNeutral and twice ScaleFactor wide, its ghost's type
    /// having no unit scale (FUN_6f343800 giving 1), the ghost flashing in
    /// SelTargetColor (FUN_6f380c90).
    fn target_indicator(&mut self, target: u32) {
        let Some(g) = self.game.as_ref() else { return };
        let w = &g.world;
        let local = w.local_player;
        let ghost = match w.handles.get(target) {
            Some(w3_game::types::Obj::Unit(u)) if !w.unit_visible_to(target, local) => {
                let c = Self::standing_color(w, u.owner);
                Some(([c[0], c[1], c[2], 240.0 / 255.0], None, None))
            }
            Some(w3_game::types::Obj::Destructable(d)) if w.fog_state(d.x, d.y, local) != w3_game::fog::FOG_VISIBLE => {
                let neutral = misc_argb(w, "SelectionCircle", "ColorNeutral", [1.0, 1.0, 0.0, 1.0]);
                let sel_target = misc_argb(w, "TargetingColors", "SelTargetColor", [240.0 / 255.0, 200.0 / 255.0, 0.0, 1.0]);
                Some((neutral, Some(sel_target), Some(2.0 * w.misc_f32("ScaleFactor", 72.0))))
            }
            _ => None,
        };
        match ghost {
            Some((color, flash, size)) => self.add_indicator(target, color, flash, size),
            None => self.widget_indicator(target, None),
        }
    }

    /// The point an order went to takes TargetPointConfirm, played again from its
    /// start (FUN_6f380fd0): in [SelectionCircle] ColorEnemy for an attack (the order
    /// at 0x6fb77dd0), else ColorFriend.
    fn confirm_point(&mut self, x: f32, y: f32, order: i32) {
        let Some(g) = self.game.as_ref() else { return };
        let (key, default) = if order == w3_game::natives::basic::order_id("attack") { ("ColorEnemy", [1.0, 0.0, 0.0, 1.0]) } else { ("ColorFriend", [0.0, 1.0, 0.0, 1.0]) };
        self.feedback.confirm_at = Some((x, y, misc_argb(&g.world, "SelectionCircle", key, default)));
    }

    fn selection_decals(&self, device: &wgpu::Device, queue: &wgpu::Queue, assets: &mut Assets) -> Vec<w3_render::decal::Decal> {
        let Some(g) = &self.game else { return vec![] };
        let w = &g.world;
        let misc = &w.misc;
        let num = |k: &str, d: f32| misc.get_str("SelectionCircle", k).and_then(|v| v.trim().parse().ok()).unwrap_or(d);
        let argb = |k: &str| {
            let v: Vec<f32> = misc.get_list("SelectionCircle", k).iter().filter_map(|x| x.trim().parse().ok()).collect();
            if v.len() == 4 { [v[1] / 255.0, v[2] / 255.0, v[3] / 255.0, v[0] / 255.0] } else { [0.0, 1.0, 0.0, 1.0] }
        };
        let mut out = Vec::new();
        // Indicators: a circle the size of the widget's selection circle, under it while
        // it blinks on (FUN_6f38da30 showing it then, FUN_6f78ad30 choosing its texture
        // by its size).
        for i in self.indicators.iter().filter(|i| i.shown(self.time)) {
            let h = i.widget;
            let Some((x, y)) = w.unit(h).map(|u| { let p = self.unit_pose(w, u).0; (p.x, p.y) }).or_else(|| w.widget_pos(h)) else { continue };
            let size = i.size.unwrap_or_else(|| match w.handles.get(h) {
                Some(w3_game::types::Obj::Unit(u)) => w.objects.units.get(u.type_id).map_or(1.0, |o| o.real("scale")) * num("ScaleFactor", 72.0),
                Some(w3_game::types::Obj::Destructable(d)) => w.objects.destructables.get(d.type_id).map_or(128.0, |o| o.real("selcircsize")),
                Some(w3_game::types::Obj::Item(it)) => w.objects.items.get(it.type_id).map_or(1.0, |o| o.real("scale")) * num("ScaleFactor", 72.0),
                _ => num("ScaleFactor", 72.0),
            });
            let sizes = num("NumSizes", 3.0) as usize;
            let idx = (0..sizes.saturating_sub(1)).find(|k| size <= num(&format!("Size{k:02}"), f32::MAX)).unwrap_or(sizes.saturating_sub(1));
            let Some(tex) = misc.get_str("SelectionCircle", &format!("Texture{idx:02}")) else { continue };
            let texture = assets.textures.get_or_white(device, queue, &format!("{tex}.blp"));
            out.push(w3_render::decal::Decal { texture, center: [x, y, self.terrain.height_at(x, y)], size: [size, size], color: i.color, additive: false });
        }
        // The unit under the pointer, and those a drag's box would select, take their
        // preselection circles (CPreselectUI calling each one's vf 0x190,
        // `FUN_6f691800`): `FUN_6f654a90`'s image, its texture the plain TextureNN (the
        // dotted ones are for another player's selection, `FUN_6f697a10`), unless
        // EnablePreSelect's second argument turned them off (CGameUI +0x29c).
        let mut preselected: Vec<u32> = Vec::new();
        if w.select_allowed.2 {
            let hovered = if crate::touch::cursor_hidden() || self.over_console(self.cursor.0, self.cursor.1, self.screen) { None } else { self.pick_unit(self.cursor.0, self.cursor.1, self.screen) };
            preselected.extend(hovered);
            for h in self.drag_preview(self.screen) {
                if !preselected.contains(&h) {
                    preselected.push(h);
                }
            }
        }
        preselected.retain(|h| !self.selection.contains(h));
        // A chosen destructable: its selcircsize circle; an item: its scale times
        // ScaleFactor (CItem::vf66); both in ColorNeutral.
        let chosen = match self.selected_widget.map(|h| w.handles.get(h)) {
            Some(Some(w3_game::types::Obj::Destructable(d))) => Some((d.x, d.y, w.objects.destructables.get(d.type_id).map_or(128.0, |o| o.real("selcircsize")))),
            Some(Some(w3_game::types::Obj::Item(it))) => Some((it.x, it.y, w.objects.items.get(it.type_id).map_or(1.0, |o| o.real("scale")) * num("ScaleFactor", 72.0))),
            _ => None,
        };
        if let Some((cx, cy, size)) = chosen {
            let sizes = num("NumSizes", 3.0) as usize;
            let mut idx = sizes.saturating_sub(1);
            for i in 0..sizes.saturating_sub(1) {
                if size <= num(&format!("Size{i:02}"), f32::MAX) {
                    idx = i;
                    break;
                }
            }
            if let Some(tex) = misc.get_str("SelectionCircle", &format!("Texture{idx:02}")) {
                let texture = assets.textures.get_or_white(device, queue, &format!("{tex}.blp"));
                out.push(w3_render::decal::Decal { texture, center: [cx, cy, self.terrain.height_at(cx, cy)], size: [size, size], color: argb("ColorNeutral"), additive: false });
            }
        }
        for &h in self.selection.iter().chain(&preselected) {
            let Some(u) = w.unit(h) else { continue };
            let Some(o) = w.objects.units.get(u.type_id) else { continue };
            // UI\MiscData.txt [SelectionCircle]: size = SLK scale x ScaleFactor; the texture
            // is chosen by the first SizeNN at least that large.
            let size = o.real("scale") * num("ScaleFactor", 72.0);
            let sizes = num("NumSizes", 3.0) as usize;
            let mut idx = sizes.saturating_sub(1);
            for i in 0..sizes.saturating_sub(1) {
                if size <= num(&format!("Size{i:02}"), f32::MAX) {
                    idx = i;
                    break;
                }
            }
            let Some(tex) = misc.get_str("SelectionCircle", &format!("Texture{idx:02}")) else { continue };
            let texture = assets.textures.get_or_white(device, queue, &format!("{tex}.blp"));
            let p = self.unit_pose(w, u).0;
            out.push(w3_render::decal::Decal {
                texture,
                center: [p.x, p.y, self.terrain.height_at(p.x, p.y)],
                size: [size, size],
                color: Self::circle_color(w, u),
                additive: false,
            });
        }
        out
    }

    /// A structure awaiting its placement: its footprint's cells under the pointer,
    /// translucent green where it can be built and red where not (CPlacementBox,
    /// 0x4000f000 and 0x40f00000).
    fn placement_decals(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, assets: &mut Assets) -> Vec<w3_render::decal::Decal> {
        let Some(id) = self.placing else { return Vec::new() };
        let Some((x, y)) = self.ground_at(self.cursor.0, self.cursor.1, self.screen) else { return Vec::new() };
        let Some(g) = self.game.as_mut() else { return Vec::new() };
        let (x, y) = g.world.snap_placement(id, x, y);
        let cells = g.world.placement_cells(id, x, y);
        let texture = assets.textures.get_or_white(device, queue, "");
        let argb = |c: u32| [((c >> 16) & 0xff) as f32 / 255.0, ((c >> 8) & 0xff) as f32 / 255.0, (c & 0xff) as f32 / 255.0, (c >> 24) as f32 / 255.0];
        cells
            .into_iter()
            .map(|((cx, cy), ok)| w3_render::decal::Decal {
                texture: texture.clone(),
                center: [cx, cy, self.terrain.height_at(cx, cy)],
                size: [32.0, 32.0],
                color: argb(if ok { 0x4000f000 } else { 0x40f00000 }),
                additive: false,
            })
            .collect()
    }

    /// While a spell with an area awaits its target, the race's PlacementCursor
    /// (SpellAreaOfEffect) on the ground under the pointer, as wide as the area.
    fn area_cursor_decal(&self, device: &wgpu::Device, queue: &wgpu::Queue, assets: &mut Assets) -> Option<w3_render::decal::Decal> {
        let order = self.targeting?;
        let g = self.game.as_ref()?;
        let &h = self.selection.first()?;
        let a = g.world.ability_for_order(h, order)?;
        let lvl = g.world.ability_level(h, a).max(1) as u32;
        let area = g.world.data(a, "Area", lvl);
        if area <= 0.0 {
            return None;
        }
        let (x, y) = self.ground_at(self.cursor.0, self.cursor.1, self.screen)?;
        let tex = assets.frames.skin_value("PlacementCursor")?;
        let texture = assets.textures.get_or_white(device, queue, tex.trim_matches('"'));
        Some(w3_render::decal::Decal { texture, center: [x, y, self.terrain.height_at(x, y)], size: [area * 2.0, area * 2.0], color: [1.0; 4], additive: false })
    }

    /// The target light while an area spell awaits its target (CTargetMode vf9 with
    /// ability vf176): the point under the pointer, the area, and UI\MiscData.txt
    /// [TargetingColors] TargetLightColor (alpha, red, green, blue).
    fn target_light(&self) -> Option<(f32, f32, f32, [f32; 4])> {
        let order = self.targeting?;
        let g = self.game.as_ref()?;
        let &h = self.selection.first()?;
        let a = g.world.ability_for_order(h, order)?;
        let lvl = g.world.ability_level(h, a).max(1) as u32;
        let area = g.world.data(a, "Area", lvl);
        if area <= 0.0 {
            return None;
        }
        let (x, y) = self.ground_at(self.cursor.0, self.cursor.1, self.screen)?;
        let v: Vec<f32> = g.world.misc.get_list("TargetingColors", "TargetLightColor").iter().filter_map(|s| s.trim().parse().ok()).collect();
        let c = if v.len() == 4 { [v[1] / 255.0, v[2] / 255.0, v[3] / 255.0, v[0] / 255.0] } else { [0.0, 1.0, 0.0, 0.7] };
        Some((x, y, area, c))
    }

    /// World point under a screen position, intersecting the terrain.
    pub fn ground_at(&self, sx: f32, sy: f32, size: (u32, u32)) -> Option<(f32, f32)> {
        let aspect = size.0 as f32 / size.1 as f32;
        let (nx, ny) = (sx / size.0 as f32 * 2.0 - 1.0, 1.0 - sy / size.1 as f32 * 2.0);
        let (o, d) = self.camera.ray(aspect, nx, ny);
        let mut t = 0.0;
        let mut prev = o;
        for _ in 0..2000 {
            t += 8.0;
            let p = o + d * t;
            if p.z <= self.terrain.height_at(p.x, p.y) {
                // Refine between the last two samples.
                let mut a = prev;
                let mut b = p;
                for _ in 0..12 {
                    let m = (a + b) * 0.5;
                    if m.z <= self.terrain.height_at(m.x, m.y) { b = m } else { a = m }
                }
                return Some((b.x, b.y));
            }
            prev = p;
        }
        None
    }

    /// Health bars over units (CPreselectUI's CStatBar): the unit under the pointer's,
    /// or every visible unit's while Alt is held or the Always Show Health Bars option
    /// is on.  A bar is UI\MiscData.txt [SelectionCircle] ScaleFactor times the unit's
    /// scale times 0.0005 wide and 0.004 tall, on black 0.001 around it, its fill
    /// (SimpleHpBarConsoleSmall) colored by life: green to yellow above 60%, then red
    /// with less green (FUN_6f3daba0).  It sits on top of the unit's stand sequence's
    /// extent (measured from the original).
    fn health_bar_draws(&self, db: &w3_ui::FrameDb, size: (u32, u32)) -> Vec<w3_ui::Draw> {
        let Some(g) = self.game.as_ref() else { return Vec::new() };
        let w = &g.world;
        if self.hud.as_ref().is_some_and(|h| h.cinematic) {
            return Vec::new();
        }
        let all = self.alt_held || self.options.healthbars;
        // The port's own option: bars over the selection and every hurt unit, friend or
        // foe (beside the hovered one).
        let some = !all && self.options.healthbars_damaged;
        let hovered = if all || crate::touch::cursor_hidden() { None } else { self.pick_unit(self.cursor.0, self.cursor.1, size) };
        // Nothing in the world is pointed at under the console or while a window over
        // it is open.
        let pointed = !(self.over_console(self.cursor.0, self.cursor.1, size) || self.window_open());
        let hovered = hovered.filter(|_| pointed);
        if !pointed && !all && !some {
            return Vec::new();
        }
        // The interface's width, which its draws span across the screen (laid out at
        // 4:3 and stretched, FrameTree::new), as the pointer maps to it (`to_ui`).
        let width = self.hud.as_ref().map_or(w3_ui::UI_WIDTH, |h| h.tree.width);
        let factor = w.misc.get_str("SelectionCircle", "ScaleFactor").and_then(|v| v.trim().parse().ok()).unwrap_or(72.0) * 0.0005;
        let fill = db.decorate("SimpleHpBarConsoleSmall");
        let mut out = Vec::new();
        for (&h, v) in &self.units {
            let Some(u) = w.unit(h) else { continue };
            let chosen = some && (self.selection.contains(&h) || u.life.ceil() < u.max_life.ceil());
            if !all && hovered != Some(h) && !chosen {
                continue;
            }
            if !v.inst.visible || u.dead || u.hidden || w.is_locust(u) {
                continue;
            }
            let Some(o) = w.objects.units.get(u.type_id) else { continue };
            let mdx = &v.inst.model.mdx;
            let top = w3_render::anim::sequences_named(mdx, "stand").first().and_then(|&s| mdx.sequences.get(s)).map_or(mdx.extent.max[2], |s| s.extent.max[2]);
            let p = v.inst.transform.transform_point3(Vec3::new(0.0, 0.0, top));
            let Some((px, py)) = self.project(p, size) else { continue };
            let (cx, bottom) = (px / size.0 as f32 * width, (1.0 - py / size.1 as f32) * w3_ui::UI_HEIGHT);
            let (bw, bh, border) = (factor * o.real("scale"), 0.004, 0.001);
            let y0 = bottom + border;
            let rect = w3_ui::Rect { x0: cx - bw / 2.0, x1: cx + bw / 2.0, y0, y1: y0 + bh };
            let black = w3_ui::Rect { x0: rect.x0 - border, x1: rect.x1 + border, y0: rect.y0 - border, y1: rect.y1 + border };
            out.push(w3_ui::Draw::Image { texture: String::new(), rect: black, uv: [0.0, 0.0, 1.0, 1.0], color: [0.0, 0.0, 0.0, 1.0], blend: w3_ui::Blend::Alpha, rotated: false });
            let f = (u.life / u.max_life.max(1.0)).clamp(0.0, 1.0);
            let color = if f > 0.6 {
                [(255.0 - (f - 0.5) * 255.0 * 2.0).clamp(0.0, 255.0) / 255.0, 1.0, 0.0, 1.0]
            } else {
                let d = if f > 0.3 { 0.6 } else { 0.8 };
                [1.0, (f / d).min(1.0), 0.0, 1.0]
            };
            let filled = w3_ui::Rect { x1: rect.x0 + bw * f, ..rect };
            out.push(w3_ui::Draw::Image { texture: fill.clone(), rect: filled, uv: [0.0, 0.0, f, 1.0], color, blend: w3_ui::Blend::Alpha, rotated: false });
            if hovered == Some(h) {
                let lines = self.unit_tip_lines(w, h);
                if let Some(hud) = self.hud.as_ref() {
                    hud.unit_tip_draws(db, &lines, cx, black.y1, &mut out);
                }
            }
        }
        // A ground item under the pointer: its name alone, over its model (no bar).
        // (No hover under a finger: touch has no pointer resting anywhere.)
        let finger = crate::touch::cursor_hidden();
        let hovered_item = if hovered.is_none() && !all && !finger { self.pick_item(self.cursor.0, self.cursor.1, size) } else { None };
        if let Some((h, it)) = hovered_item.and_then(|h| w.item(h).map(|it| (h, it.clone()))) {
            if let Some(inst) = self.items.get(&h) {
                let p = inst.transform.transform_point3(Vec3::new(0.0, 0.0, inst.model.mdx.extent.max[2]));
                if let (Some((px, py)), Some(hud)) = (self.project(p, size), self.hud.as_ref()) {
                    let (cx, bottom) = (px / size.0 as f32 * width, (1.0 - py / size.1 as f32) * w3_ui::UI_HEIGHT);
                    let name = w.objects.items.get(it.type_id).map(|o| w.localized(&o.str("Name"))).unwrap_or_default();
                    hud.unit_tip_draws(db, &[(name, [1.0; 4])], cx, bottom, &mut out);
                }
            }
        }
        // A destructable under the pointer: its health bar and name.
        // (The destructable under the pointer looked for every third frame: a map's
        // thousands of trees each frame were a tenth of the frame.)
        let hovered_dest = if hovered.is_none() && hovered_item.is_none() && !all && !finger {
            let (last, found, at) = self.hover_dest.get();
            let n = last.wrapping_add(1);
            // Only a selectable one (debris, a gate) shows itself under the pointer, a
            // tree only to a spell aiming (measured under Wine: the pointer over a tree
            // shows no bar and no name).
            let found = if n % 3 == 0 || at != self.cursor { self.pick_destructable(self.cursor.0, self.cursor.1, size).filter(|&d| self.targeting.is_some() || self.item_target.is_some() || self.destructable_selectable(d)) } else { found };
            self.hover_dest.set((n, found, self.cursor));
            found
        } else {
            None
        };
        if hovered_dest.is_some() {
            if let Some(d) = hovered_dest.and_then(|d| w.handles.get(d).and_then(|o| if let w3_game::types::Obj::Destructable(x) = o { Some((d, x.clone())) } else { None })) {
                let (h, dx) = d;
                if let Some((inst, _)) = self.dests.get(&h) {
                    let mdx = &inst.model.mdx;
                    let p = inst.transform.transform_point3(Vec3::new(0.0, 0.0, mdx.extent.max[2]));
                    if let Some((px, py)) = self.project(p, size) {
                        let (cx, bottom) = (px / size.0 as f32 * width, (1.0 - py / size.1 as f32) * w3_ui::UI_HEIGHT);
                        // As wide as its selection circle (selcircsize), at the units' 72
                        // world units to a ScaleFactor.
                        let circle = w.objects.destructables.get(dx.type_id).map_or(72.0, |o| o.real("selcircsize").max(1.0));
                        let (bw, bh, border) = (factor * circle / 72.0 * dx.scale.max(0.1), 0.004, 0.001);
                        let y0 = bottom + border;
                        let rect = w3_ui::Rect { x0: cx - bw / 2.0, x1: cx + bw / 2.0, y0, y1: y0 + bh };
                        let black = w3_ui::Rect { x0: rect.x0 - border, x1: rect.x1 + border, y0: rect.y0 - border, y1: rect.y1 + border };
                        out.push(w3_ui::Draw::Image { texture: String::new(), rect: black, uv: [0.0, 0.0, 1.0, 1.0], color: [0.0, 0.0, 0.0, 1.0], blend: w3_ui::Blend::Alpha, rotated: false });
                        let f = (dx.life / dx.max_life.max(1.0)).clamp(0.0, 1.0);
                        let filled = w3_ui::Rect { x1: rect.x0 + bw * f, ..rect };
                        let color = if f > 0.6 {
                            [(255.0 - (f - 0.5) * 255.0 * 2.0).clamp(0.0, 255.0) / 255.0, 1.0, 0.0, 1.0]
                        } else {
                            let d = if f > 0.3 { 0.6 } else { 0.8 };
                            [1.0, (f / d).min(1.0), 0.0, 1.0]
                        };
                        out.push(w3_ui::Draw::Image { texture: fill.clone(), rect: filled, uv: [0.0, 0.0, f, 1.0], color, blend: w3_ui::Blend::Alpha, rotated: false });
                        let name = w.localized(&w.objects.destructables.get(dx.type_id).map(|o| o.str("Name")).unwrap_or_default());
                        if let Some(hud) = self.hud.as_ref() {
                            hud.unit_tip_draws(db, &[(name, [1.0; 4])], cx, black.y1, &mut out);
                        }
                    }
                }
            }
        }
        out
    }

    /// The lines of a unit's tip (FUN_6f3d16c0): another player's unit names its owner
    /// in the color of the owner's standing (FUN_6f376e60); a hero gives its proper name
    /// and LEVEL, a hostile neutral its type and LEVEL, a gold mine its type and
    /// COLON_GOLD (FUN_6f3d65c0), and a neutral passive structure its type.
    fn unit_tip_lines(&self, w: &w3_game::World, h: u32) -> Vec<(String, [f32; 4])> {
        let mut out = Vec::new();
        let Some(u) = w.unit(h) else { return out };
        let white = [1.0; 4];
        if u.owner != w.local_player && u.owner < 12 {
            let p = &w.players[u.owner as usize];
            if !p.name.is_empty() {
                out.push((p.name.clone(), Self::standing_color(w, u.owner)));
            }
        }
        let type_name = w.objects.units.get(u.type_id).map(|o| o.str("Name")).unwrap_or_default();
        let level = |l: i32| format!("{} {l}", w.localized("LEVEL"));
        let unit_level = if u.is_hero { u.level } else { w.objects.units.get(u.type_id).map_or(0, |o| o.int("level")) };
        if u.is_hero {
            out.push((if u.proper_name.is_empty() { type_name } else { u.proper_name.clone() }, white));
            if unit_level != 0 {
                out.push((level(unit_level), white));
            }
        } else if u.owner == w3_game::types::PLAYER_NEUTRAL_AGGRESSIVE {
            out.push((type_name, white));
            if unit_level != 0 {
                out.push((level(unit_level), white));
            }
        } else if w.ability_with_code(h, codes::ability::GOLD_MINE).is_some() {
            out.push((type_name, white));
            out.push((format!("{}  {}", w.localized("COLON_GOLD"), u.resource), white));
        } else if u.owner == 15 && u.is_building {
            out.push((type_name, white));
        }
        out
    }

    /// How the local player stands toward a player, as a unit tip names its owner
    /// (FUN_6f340400): an owner sharing control with the local player in UI\MiscData.txt
    /// [SelectionCircle] ColorFriend, one the local player is not allied (passive)
    /// toward in ColorEnemy, others and every player to an observer in ColorNeutral
    /// (each alpha, red, green, blue).  So Mafarazzo TD's creeps name "Enemy" in red.
    /// The local player shares control with itself (its mask's own bit, `FUN_6f1ea970`).
    fn standing_color(w: &w3_game::World, owner: u8) -> [f32; 4] {
        // ALLIANCE_SHARED_CONTROL, the alliance flag the owner's record gives the local
        // player (+0x98 of the record, 0x38 + 16 x 6).
        const SHARED_CONTROL: usize = 6;
        let me = w.local_player;
        let observer = w.players.get(me as usize).is_some_and(|p| p.get_state(w3_game::types::player_state::OBSERVER) != 0);
        let shares = owner == me || w.players.get(owner as usize).is_some_and(|p| p.alliances[me as usize][SHARED_CONTROL]);
        let allied = w3_game::natives::players::is_ally(w, me, owner);
        let key = match (observer, shares, allied) {
            (false, true, _) => "ColorFriend",
            (false, false, false) => "ColorEnemy",
            _ => "ColorNeutral",
        };
        let v: Vec<f32> = w.misc.get_list("SelectionCircle", key).iter().filter_map(|s| s.trim().parse().ok()).collect();
        match v.as_slice() {
            [a, r, g, b] => [r / 255.0, g / 255.0, b / 255.0, a / 255.0],
            _ => [1.0; 4],
        }
    }

    /// A unit's circle color, as its selection circle, its preselection circle, and an
    /// indicator on it take it (`FUN_6f697a10`, `FUN_6f691800`, `FUN_6f3818b0`): how
    /// the local player stands toward its owner, but ColorNeutral for one not a friend
    /// while it is a mechanical critter (its word +0x60's bit 1: set on the unit
    /// CAbilityMechanicalCritter summons, `FUN_6f57f410`, cleared with its buff,
    /// `FUN_6f58dfa0`).
    fn circle_color(w: &w3_game::World, u: &w3_game::types::Unit) -> [f32; 4] {
        let c = Self::standing_color(w, u.owner);
        let critter = u.buffs.iter().any(|b| w.ability_code_str(b.ability) == codes::ability::MECHANICAL_CRITTER);
        if critter && c != misc_argb(w, "SelectionCircle", "ColorFriend", [0.0, 1.0, 0.0, 1.0]) {
            misc_argb(w, "SelectionCircle", "ColorNeutral", [1.0, 1.0, 0.0, 1.0])
        } else {
            c
        }
    }

    /// Text tags (CTextTagManager, 0x6f9a1040): each at its projected world position plus
    /// velocity times age, left-aligned, with a black shadow, fading after the fade point.
    /// Their units span the 4:3 screen as 1 by 0.75, so one is 0.8 interface units
    /// (measured against the original's gold text).
    fn text_tag_draws(&self, db: &w3_ui::FrameDb, size: (u32, u32)) -> Vec<w3_ui::Draw> {
        let Some(g) = self.game.as_ref() else { return Vec::new() };
        let w = &g.world;
        if self.hud.as_ref().is_some_and(|h| h.cinematic) {
            return Vec::new();
        }
        // The interface's width, which its draws span across the screen (laid out at
        // 4:3 and stretched, FrameTree::new), as the pointer maps to it (`to_ui`).
        let width = self.hud.as_ref().map_or(w3_ui::UI_WIDTH, |h| h.tree.width);
        let font = db.decorate("MasterFont");
        let mut out = Vec::new();
        let script_tags = w.handles.of_kind(w3_game::types::kind::TEXT_TAG).filter_map(|(_, o)| if let w3_game::types::Obj::TextTag(t) = o { Some(&**t) } else { None });
        for t in script_tags.chain(w.local_text_tags.iter()) {
            if !t.visible || t.text.is_empty() {
                continue;
            }
            let (x, y, z) = match t.unit {
                Some((u, dz)) => match w.unit(u) {
                    Some(u) if !u.hidden => {
                        let p = self.unit_pose(w, u).0;
                        (p.x, p.y, p.z - u.extra.shown_height.unwrap_or(u.fly_height) + dz)
                    },
                    _ => continue,
                },
                None => (t.x, t.y, t.z),
            };
            let Some((px, py)) = self.project(Vec3::new(x, y, z), size) else { continue };
            const UNIT: f32 = 0.8;
            let age = self.presentation.text_age(t.age, t.suspended);
            let ux = px / size.0 as f32 * width + t.velocity.0 * age * UNIT;
            let uy = (1.0 - py / size.1 as f32) * w3_ui::UI_HEIGHT + t.velocity.1 * age * UNIT;
            let mut alpha = t.color[3] as f32 / 255.0;
            if !t.permanent && age > t.fadepoint && t.lifespan > t.fadepoint {
                alpha *= (1.0 - (age - t.fadepoint) / (t.lifespan - t.fadepoint)).clamp(0.0, 1.0);
            }
            let em = t.height * UNIT;
            let color = [t.color[0] as f32 / 255.0, t.color[1] as f32 / 255.0, t.color[2] as f32 / 255.0, alpha];
            let tw = db.text_width(&font, em, &t.text);
            let rect = w3_ui::Rect { x0: ux, x1: ux + tw + em, y0: uy, y1: uy + em * 1.2 };
            out.push(w3_ui::Draw::Text { font: font.clone(), size: em, rect, text: t.text.clone(), color, justify_h: w3_ui::Justify::Start, justify_v: w3_ui::Justify::End, shadow: Some(([0.0, 0.0, 0.0, alpha], 0.0015 * UNIT, -0.0015 * UNIT)) });
        }
        out
    }

    fn unit_pose(&self, w: &w3_game::World, u: &w3_game::types::Unit) -> (Vec3, f32) {
        let (mut p, facing) = self.presentation.unit(w, u);
        let mut ground = self.terrain.height_at(p.x, p.y);
        if w.move_kind(u.handle) == w3_game::pathing::Move::Float {
            ground = ground.max(self.terrain.water_at(p.x, p.y).unwrap_or(ground));
        }
        p.z += ground;
        (p, facing)
    }

    pub fn project(&self, p: Vec3, size: (u32, u32)) -> Option<(f32, f32)> {
        self.projector(size)(p)
    }

    /// `project` for many points: the camera's matrix made once.
    pub fn projector(&self, size: (u32, u32)) -> impl Fn(Vec3) -> Option<(f32, f32)> {
        let aspect = size.0 as f32 / size.1 as f32;
        let vp = self.camera.view_proj(aspect);
        move |p: Vec3| {
            let c = vp * p.extend(1.0);
            if c.w <= 0.0 {
                return None;
            }
            Some(((c.x / c.w + 1.0) / 2.0 * size.0 as f32, (1.0 - c.y / c.w) / 2.0 * size.1 as f32))
        }
    }

    /// The unit under a screen position, if any.
    pub fn pick_unit(&self, sx: f32, sy: f32, size: (u32, u32)) -> Option<u32> {
        let g = self.game.as_ref()?;
        let w = &g.world;
        let mut best: Option<(f32, u32)> = None;
        let project = self.projector(size);
        let scale_factor = w.misc_f32("ScaleFactor", 72.0);
        for &h in &w.unit_order {
            let Some(u) = w.unit(h) else { continue };
            if u.hidden || (u.dead && !u.is_building) || w.is_locust(u) {
                continue;
            }
            let o = w.objects.units.get(u.type_id);
            let radius = o.map_or(32.0, |o| o.real("scale") * scale_factor * 0.5).max(16.0);
            let p = self.unit_pose(w, u).0 + Vec3::Z * radius * 0.5;
            let Some(c) = project(p) else { continue };
            let Some(e) = project(p + Vec3::X * radius) else { continue };
            let r = (e.0 - c.0).abs().max(8.0);
            let d = (c.0 - sx).hypot(c.1 - sy);
            if d <= r && best.is_none_or(|b| d < b.0) {
                best = Some((d, h));
            }
        }
        best.map(|b| b.1)
    }

    /// The living destructable under a screen position, if any.
    pub fn pick_destructable(&self, sx: f32, sy: f32, size: (u32, u32)) -> Option<u32> {
        let g = self.game.as_ref()?;
        let w = &g.world;
        let mut best: Option<(f32, u32)> = None;
        let project = self.projector(size);
        // (Nothing a quarter of the screen's height from the point reaches it.)
        let far = size.1 as f32 * 0.25;
        for &h in &w.destructable_order {
            let Some(w3_game::types::Obj::Destructable(d)) = w.handles.get(h) else { continue };
            if d.life <= 0.0 || !d.visible {
                continue;
            }
            let Some((inst, _)) = self.dests.get(&h) else { continue };
            // The model's collision shapes, as the original picks (its ray against the
            // COLLISIONSHAPE nodes; a barrel's is the barrel, a tree's its trunk and
            // crown), so a tap beside one no longer takes it.
            let shapes = &inst.model.mdx.collision_shapes;
            if !shapes.is_empty() {
                let Some(base) = project(Vec3::new(d.x, d.y, d.z)) else { continue };
                if (base.0 - sx).abs() > far || (base.1 - sy).abs() > far * 2.0 {
                    continue;
                }
                if let Some(dd) = shapes.iter().filter_map(|c| shape_hit(inst.transform, &c.shape, &project, sx, sy)).reduce(f32::min) {
                    if best.is_none_or(|b| dd < b.0) {
                        best = Some((dd, h));
                    }
                }
                continue;
            }
            // Without shapes, the model's bounds: its height, and a radius at the canopy.
            let ext = inst.model.mdx.extent;
            let radius = ((ext.max[0] - ext.min[0]).max(ext.max[1] - ext.min[1]) * 0.35 * d.scale).max(24.0);
            let height = ext.max[2] * d.scale * 0.8;
            let Some(base) = project(Vec3::new(d.x, d.y, d.z)) else { continue };
            if (base.0 - sx).abs() > far || (base.1 - sy).abs() > far * 2.0 {
                continue;
            }
            let Some(top) = project(Vec3::new(d.x, d.y, d.z + height)) else { continue };
            let Some(e) = project(Vec3::new(d.x + radius, d.y, d.z)) else { continue };
            let r = (e.0 - base.0).abs().max(8.0);
            let (vx, vy) = (top.0 - base.0, top.1 - base.1);
            let len2 = (vx * vx + vy * vy).max(1e-3);
            let t = (((sx - base.0) * vx + (sy - base.1) * vy) / len2).clamp(0.0, 1.0);
            let dd = (base.0 + vx * t - sx).hypot(base.1 + vy * t - sy);
            if dd <= r && best.is_none_or(|b| dd < b.0) {
                best = Some((dd, h));
            }
        }
        best.map(|b| b.1)
    }

    /// Whether a destructable is selectable (DestructableData's selectable: debris and
    /// gates, not trees).
    fn destructable_selectable(&self, d: u32) -> bool {
        let Some(g) = self.game.as_ref() else { return false };
        match g.world.handles.get(d) {
            Some(w3_game::types::Obj::Destructable(x)) => g.world.objects.destructables.get(x.type_id).is_some_and(|o| o.int("selectable") != 0),
            _ => false,
        }
    }

    /// The destructable a right click (or a tap ordering) takes as its target: a
    /// selectable one, or a tree a selected unit's smart order takes (a worker's to
    /// harvest); other trees are the ground under them.
    fn pick_order_destructable(&self, sx: f32, sy: f32, size: (u32, u32)) -> Option<u32> {
        let d = self.pick_destructable(sx, sy, size)?;
        let g = self.game.as_ref()?;
        let local = g.world.local_player;
        let takes = self.destructable_selectable(d) || self.selection.iter().any(|&h| w3_game::natives::players::controls(&g.world, local, h) && g.world.smart_takes_destructable(h, d));
        takes.then_some(d)
    }

    /// Whether the player may act: EnableUserControl and EnableUserUI both allow it
    /// (FUN_6f376f60); cinematics and fades take it away.
    pub fn user_control(&self) -> bool {
        self.game.as_ref().is_none_or(|g| g.world.cinematic.user_control && g.world.cinematic.user_ui)
    }

    /// Makes a subgroup of the selection the active one: its units lead the selection,
    /// its first the portrait's (the group panel keeps its order).
    fn activate_subgroup(&mut self, group: &[u32]) {
        let mut ordered: Vec<u32> = group.iter().copied().filter(|h| self.selection.contains(h)).collect();
        ordered.extend(self.selection.iter().copied().filter(|h| !group.contains(h)));
        self.selection = ordered;
    }

    /// Selects with a click or a drag rectangle, the way the local player would.
    pub fn select(&mut self, a: (f32, f32), b: (f32, f32), size: (u32, u32), add: bool) {
        if !self.user_control() {
            return;
        }
        let Some(g) = self.game.as_ref() else { return };
        // EnableSelect and EnableDragSelect.
        let dragged = (a.0 - b.0).abs() >= 4.0 || (a.1 - b.1).abs() >= 4.0;
        if !g.world.select_allowed.0 || dragged && !g.world.select_allowed.1 {
            return;
        }
        let local = g.world.local_player;
        let w = &g.world;
        let shared = |h: u32| shares_control(w, h);
        let fixed = |h: u32| fixed_kind(w, h);
        let controls = |h: u32| w3_game::natives::players::controls(w, local, h);
        let lead = self.selection.first().copied();
        let mut picked: Vec<u32> = Vec::new();
        // A click on one unit (not its kind on the screen).
        let mut single = None;
        if (a.0 - b.0).abs() < 4.0 && (a.1 - b.1).abs() < 4.0 {
            if let Some(h) = self.pick_unit(b.0, b.1, size) {
                picked.push(h);
                single = Some(h);
                // Ctrl or a second click on the same unit: the player's units of its
                // type on the screen.
                let double = self.last_pick.is_some_and(|(p, t)| p == h && self.time - t < 0.4);
                self.last_pick = Some((h, self.time));
                if let Some(t) = w.unit(h).filter(|_| controls(h) && (self.ctrl_held || double)).map(|u| u.type_id) {
                    single = None;
                    for &o in &w.unit_order {
                        if o == h || picked.len() >= 12 {
                            continue;
                        }
                        let Some(u) = w.unit(o).filter(|u| controls(o) && u.type_id == t && !u.dead && !u.hidden) else { continue };
                        if self.project(self.unit_pose(w, u).0, size).is_some_and(|(px, py)| px >= 0.0 && py >= 0.0 && px <= size.0 as f32 && py <= size.1 as f32) {
                            picked.push(o);
                        }
                    }
                }
            }
        } else {
            // A box: the units in it, then as FUN_6f391390 keeps them.
            picked = self.units_in_box(a, b, size);
        }
        // A click on no unit may choose a ground item or a selectable destructable.
        let widget = if picked.is_empty() && !dragged && !add {
            self.pick_item(b.0, b.1, size).or_else(|| {
                self.pick_destructable(b.0, b.1, size).filter(|&d| match g.world.handles.get(d) {
                    Some(w3_game::types::Obj::Destructable(x)) => g.world.objects.destructables.get(x.type_id).is_some_and(|o| o.int("selectable") != 0),
                    _ => false,
                })
            })
        } else {
            None
        };
        if picked.is_empty() {
            // A click or a box on no unit leaves the selection as it was (FUN_6f390e20
            // goes on only with a unit, or a widget to choose).
            if widget.is_some() {
                self.selection.clear();
                self.selected_widget = widget;
            }
            return;
        }
        // Whether the units join the selection (Shift) or take its place.
        let join;
        if let Some(h) = single {
            // One unit clicked (FUN_6f396cf0): with Shift, one selected leaves it; one
            // the player shares control of joins a lead they share control of and of
            // its kind (structures and wards with their own); any other takes the
            // selection's place, as without Shift.
            if add && self.selection.contains(&h) {
                self.selection.retain(|&s| s != h);
                return;
            }
            join = add && shared(h) && lead.is_some_and(|l| shared(l) && fixed(l) == fixed(h));
        } else {
            (picked, join) = self.keep_picked(picked, add);
        }
        if join {
            // The selection holds at most 12 (FUN_6f28dbe0).
            for h in picked {
                if !self.selection.contains(&h) && self.selection.len() < 12 {
                    self.selection.push(h);
                }
            }
        } else {
            picked.truncate(12);
            self.selection = picked;
        }
        self.selected_widget = None;
        if let Some(&h) = self.selection.first() {
            self.select_ack(h);
        }
    }

    /// The units standing in a drag's box on the screen (FUN_6f39a1b0).
    fn units_in_box(&self, a: (f32, f32), b: (f32, f32), size: (u32, u32)) -> Vec<u32> {
        let Some(g) = self.game.as_ref() else { return Vec::new() };
        let w = &g.world;
        let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
        let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
        let mut picked = Vec::new();
        for &h in &w.unit_order {
            let Some(u) = w.unit(h) else { continue };
            if u.dead || u.hidden || w.is_locust(u) {
                continue;
            }
            if let Some((px, py)) = self.project(self.unit_pose(w, u).0, size) {
                if px >= x0 && px <= x1 && py >= y0 && py <= y1 {
                    picked.push(h);
                }
            }
        }
        picked
    }

    /// Which units a box or a kind on the screen took are kept, and whether they join
    /// the selection (FUN_6f391390): none the player shares control of gives the first
    /// alone; all of them structures or wards give the first (or, joining, the lead)
    /// with those of its type the player commands; else the player's own units, then
    /// those shared, not structures or wards.  They join only a lead the player
    /// commands and not a structure or a ward, or a structure or a ward for structures
    /// and wards.
    fn keep_picked(&self, mut picked: Vec<u32>, add: bool) -> (Vec<u32>, bool) {
        let Some(g) = self.game.as_ref() else { return (Vec::new(), false) };
        let w = &g.world;
        let local = w.local_player;
        let fixed = |h: u32| fixed_kind(w, h);
        let controls = |h: u32| w3_game::natives::players::controls(w, local, h);
        let lead = self.selection.first().copied();
        let mut join = false;
        let mine: Vec<u32> = picked.iter().copied().filter(|&h| shares_control(w, h)).collect();
        if mine.is_empty() {
            picked.truncate(1);
        } else if mine.iter().all(|&h| fixed(h)) {
            join = add && lead.is_some_and(|l| fixed(l));
            let first = if join { lead.unwrap_or(picked[0]) } else { picked[0] };
            let kind = w.unit(first).map(|u| u.type_id);
            let mut kept = vec![first];
            kept.extend(picked.iter().copied().filter(|&h| h != first && controls(h) && fixed(h) && w.unit(h).map(|u| u.type_id) == kind));
            picked = kept;
        } else {
            join = add && lead.is_some_and(|l| controls(l) && !fixed(l));
            let own: Vec<u32> = picked.iter().copied().filter(|&h| w.unit(h).is_some_and(|u| u.owner == local) && !fixed(h)).collect();
            let others: Vec<u32> = picked.iter().copied().filter(|&h| !own.contains(&h) && controls(h) && !fixed(h)).collect();
            picked = own.into_iter().chain(others).collect();
        }
        (picked, join)
    }

    /// While a drag lasts, the units its box would select take their preselection
    /// circles (CPreselectUI, FUN_6f398090 calling each one's vf 0x190), as the unit
    /// under the pointer does.
    fn drag_preview(&self, size: (u32, u32)) -> Vec<u32> {
        let Some((a, b)) = self.drag else { return Vec::new() };
        let Some(g) = self.game.as_ref() else { return Vec::new() };
        let dragged = (a.0 - b.0).abs() >= 4.0 || (a.1 - b.1).abs() >= 4.0;
        if !dragged || !self.user_control() || !g.world.select_allowed.0 || !g.world.select_allowed.1 {
            return Vec::new();
        }
        let mut picked = self.keep_picked(self.units_in_box(a, b, size), self.shift_held).0;
        picked.truncate(12);
        picked
    }

    /// The box a drag draws (CPreselectUI: FUN_6f398090 lays it out, FUN_6f395fe0
    /// draws it): two outlines a pixel wide in [SelectionCircle] ColorFriend, the
    /// drag's and one 0.001 by 0.0015 of the world frame's -1 to 1 outside it, seen
    /// only within the world frame; none without EnableDragSelect's box (CGameUI
    /// +0x294).  It lies under the interface, a layer of the world frame.
    fn drag_box_draws(&self, size: (u32, u32)) -> Vec<w3_ui::Draw> {
        let Some(((ax, ay), (bx, by))) = self.drag else { return Vec::new() };
        let Some(g) = self.game.as_ref() else { return Vec::new() };
        let w = &g.world;
        if !self.user_control() || !w.select_allowed.0 || !w.select_allowed.1 || !w.drag_box || self.hud.as_ref().is_some_and(|h| h.cinematic) {
            return Vec::new();
        }
        // Interface coordinates run up from the bottom.
        let (x0, y0) = self.to_ui(ax.min(bx), ay.max(by), size);
        let (x1, y1) = self.to_ui(ax.max(bx), ay.min(by), size);
        if x1 <= x0 || y1 <= y0 {
            return Vec::new();
        }
        let width = self.hud.as_ref().map_or(w3_ui::UI_WIDTH, |h| h.tree.width);
        let (bottom, top) = if self.hud.is_some() { (0.13, 0.58) } else { (0.0, w3_ui::UI_HEIGHT) };
        let (px, py) = (width / size.0.max(1) as f32, w3_ui::UI_HEIGHT / size.1.max(1) as f32);
        let (dx, dy) = (0.001 * width / 2.0, 0.0015 * (top - bottom) / 2.0);
        let color = misc_argb(w, "SelectionCircle", "ColorFriend", [0.0, 1.0, 0.0, 1.0]);
        let mut out = Vec::new();
        for (l, b, r, t) in [(x0, y0, x1, y1), (x0 - dx, y0 - dy, x1 + dx, y1 + dy)] {
            let edges = [(l, b, r, b + py), (l, t - py, r, t), (l, b, l + px, t), (r - px, b, r, t)];
            for (ex0, ey0, ex1, ey1) in edges {
                let rect = w3_ui::Rect { x0: ex0.max(0.0), y0: ey0.max(bottom), x1: ex1.min(width), y1: ey1.min(top) };
                if rect.x1 > rect.x0 && rect.y1 > rect.y0 {
                    out.push(w3_ui::Draw::Image { texture: String::new(), rect, uv: [0.0, 0.0, 1.0, 1.0], color, blend: w3_ui::Blend::Alpha, rotated: false });
                }
            }
        }
        out
    }

    /// Where the corners of the world view meet the ground.
    fn camera_footprint(&self) -> Vec<(f32, f32)> {
        let aspect = 16.0 / 9.0;
        let ndc_top = (0.58 / 0.6) * 2.0 - 1.0;
        let ndc_bottom = (0.13 / 0.6) * 2.0 - 1.0;
        [(-1.0, ndc_top), (1.0, ndc_top), (1.0, ndc_bottom), (-1.0, ndc_bottom)]
            .iter()
            .filter_map(|&(x, y)| {
                let (o, d) = self.camera.ray(aspect, x, y);
                (d.z < -1e-3).then(|| {
                    let t = (self.camera.target.z - o.z) / d.z;
                    (o.x + d.x * t, o.y + d.y * t)
                })
            })
            .collect()
    }

    /// Converts a screen position to interface coordinates.
    pub fn to_ui(&self, sx: f32, sy: f32, size: (u32, u32)) -> (f32, f32) {
        let width = self.hud.as_ref().map_or(w3_ui::UI_WIDTH, |h| h.tree.width);
        (sx / size.0 as f32 * width, (1.0 - sy / size.1 as f32) * w3_ui::UI_HEIGHT)
    }

    /// Whether a screen position is over the console rather than the world.
    /// Whether a screen point is on a button standing over the world: a hero's, or the
    /// multiboard's title.
    pub fn over_world_button(&self, sx: f32, sy: f32, size: (u32, u32)) -> bool {
        let (ux, uy) = self.to_ui(sx, sy, size);
        self.hud.as_ref().is_some_and(|h| h.hero_at(ux, uy).is_some() || h.boards.as_ref().is_some_and(|b| b.minimize_at(ux, uy).is_some()))
    }

    pub fn over_console(&self, sx: f32, sy: f32, size: (u32, u32)) -> bool {
        let (_, y) = self.to_ui(sx, sy, size);
        self.hud.is_some() && !(0.13..=0.58).contains(&y)
    }

    /// Runs a command card action for the selection.
    pub fn card_action(&mut self, action: crate::card::Action) {
        use crate::card::Action as A;
        let Some(g) = self.game.as_mut() else { return };
        let local = g.world.local_player;
        let mine: Vec<u32> = self.selection.iter().copied().filter(|&h| w3_game::natives::players::controls(&g.world, local, h)).collect();
        // Shops need not be the local player's own.
        let first_any = self.selection.first().copied().unwrap_or(0);
        if matches!(action, A::Buy(_) | A::Hire(_) | A::Awaken(_)) {
            match action {
                A::Buy(id) => {
                    if let Err(e) = selected_command(g, &self.selection, w3_game::replay::Command::BuyItem { player: local, shop: first_any, id }).ok() {
                        self.error(e);
                    }
                }
                A::Hire(id) => {
                    if let Err(e) = selected_command(g, &self.selection, w3_game::replay::Command::HireUnit { player: local, shop: first_any, id }).ok() {
                        self.error(e);
                    }
                }
                A::Awaken(hero) => {
                    if let Err(e) = selected_command(g, &self.selection, w3_game::replay::Command::Awaken { player: local, tavern: first_any, hero }).ok() {
                        self.error(e);
                    }
                }
                _ => {}
            }
            return;
        }
        let Some(&first) = mine.first() else { return };
        match action {
            A::Order { order, targeted: true } if !order.is_empty() => {
                let id = w3_game::natives::basic::order_id(order);
                // Raise Dead and Carrion Scarabs take the nearest corpse themselves.
                match g.world.ability_for_order(first, id).filter(|&a| g.world.picks_corpse(a)) {
                    Some(a) => match g.world.button_corpse(first, a) {
                        Some(corpse) => {
                            selection_order(g, &self.selection, id, None, corpse, false, false);
                            self.order_ack();
                        }
                        None => self.error("Cantfindcorpse"),
                    },
                    None => self.targeting = Some(id),
                }
            }
            A::OrderId { order, targeted: true } => self.targeting = Some(order),
            A::Order { order, targeted: false } if !order.is_empty() => {
                let id = w3_game::natives::basic::order_id(order);
                selection_order(g, &self.selection, id, None, 0, false, false);
                self.order_ack();
            }
            A::OrderId { order, targeted: false } => {
                selection_order(g, &self.selection, order, None, 0, false, false);
                self.order_ack();
            }
            A::Order { .. } => {}
            A::Train(id) => {
                if let Err(e) = selected_command(g, &self.selection, w3_game::replay::Command::Train { building: first, id }).ok() {
                    self.error(e);
                }
            }
            A::BuildMenu => {
                if let Some(h) = self.hud.as_mut() {
                    h.page = crate::card::Page::Build;
                }
                g.apply(w3_game::replay::Command::Submenu { player: local, build: true });
            }
            A::BookMenu(book) => {
                if let Some(h) = self.hud.as_mut() {
                    h.page = crate::card::Page::Book(book);
                }
            }
            A::LearnMenu => {
                if let Some(h) = self.hud.as_mut() {
                    h.page = crate::card::Page::Learn;
                }
                g.apply(w3_game::replay::Command::Submenu { player: local, build: false });
            }
            A::Learn(id) => {
                selected_command(g, &self.selection, w3_game::replay::Command::LearnSkill { hero: first, id });
                if let Some(h) = self.hud.as_mut() {
                    if g.world.unit(first).is_none_or(|u| u.skill_points <= 0) {
                        h.page = crate::card::Page::Main;
                    }
                }
            }
            A::Build(id) => {
                self.placing = Some(id);
                if let Some(h) = self.hud.as_mut() {
                    h.page = crate::card::Page::Main;
                }
            }
            A::Cancel => {
                self.targeting = None;
                self.placing = None;
                self.item_target = None;
                if let Some(h) = self.hud.as_mut() {
                    h.page = crate::card::Page::Main;
                }
            }
            A::CancelTrain => {
                selected_command(g, &self.selection, w3_game::replay::Command::CancelLast { building: first });
            }
            A::Buy(id) => {
                let local = g.world.local_player;
                if let Err(e) = selected_command(g, &self.selection, w3_game::replay::Command::BuyItem { player: local, shop: first_any, id }).ok() {
                    self.error(e);
                }
            }
            A::Hire(id) => {
                let local = g.world.local_player;
                if let Err(e) = selected_command(g, &self.selection, w3_game::replay::Command::HireUnit { player: local, shop: first_any, id }).ok() {
                    self.error(e);
                }
            }
            A::Revive(hero) => {
                if let Err(e) = selected_command(g, &self.selection, w3_game::replay::Command::StartRevive { altar: first, hero }).ok() {
                    self.error(e);
                }
            }
            // Taken with the shop actions above.
            A::Awaken(_) => {}
            A::Research(id) => {
                if let Err(e) = selected_command(g, &self.selection, w3_game::replay::Command::Research { building: first, id }).ok() {
                    self.error(e);
                }
            }
            A::Upgrade(id) => {
                if let Err(e) = selected_command(g, &self.selection, w3_game::replay::Command::Upgrade { building: first, id }).ok() {
                    self.error(e);
                }
            }
        }
    }

    /// Handles a left click: interface first, then targeting, placement, or selection start.
    /// Returns true when the click was consumed and should not start a selection drag.
    pub fn left_click(&mut self, sx: f32, sy: f32, size: (u32, u32)) -> bool {
        let (ux, uy) = self.to_ui(sx, sy, size);
        if !self.user_control() && self.hud.as_ref().is_none_or(|h| h.menu.is_none() && h.dialog.is_none()) {
            return true;
        }
        // A network game's waiting dialog: drop the players waited on, or leave.
        if let Some(d) = self.hud.as_mut().and_then(|h| h.net_dialog.as_mut()) {
            match d.click(ux, uy) {
                Some(crate::netdialog::Event::Drop) => {
                    if let Some(s) = self.net.as_mut() {
                        s.drop_lagging();
                    }
                }
                Some(crate::netdialog::Event::Disconnect) => {
                    self.ended = true;
                    self.final_score = self.score_data();
                }
                None => {}
            }
            return true;
        }
        // A click on the portrait looks at its unit (when nothing is being aimed and no
        // dialog is open).
        let aiming = self.targeting.is_some() || self.placing.is_some() || self.item_target.is_some() || self.held_item.is_some();
        if !aiming && self.hud.as_ref().is_some_and(|h| h.menu.is_none() && h.dialog.is_none() && h.chat_dialog.is_none() && h.alliance.is_none() && h.quests.is_none() && h.log_view.is_none() && h.portrait_rect().contains(ux, uy)) {
            self.center_on_portrait();
            return true;
        }
        // The chat dialog takes every click while it is open; OK keeps its recipient.
        if let Some(d) = self.hud.as_mut().and_then(|h| h.chat_dialog.as_mut()) {
            if let Some(r) = d.click(ux, uy) {
                self.chat_default = Some(r);
                self.hud.as_mut().unwrap().chat_dialog = None;
            }
            return true;
        }
        // The Allies dialog takes every click while it is open.
        if let Some(d) = self.hud.as_mut().and_then(|h| h.alliance.as_mut()) {
            let shift = self.shift_held;
            match d.click(ux, uy, true, shift) {
                Some(crate::alliance::Event::Accept(sends, changes)) => {
                    if let Some(g) = self.game.as_mut() {
                        let local = g.world.local_player;
                        for (other, flags) in changes {
                            g.apply(w3_game::replay::Command::Alliance { player: local, other, flags });
                        }
                        for (other, gold, lumber) in sends {
                            g.apply(w3_game::replay::Command::Trade { player: local, other, gold, lumber });
                        }
                    }
                    self.hud.as_mut().unwrap().alliance = None;
                }
                Some(crate::alliance::Event::Cancel) => self.hud.as_mut().unwrap().alliance = None,
                None => {}
            }
            return true;
        }
        // The game menu takes every click while it is open.
        if let Some(p) = self.hud.as_mut().and_then(|h| h.save_panel.as_mut()) {
            if p.click(ux, uy) {
                return true;
            }
        }
        self.screen = size;
        if let Some(m) = self.hud.as_mut().and_then(|h| h.menu.as_mut()) {
            // A slider follows the pointer until it is let go.
            if m.pointer_down(ux, uy).is_some_and(|i| m.frames[i].def.kind == "SLIDER") {
                self.menu_drag = true;
                return true;
            }
            if let Some(i) = m.pointer_up(ux, uy) {
                let name = m.frames[i].name.clone();
                self.menu_button(&name);
            }
            return true;
        }
        // The message log takes every click while it is open; OK closes it.
        if let Some(h) = self.hud.as_mut() {
            if let Some(l) = h.log_view.as_mut() {
                if l.click(ux, uy) {
                    h.log_view = None;
                }
                return true;
            }
        }
        // The quest log takes every click while it is open; Accept closes it.
        if let Some(h) = self.hud.as_mut() {
            if let Some(q) = h.quests.as_mut() {
                if q.click(ux, uy) {
                    h.quests = None;
                }
                return true;
            }
        }
        // Touch: the touch buttons, and the upper buttons' bigger targets.
        if let Some(t) = self.touch_target_at(ux, uy) {
            match t {
                TouchTarget::Button(crate::touch::Button::AttackMove) => crate::touch::toggle_attack_move(),
                TouchTarget::Button(crate::touch::Button::Deselect) => self.deselect(),
                TouchTarget::Button(crate::touch::Button::ResetCamera) => self.reset_camera(),
                TouchTarget::Button(crate::touch::Button::Group(k)) => self.touch_group(k as usize, false),
                TouchTarget::Upper(name) => match name.as_str() {
                    "UpperButtonBarMenuButton" => self.open_menu(size),
                    "UpperButtonBarAlliesButton" => self.toggle_allies(),
                    "UpperButtonBarQuestsButton" => self.open_quests(),
                    _ => self.open_log(),
                },
            }
            self.ui_sound("InterfaceClick");
            return true;
        }
        // The upper buttons: Menu opens the game menu, Quests the quest log.
        if let Some(h) = self.hud.as_mut() {
            if let Some(i) = h.tree.control_at(ux, uy) {
                if h.tree.frames[i].name == "UpperButtonBarMenuButton" {
                    self.open_menu(size);
                    return true;
                }
                if h.tree.frames[i].name == "UpperButtonBarAlliesButton" && h.tree.frames[i].enabled {
                    self.toggle_allies();
                    return true;
                }
                if h.tree.frames[i].name == "UpperButtonBarQuestsButton" && h.tree.frames[i].enabled {
                    self.open_quests();
                    return true;
                }
                if h.tree.frames[i].name == "UpperButtonBarChatButton" && h.tree.frames[i].enabled {
                    self.open_log();
                    return true;
                }
            }
        }
        // A dialog takes every click while it is up.
        if let Some(d) = self.hud.as_mut().and_then(|h| h.dialog.as_mut()) {
            d.tree.pointer_down(ux, uy);
            if let Some(i) = d.tree.pointer_up(ux, uy) {
                let button = d.buttons.iter().find(|b| b.0 == i).map(|b| b.1);
                if let (Some(b), Some(g)) = (button, self.game.as_mut()) {
                    let local = g.world.local_player;
                    g.apply(w3_game::replay::Command::DialogButton { player: local, button: b });
                }
            }
            return true;
        }
        // The replay panel's buttons, vision menu, and check boxes.
        if let Some(h) = self.hud.as_mut() {
            if let Some(r) = h.replay.as_mut() {
                let mut event = None;
                if r.click(&mut h.tree, ux, uy, &mut event) {
                    if let Some(crate::replaypanel::Event::Restart) = event {
                        self.restart_requested = true;
                    }
                    if let (Some(g), Some(r)) = (self.game.as_mut(), self.hud.as_mut().and_then(|h| h.replay.as_mut())) {
                        // The view changes at once.
                        r.enter(&mut g.world);
                        r.leave(&mut g.world);
                    }
                    return true;
                }
            }
        }
        // The multiboard's minimize button (its title bar on touch).
        if let Some(b) = self.hud.as_ref().and_then(|h| h.boards.as_ref()).and_then(|b| b.minimize_at(ux, uy)) {
            if b == crate::boards::TEAM_RESOURCES {
                if let Some(h) = self.hud.as_mut() {
                    h.team_board_minimized = !h.team_board_minimized;
                }
            } else if let Some(w3_game::types::Obj::Multiboard(m)) = self.game.as_mut().and_then(|g| g.world.handles.get_mut(b)) {
                m.minimized = !m.minimized;
            }
            // A GLUETEXTBUTTON (MultiBoard.fdf): glue buttons click with GlueScreenClick.
            self.ui_sound("GlueScreenClick");
            return true;
        }
        // Clicking an inventory item uses it.
        if let Some(k) = self.hud.as_ref().and_then(|h| h.minimap_button_at(ux, uy)) {
            self.ui_sound("InterfaceClick");
            // The signal button waits for the place to signal (CSignalMode).
            if k == 0 {
                self.signaling = true;
                return true;
            }
            let usable = self.hud.as_ref().map_or((true, true), |h| h.filter_buttons);
            if k == 2 && usable.0 {
                self.cycle_ally_colors();
            }
            if k == 3 && usable.1 {
                if let Some(g) = self.game.as_mut() {
                    g.world.creep_camp_filter = !g.world.creep_camp_filter;
                    self.options.creep_filter = g.world.creep_camp_filter;
                    self.options.store();
                }
            }
            if let Some(h) = self.hud.as_mut() {
                h.press_minimap_button(k);
                if k == 1 || k == 4 {
                    self.options.terrain_filter = h.minimap_terrain;
                    self.options.formations = h.formation;
                    self.options.store();
                }
            }
            return true;
        }
        // A signal, chosen on the minimap or the ground (or Alt+click), goes to allies
        // with InterfaceClick (FUN_6f3c4de0).
        if std::mem::take(&mut self.signaling) || self.alt_held {
            let at = self.hud.as_ref().and_then(|h| h.minimap_to_world(ux, uy)).or_else(|| if self.over_console(sx, sy, size) { None } else { self.ground_at(sx, sy, size) });
            if let (Some((x, y)), Some(g)) = (at, self.game.as_mut()) {
                let local = g.world.local_player;
                g.apply(w3_game::replay::Command::Signal { player: local, x, y });
                self.ui_sound("InterfaceClick");
                return true;
            }
        }
        // The idle worker button selects an idle worker and looks at it.
        let now = self.time;
        if let Some(worker) = self.hud.as_mut().and_then(|h| h.pick_idle_worker(ux, uy, now)) {
            self.select_worker(worker);
            return true;
        }
        // A cargo slot unloads the unit in it.
        if let Some(c) = self.hud.as_ref().and_then(|h| h.cargo_at(ux, uy)) {
            if let (Some(&t), Some(g)) = (self.selection.first(), self.game.as_mut()) {
                selected_command(g, &self.selection, w3_game::replay::Command::Order { unit: t, order: w3_game::natives::basic::order_id("unload"), x: 0.0, y: 0.0, target: c });
            }
            return true;
        }
        // A hero bar button selects the hero; a double click (or tap) looks at it too.
        if let Some(hero) = self.hud.as_ref().and_then(|h| h.hero_at(ux, uy)) {
            let double = self.last_pick.is_some_and(|(p, t)| p == hero && self.time - t < 0.5);
            self.last_pick = Some((hero, self.time));
            if double {
                self.select_worker(hero);
            } else {
                self.selection = vec![hero];
            }
            return true;
        }
        // A queue icon cancels its item (Tip10).
        if let Some(slot) = self.hud.as_ref().and_then(|h| h.queue_slot_at(ux, uy)) {
            if let (Some(&b), Some(g)) = (self.selection.first(), self.game.as_mut()) {
                selected_command(g, &self.selection, w3_game::replay::Command::CancelQueue { building: b, slot });
            }
            return true;
        }
        // A group button (Tip13, Tip14, Tip20, Tip46): while targeting it is the target.
        // Measured with 1.27: with Shift its unit leaves the selection, with Ctrl its
        // subgroup alone stays selected; a click on one of the active subgroup selects
        // that unit alone, on another makes its subgroup active.
        let mut portrait_target = None;
        if let Some(unit) = self.hud.as_ref().and_then(|h| h.group_at(ux, uy)) {
            if self.targeting.is_some() || self.item_target.is_some() {
                portrait_target = Some(unit);
            } else {
                let group = self.hud.as_ref().and_then(|h| h.subgroup_of(unit)).cloned().unwrap_or_else(|| vec![unit]);
                let active = self.selection.first().is_some_and(|l| group.contains(l));
                if self.shift_held {
                    self.selection.retain(|&h| h != unit);
                } else if self.ctrl_held {
                    self.selection = group;
                } else if active {
                    self.selection = vec![unit];
                } else {
                    self.activate_subgroup(&group);
                }
                return true;
            }
        }
        // A held item goes to the slot clicked.
        if let Some((u, from)) = self.held_item {
            if let Some(slot) = self.hud.as_ref().and_then(|h| h.inventory_at(ux, uy)) {
                self.held_item = None;
                if let Some(g) = self.game.as_mut() {
                    selected_command(g, &self.selection, w3_game::replay::Command::MoveItem { unit: u, from, to: slot });
                }
                return true;
            }
        }
        if let Some(slot) = self.hud.as_ref().and_then(|h| h.inventory_at(ux, uy)) {
            self.use_inventory_slot(slot);
            return true;
        }
        if let Some(b) = self.hud.as_ref().and_then(|h| h.button_at(ux, uy)).cloned() {
            // A passive ability's button (no order) does nothing and stays silent.
            let passive = matches!(b.action, crate::card::Action::Order { order: "", .. });
            if b.enabled && !passive {
                self.ui_sound("InterfaceClick");
                self.card_action(b.action);
            }
            return true;
        }
        // While aiming, a minimap click is the point aimed at (Tip17, Tip45).
        let minimap_point = self.hud.as_ref().and_then(|h| h.minimap_to_world(ux, uy));
        let aiming = self.targeting.is_some() || self.item_target.is_some();
        if let (Some((wx, wy)), false) = (minimap_point, aiming) {
            if let Some(g) = self.game.as_mut() {
                let (wx, wy) = g.world.clamp_to_camera_bounds(wx, wy);
                g.world.camera.pan_to(wx, wy, 0.0);
            }
            self.sync_camera();
            self.minimap_held = true;
            return true;
        }
        let on_minimap = aiming && minimap_point.is_some();
        if portrait_target.is_none() && !on_minimap && self.over_console(sx, sy, size) {
            return true;
        }
        // A click on a trackable hits it (EVENT_GAME_TRACKABLE_HIT).
        if let (Some(t), Some(g)) = (self.trackable_at(sx, sy, size), self.game.as_mut()) {
            let player = g.world.local_player;
            g.apply(w3_game::replay::Command::Trackable { player, trackable: t, hit: true });
        }
        // A held item is handed to the unit clicked, or dropped where the ground is.
        if let Some((u, slot)) = self.held_item.take() {
            let target = self.pick_unit(sx, sy, size).filter(|&t| t != u);
            let point = self.ground_at(sx, sy, size);
            if let Some(g) = self.game.as_mut() {
                match (target, point) {
                    (Some(t), _) => {
                        selected_command(g, &self.selection, w3_game::replay::Command::GiveItemTo { unit: u, slot, target: t });
                    }
                    (None, Some((x, y))) => {
                        selected_command(g, &self.selection, w3_game::replay::Command::DropItemAt { unit: u, slot, x, y });
                    }
                    _ => {}
                }
            }
            return true;
        }
        if let Some((u, slot)) = self.item_target.take() {
            let target = if on_minimap { None } else { portrait_target.or_else(|| self.pick_unit(sx, sy, size)).or_else(|| self.pick_destructable(sx, sy, size)) };
            let point = if on_minimap { minimap_point } else { self.ground_at(sx, sy, size) };
            let mut used = None;
            if let Some(g) = self.game.as_mut() {
                let point_only = g.world.item_targeting(u, slot) == w3_game::ability::Targeting::Point;
                let (t, (x, y)) = if point_only { (0, point.unwrap_or_default()) } else { (target.unwrap_or(0), point.unwrap_or_default()) };
                if selected_command(g, &self.selection, w3_game::replay::Command::UseItemAt { unit: u, slot, target: t, x, y }).ok().is_ok() {
                    used = Some((t, point.map(|_| (x, y))));
                }
            }
            // As a targeted order's (CTargetMode, FUN_6f3a90c0).
            if let (Some((t, at)), false) = (used, self.shift_held) {
                match (t, at) {
                    (0, Some((x, y))) => self.confirm_point(x, y, 0),
                    (0, None) => {}
                    (t, _) => self.target_indicator(t),
                }
            }
            return true;
        }
        if let Some(order) = self.targeting.take() {
            let target = if on_minimap { None } else { portrait_target.or_else(|| self.pick_unit(sx, sy, size)).or_else(|| self.pick_destructable(sx, sy, size)) };
            let point = if on_minimap { minimap_point } else { self.ground_at(sx, sy, size) };
            let formation = self.formation_on();
            let mut refused = None;
            let (at, t) = match (target, point) {
                (Some(t), _) => (None, t),
                (None, Some(p)) => (Some(p), 0),
                _ => (None, 0),
            };
            if let Some(g) = self.game.as_mut() {
                if at.is_some() || t != 0 {
                    refused = selection_order(g, &self.selection, order, at, t, self.shift_held, formation).ok().err();
                }
            }
            // A target no selected unit may take is refused with its error, and the
            // targeting goes on.
            if let Some(e) = refused {
                self.targeting = Some(order);
                self.error(e);
                return true;
            }
            // The order taken without Shift (FUN_6f3a90c0, from CTargetMode's
            // FUN_6f3c2200 and FUN_6f3c39b0): its point takes the confirmation in its
            // order's color, its target an indicator (FUN_6f3818b0; a unit's,
            // FUN_6f3814e0 by FUN_6f3a9020).  With Shift the lead's waypoint shows it.
            if !self.shift_held {
                match (at, t) {
                    (Some((x, y)), _) => self.confirm_point(x, y, order),
                    (None, t) if t != 0 => self.target_indicator(t),
                    _ => {}
                }
            }
            self.order_ack();
            return true;
        }
        if let Some(id) = self.placing {
            let Some((x, y)) = self.ground_at(sx, sy, size) else { return true };
            let Some(g) = self.game.as_mut() else { return true };
            let (x, y) = g.world.snap_placement(id, x, y);
            // A place the structure cannot take is refused there, the placing going on:
            // the interface's error sound (but for a Night Elf builder) and Cantplace,
            // with the race's CantPlaceSound (FUN_6f3e13a0 checking with FUN_6f66f050,
            // FUN_6f36d390).  (Provisional: Cantplace for every refusal; the check's
            // other errors, Outofbounds, Tooclosetomine, and the like, are not read.)
            if !g.world.can_place(id, x, y) {
                let elf = g.world.players.get(g.world.local_player as usize).is_some_and(|p| p.race == 4);
                if !elf {
                    self.ui_sound("InterfaceError");
                }
                self.error("Cantplace");
                return true;
            }
            // The placing ends; a cost the player cannot meet is told then (the builder's
            // check, vf0x244, its error shown and the mode left).  With Shift the order
            // queues behind the worker's and the placing goes on, for the next one.
            let queue = self.shift_held;
            if !queue {
                self.placing = None;
            }
            if let Some(&worker) = self.selection.first() {
                if let Err(e) = selected_command(g, &self.selection, w3_game::replay::Command::Build { worker, id, x, y, queue }).ok() {
                    self.placing = None;
                    self.error(e);
                }
            }
            return true;
        }
        false
    }

    /// A digit key: with Ctrl the selection becomes control group `n`, with Shift it
    /// joins it; alone the group (its living units) is selected, and the camera goes
    /// to it when it is chosen again within half a second.  The game hears each as the
    /// original sends it (`SelOp::DefineGroup` and `SelectGroup`, 0x17 and 0x18), the
    /// digits 1 to 9 and 0 its groups 0 to 9; Shift's sends the group whole
    /// (provisional: not measured).
    pub fn control_group(&mut self, n: usize, ctrl: bool, shift: bool) {
        use w3_game::selection::SelOp;
        if n >= 10 || !self.user_control() {
            return;
        }
        let group = ((n + 9) % 10) as u8;
        if ctrl || shift {
            if ctrl {
                self.groups[n] = self.selection.clone();
            }
            for &h in &self.selection.clone() {
                if !self.groups[n].contains(&h) {
                    self.groups[n].push(h);
                }
            }
            if let Some(g) = self.game.as_mut() {
                let player = g.world.local_player;
                g.apply(w3_game::replay::Command::SyncSelection { player, op: SelOp::DefineGroup { group, units: self.groups[n].clone() } });
            }
            return;
        }
        let Some(g) = self.game.as_mut() else { return };
        self.groups[n].retain(|&h| g.world.unit(h).is_some_and(|u| !u.dead));
        if self.groups[n].is_empty() {
            return;
        }
        let player = g.world.local_player;
        g.apply(w3_game::replay::Command::SyncSelection { player, op: SelOp::SelectGroup { group, mode: 3 } });
        let again = self.last_group.is_some_and(|(k, t)| k == n && self.time - t < 0.5);
        self.last_group = Some((n, self.time));
        self.selection = self.groups[n].clone();
        if again {
            if let Some(g) = self.game.as_mut() {
                if let Some((x, y)) = self.selection.first().and_then(|&h| g.world.unit(h)).map(|u| (u.x, u.y)) {
                    g.world.camera.pan_to(x, y, 0.0);
                }
            }
        }
    }

    /// A touch group button (groups 0 to 3 are the control groups 1 to 4): `assign` (held)
    /// gives it the selection, as does a tap on an empty one; a tap on one with units
    /// selects them, and when they are the selection already, the camera goes to them.
    pub fn touch_group(&mut self, k: usize, assign: bool) {
        let n = k + 1;
        let Some(g) = self.game.as_ref() else { return };
        let alive: Vec<u32> = self.groups[n].iter().copied().filter(|&h| g.world.unit(h).is_some_and(|u| !u.dead)).collect();
        if assign || alive.is_empty() {
            if !self.selection.is_empty() {
                self.control_group(n, true, false);
            }
            return;
        }
        let mut sel = self.selection.clone();
        let mut group = alive.clone();
        sel.sort_unstable();
        group.sort_unstable();
        if sel != group {
            self.control_group(n, false, false);
            return;
        }
        let points: Vec<(f32, f32)> = alive.iter().filter_map(|&h| g.world.unit(h)).map(|u| (u.x, u.y)).collect();
        let (x, y) = points.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
        let n = points.len().max(1) as f32;
        if let Some(g) = self.game.as_mut() {
            g.world.camera.pan_to(x / n, y / n, 0.0);
        }
    }

    /// The touch groups' icons: each one's most numerous unit type's (none for an empty
    /// group).
    fn touch_group_icons(&self) -> [String; crate::touch::GROUPS] {
        let mut out: [String; crate::touch::GROUPS] = Default::default();
        let Some(g) = self.game.as_ref() else { return out };
        for (k, icon) in out.iter_mut().enumerate() {
            let mut counts: Vec<([u8; 4], usize)> = Vec::new();
            for u in self.groups[k + 1].iter().filter_map(|&h| g.world.unit(h)).filter(|u| !u.dead) {
                match counts.iter_mut().find(|c| c.0 == u.type_id) {
                    Some(c) => c.1 += 1,
                    None => counts.push((u.type_id, 1)),
                }
            }
            // The first of the most numerous.
            let best = counts.iter().fold(None, |b: Option<([u8; 4], usize)>, &c| if b.is_none_or(|b| c.1 > b.1) { Some(c) } else { b });
            if let Some((t, _)) = best {
                *icon = g.world.objects.units.get(t).map(|o| o.str("Art")).unwrap_or_default();
            }
        }
        out
    }

    /// Whether a line is being typed: a saved game's name (the save panel open to save,
    /// nothing being confirmed) or a chat message.
    pub fn wants_keyboard(&self) -> bool {
        self.hud.as_ref().is_some_and(|h| h.chat.is_some() || h.menu.is_some() && h.save_panel.as_ref().is_some_and(|p| !p.load && p.confirm.is_none()))
    }

    /// A finger held still at a screen point, the touch screen's alternative action: on a
    /// touch group button it gives the group the selection (`Some(true)`); elsewhere in
    /// the game it asks for a right click there (`Some(false)`: a command button's
    /// autocast on or off, an inventory item taken up to be moved or dropped, an order to
    /// the point); over a window or another touch button it is nothing.
    pub fn long_press(&mut self, sx: f32, sy: f32, size: (u32, u32)) -> Option<bool> {
        let (ux, uy) = self.to_ui(sx, sy, size);
        match self.touch_target_at(ux, uy) {
            Some(TouchTarget::Button(crate::touch::Button::Group(k))) => {
                self.touch_group(k as usize, true);
                self.ui_sound("InterfaceClick");
                return Some(true);
            }
            Some(_) => return None,
            None => {}
        }
        let h = self.hud.as_ref()?;
        if h.cinematic || h.menu.is_some() || h.dialog.is_some() || h.chat_dialog.is_some() || h.alliance.is_some() || h.quests.is_some() || h.log_view.is_some() || !self.user_control() {
            return None;
        }
        Some(false)
    }

    /// The pointer moved with the button held from the minimap: the camera follows it
    /// live, to the minimap's edge.
    pub fn minimap_drag(&mut self, sx: f32, sy: f32, size: (u32, u32)) {
        let (ux, uy) = self.to_ui(sx, sy, size);
        let Some(h) = self.hud.as_ref() else { return };
        let Some((wx, wy)) = h.minimap_to_world_clamped(ux, uy) else { return };
        if !self.user_control() {
            return;
        }
        if let Some(g) = self.game.as_mut() {
            let (wx, wy) = g.world.clamp_to_camera_bounds(wx, wy);
            g.world.camera.pan_to(wx, wy, 0.0);
        }
        self.sync_camera();
    }

    fn select_worker(&mut self, worker: u32) {
        self.selection = vec![worker];
        if let Some(g) = self.game.as_mut() {
            if let Some((x, y)) = g.world.unit(worker).map(|u| (u.x, u.y)) {
                g.world.camera.pan_to(x, y, 0.0);
            }
        }
    }

    /// F1 to F3: selects the hero on that hero bar button, or looks at it when it is
    /// the selection already.
    pub fn hero_key(&mut self, k: usize) {
        let Some(hero) = self.hud.as_ref().and_then(|h| h.heroes.get(k)).map(|e| e.0) else { return };
        if self.selection == [hero] {
            self.select_worker(hero);
        } else {
            self.selection = vec![hero];
        }
    }

    /// The idle worker button's hotkey (F8, as IDLE_PEON shows it).
    pub fn idle_worker_key(&mut self) {
        let now = self.time;
        if let Some(worker) = self.hud.as_mut().and_then(|h| h.next_idle_worker(now)) {
            self.select_worker(worker);
        }
    }

    /// The score screen's data for the game, with no replay to save from a campaign.
    fn score_data(&self) -> Option<crate::scorescreen::ScoreData> {
        let mut d = crate::scorescreen::ScoreData::from_world(&self.game.as_ref()?.world);
        d.replay &= !self.campaign;
        Some(d)
    }

    /// Opens the game menu (F10) on the next frame.
    pub fn open_menu(&mut self, _size: (u32, u32)) {
        self.menu_requested = true;
    }

    /// The menu keys of UI\HelpStrings.txt: Alt-Q the End Game menu, Alt-O Options,
    /// Alt-S Save, Alt-L Load, and Alt-H Help, opening the game menu at it.
    pub fn menu_key(&mut self, button: &'static str) {
        if self.hud.as_ref().is_some_and(|h| h.menu.is_some()) {
            self.menu_button(button);
        } else {
            self.menu_requested = true;
            self.menu_shortcut = Some(button);
        }
    }

    /// Ctrl-M and Ctrl-S: music, or sound effects, on or off (as the options set them).
    pub fn toggle_sound(&mut self, music: bool) {
        if music {
            self.options.music = !self.options.music;
        } else {
            self.options.sfx = !self.options.sfx;
        }
        self.options.store();
    }

    /// Ctrl-C and Alt-C, and a click on the portrait: the view goes to the unit with
    /// the active portrait.
    pub fn center_on_portrait(&mut self) {
        if let Some(&h) = self.selection.first() {
            self.select_worker_keep(h);
        }
    }

    fn select_worker_keep(&mut self, unit: u32) {
        if let Some(g) = self.game.as_mut() {
            if let Some((x, y)) = g.world.unit(unit).map(|u| (u.x, u.y)) {
                g.world.camera.pan_to(x, y, 0.0);
            }
        }
    }

    /// The Allies button and F11: opens the Allies dialog, or closes it.
    pub fn toggle_allies(&mut self) {
        let Some(h) = self.hud.as_mut() else { return };
        let enabled = h.tree.get("UpperButtonBarAlliesButton").is_some_and(|i| h.tree.frames[i].enabled);
        if h.alliance.take().is_none() && enabled {
            self.alliance_requested = true;
        }
    }

    /// Opens the message log (F12) on the next frame; in a network game the chat dialog.
    pub fn open_log(&mut self) {
        if self.hud.as_ref().is_some_and(|h| h.menu.is_none()) {
            if self.game.as_ref().is_some_and(|g| g.world.network) {
                self.chat_dialog_requested = true;
            } else {
                self.log_requested = true;
            }
        }
    }

    /// The chat bar's slash commands, which stay on this computer (FUN_6f371e80):
    /// /mapname, /squelch or /ignore a player by name (SQUELCH_PLAYER_NOTIFY),
    /// /unsquelch or /unignore (UNSQUELCH_PLAYER_NOTIFY), and /showminimapsignals and
    /// /hideminimapsignals.  Returns whether the line was one.
    /// A chat line's sound (/nuke, /play), as this computer shows the line: played here,
    /// and on the dashboard's pages if this computer serves them.
    fn chat_sound(&mut self, text: &str) {
        let Some(a) = self.audio.as_mut() else { return };
        let Some(s) = crate::chatsound::parse(text, &a.labels()) else { return };
        if let (Some(page), Some(d)) = (crate::chatsound::play(a, s), self.tddash.as_ref()) {
            d.sound(page);
        }
    }

    fn slash_command(&mut self, line: &str) -> bool {
        // /sounds, and a /play of no sound, are this computer's alone.
        let labels = self.audio.as_ref().map(|a| a.labels()).unwrap_or_default();
        if let Some(lines) = crate::chatsound::local_reply(line, &labels) {
            if let Some(h) = self.hud.as_mut() {
                for l in lines {
                    h.chat_message(&l, 15.0);
                    h.chat_history.push(l);
                }
            }
            return true;
        }
        let Some(rest) = line.strip_prefix('/') else { return false };
        let starts = |word: &str| rest.len() >= word.len() && rest[..word.len()].eq_ignore_ascii_case(word);
        let Some(g) = self.game.as_ref() else { return false };
        let w = &g.world;
        let player_named = |name: &str| (0..12u8).find(|&p| w.player_name(p).eq_ignore_ascii_case(name.trim()));
        let colored = |p: u8| {
            let c = self.team_rgb[w.players[p as usize].color as usize % 16].map(|v| (v * 255.0).round() as u8);
            format!("|cff{:02x}{:02x}{:02x}{}|r", c[0], c[1], c[2], w.player_name(p))
        };
        let message = if rest.eq_ignore_ascii_case("mapname") {
            let name = w.localized(&self.info.name);
            Some(if name.is_empty() { "Unknown map name!".to_string() } else { name })
        } else if let Some(word) = ["squelch", "ignore", "unsquelch", "unignore"].into_iter().find(|w| starts(w) && rest[w.len()..].starts_with(' ')) {
            let on = !word.starts_with("un");
            let Some(p) = player_named(&rest[word.len()..]) else { return true };
            let Some(h) = self.hud.as_mut() else { return true };
            if h.squelched.contains(&p) == on {
                return true;
            }
            if on {
                h.squelched.push(p);
            } else {
                h.squelched.retain(|&q| q != p);
            }
            let key = if on { "SQUELCH_PLAYER_NOTIFY" } else { "UNSQUELCH_PLAYER_NOTIFY" };
            Some(w.localized(key).replace("%s", &colored(p)))
        } else if rest.eq_ignore_ascii_case("showminimapsignals") || rest.eq_ignore_ascii_case("hideminimapsignals") {
            let show = rest.eq_ignore_ascii_case("showminimapsignals");
            if let Some(h) = self.hud.as_mut() {
                h.hide_signals = !show;
            }
            Some(if show { "Showing incoming minimap signals" } else { "Hiding incoming minimap signals" }.to_string())
        } else {
            return false;
        };
        if let (Some(text), Some(h)) = (message, self.hud.as_mut()) {
            h.unit_message(&text, 0.0, 0.0, 10.0);
        }
        true
    }

    /// An arrow key (left, right, down, up) pressed or let go: the player's
    /// EVENT_PLAYER_ARROW_*_DOWN or _UP.
    pub fn arrow_key(&mut self, k: usize, down: bool) {
        use w3_game::event_ids::*;
        let events = [
            (EVENT_PLAYER_ARROW_LEFT_DOWN, EVENT_PLAYER_ARROW_LEFT_UP),
            (EVENT_PLAYER_ARROW_RIGHT_DOWN, EVENT_PLAYER_ARROW_RIGHT_UP),
            (EVENT_PLAYER_ARROW_DOWN_DOWN, EVENT_PLAYER_ARROW_DOWN_UP),
            (EVENT_PLAYER_ARROW_UP_DOWN, EVENT_PLAYER_ARROW_UP_UP),
        ];
        let Some(&(d, u)) = events.get(k) else { return };
        if let Some(g) = self.game.as_mut() {
            let player = g.world.local_player;
            g.apply(w3_game::replay::Command::PlayerEvent { player, event: if down { d } else { u } });
        }
    }

    /// Whom Enter's chat goes to: the chat dialog's choice, which starts as allies when
    /// the player has any and everyone otherwise (CChatDialog's constructor).
    fn chat_recipient(&self) -> u8 {
        self.chat_default.unwrap_or_else(|| {
            let Some(w) = self.game.as_ref().map(|g| &g.world) else { return 0 };
            let me = w.local_player;
            let allied = (0..12u8).any(|p| p != me && w.players[p as usize].slot_state == w3_game::types::slot_state::PLAYING && w3_game::natives::players::is_ally(w, me, p));
            if allied { 1 } else { 0 }
        })
    }

    /// Opens the quest log (F9) on the next frame, when the map has quests.
    pub fn open_quests(&mut self) {
        if self.hud.as_ref().is_some_and(|h| h.menu.is_none()) && self.game.as_ref().is_some_and(|g| !g.world.quests.is_empty()) {
            self.quests_requested = true;
        }
    }

    /// The game menu's buttons (CEscMenuMainPanel).
    pub fn menu_button(&mut self, name: &str) {
        let Some(h) = self.hud.as_mut() else { return };
        let Some(m) = h.menu.as_mut() else { return };
        match name {
            "ReturnButton" => h.menu = None,
            "PauseButton" => {
                h.menu = None;
                if let Some(g) = self.game.as_mut() {
                    let (player, on) = (g.world.local_player, g.world.net_paused.is_none());
                    g.apply(w3_game::replay::Command::Pause { player, on });
                }
            }
            "EndGameButton" => crate::hud::Hud::menu_panel(m, "EndGamePanel"),
            "PreviousButton" => crate::hud::Hud::menu_panel(m, "MainPanel"),
            // Quit Mission (FUN_6f3c2de0) leaves the game, whose end shows the score
            // screen (FUN_6f1e0620): the game's flag for it is set as it starts
            // (FUN_6f1eab40), and only EndGame and a level change set it otherwise.
            "QuitButton" => {
                h.menu = None;
                self.ended = true;
                self.final_score = self.score_data();
            }
            "ExitButton" => crate::hud::Hud::menu_panel(m, "ConfirmQuitPanel"),
            "ConfirmQuitCancelButton" => crate::hud::Hud::menu_panel(m, "EndGamePanel"),
            "ConfirmQuitQuitButton" => self.exit = true,
            "HelpButton" => {
                crate::hud::Hud::menu_panel(m, "HelpPanel");
                m.set_text("HelpTextArea", &self.help_text);
                m.set_selected("HelpTextArea", 0);
            }
            "HelpOKButton" | "TipsOKButton" => crate::hud::Hud::menu_panel(m, "MainPanel"),
            "OptionsButton" => {
                crate::hud::Hud::menu_panel(m, "EscMenuOptionsPanel");
                self.options_page = "OptionsPanel";
                crate::options::panel::show(m, "OptionsPanel");
            }
            "OptionsPreviousButton" => crate::hud::Hud::menu_panel(m, "MainPanel"),
            "GameplayButton" | "VideoButton" | "SoundButton" => {
                self.options_page = match name {
                    "GameplayButton" => "GameplayPanel",
                    "VideoButton" => "VideoPanel",
                    _ => "SoundPanel",
                };
                self.options_fill = true;
                crate::options::panel::show(m, self.options_page);
            }
            "OptionsOKButton" => {
                let speed = crate::options::panel::read(m, self.options_page, &mut self.options);
                // A game played alone's speed changes as the original's does, by its action
                // (0x03, read: the options' Normal and then Fast).
                if let (Some(s), Some(g)) = (speed, self.game.as_mut()) {
                    let s = s.min(2);
                    if self.net.is_some() {
                        g.world.game_speed = s as i32;
                    } else if g.world.game_speed != s as i32 {
                        let player = g.world.local_player;
                        g.apply(w3_game::replay::Command::SetSpeed { player, speed: s as u8 });
                    }
                }
                self.options.store();
                self.options_page = "OptionsPanel";
                crate::options::panel::show(m, "OptionsPanel");
            }
            "OptionsCancelButton" => {
                self.options_page = "OptionsPanel";
                crate::options::panel::show(m, "OptionsPanel");
            }
            "SoundCheckBox" | "MusicCheckBox" | "MouseScrollDisable" => crate::options::panel::sync(m),
            "TipsButton" | "TipsBackButton" | "TipsNextButton" => {
                let n = self.tips.len().max(1);
                self.tip = match name {
                    "TipsNextButton" => (self.tip + 1) % n,
                    "TipsBackButton" => (self.tip + n - 1) % n,
                    _ => self.tip,
                };
                crate::hud::Hud::menu_panel(m, "TipsPanel");
                m.set_text("TipsTextArea", self.tips.get(self.tip).map_or("", |s| s.as_str()));
                m.set_selected("TipsTextArea", 0);
            }
            // DisableRestartMission takes Restart away.
            "RestartButton" if !self.game.as_ref().is_some_and(|g| g.world.restart_disabled) => {
                h.menu = None;
                self.restart_requested = true;
            }
            "SaveGameButton" | "LoadGameButton" => {
                crate::hud::Hud::menu_panel(m, "EscMenuSaveGamePanel");
                // A network game saves to Save\Multiplayer.
                let network = self.game.as_ref().is_some_and(|g| g.world.network);
                let dir = if network { crate::data::multiplayer_save_dir().unwrap_or_default() } else { self.saves_dir.clone() };
                let mut panel = crate::saveload::SavePanel::new(name == "LoadGameButton", dir);
                // A new save is offered the map's name and the date and time, to keep or
                // change.
                if !panel.load {
                    if let Some(g) = self.game.as_ref() {
                        panel.text.set(crate::saveload::suggested_name(&g.world.localized(&self.info.name)));
                    }
                }
                h.save_panel = Some(panel);
            }
            "SaveGameCancelButton" | "LoadGameCancelButton" => {
                h.save_panel = None;
                crate::hud::Hud::menu_panel(m, "MainPanel");
            }
            "SaveGameSaveButton" => {
                let Some(p) = h.save_panel.as_mut() else { return };
                let Some(path) = p.target() else { return };
                if path.exists() {
                    p.confirm = Some(crate::saveload::Confirm::Overwrite(path));
                } else {
                    self.save_to(&path);
                }
            }
            "OverwriteOverwriteButton" => {
                if let Some(crate::saveload::Confirm::Overwrite(path)) = h.save_panel.as_mut().and_then(|p| p.confirm.take()) {
                    self.save_to(&path);
                }
            }
            "SaveGameDeleteButton" => {
                if let Some(p) = h.save_panel.as_mut() {
                    p.confirm = p.selected_path().map(crate::saveload::Confirm::Delete);
                }
            }
            "DeleteDeleteButton" => {
                if let Some(p) = h.save_panel.as_mut() {
                    if let Some(crate::saveload::Confirm::Delete(path)) = p.confirm.take() {
                        if let Err(e) = std::fs::remove_file(&path) {
                            log::error!("deleting {}: {e}", path.display());
                        }
                        p.refresh();
                    }
                }
            }
            "OverwriteCancelButton" | "DeleteCancelButton" => {
                if let Some(p) = h.save_panel.as_mut() {
                    p.confirm = None;
                }
            }
            "LoadGameLoadButton" => {
                if let Some(path) = h.save_panel.as_ref().and_then(|p| p.selected_path()) {
                    self.load_requested = Some(path);
                    h.save_panel = None;
                    h.menu = None;
                }
            }
            other => log::debug!("game menu button {other} has no handler yet"),
        }
    }

    /// Saves the game: in a network game on every computer at once (a command all
    /// carry out), else here.
    fn save_to(&mut self, path: &std::path::Path) {
        let Some(g) = self.game.as_mut() else { return };
        if g.world.network {
            // (The file's name with its extension, as the original's action carries it.)
            let name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            g.apply(w3_game::replay::Command::Save { name });
            if let Some(h) = self.hud.as_mut() {
                h.save_panel = None;
                h.menu = None;
            }
            return;
        }
        self.write_save(path);
    }

    /// F6: saves a game played alone in the saved games' folder, while it is not yet won
    /// or lost, named by UI\MiscUI.txt's [Misc] QuickSaveFile with ".w3z" (FUN_6f3c5a70,
    /// and FUN_6f3c5980 loads it from `Save\<profile>`).
    pub fn quick_save(&mut self, misc_ui: &w3_formats::profile::Profile) {
        if self.ended || !self.user_control() {
            return;
        }
        let Some(g) = self.game.as_ref() else { return };
        if g.world.network || self.playback.is_some() {
            return;
        }
        let name = misc_ui.get_str("Misc", "QuickSaveFile").unwrap_or_default();
        let path = self.saves_dir.join(format!("{}.{}", name.trim(), crate::saveload::EXTENSION));
        self.write_save(&path);
    }

    /// The Autosave option: a game played alone saves itself every five game minutes,
    /// over one file per map ("Autosave <map>"), while the player controls it and it is
    /// neither won nor lost, nor paused under a menu.
    fn autosave(&mut self) {
        const EVERY: f32 = 300.0;
        if !self.options.autosave || self.ended || self.net.is_some() || self.playback.is_some() || !self.user_control() {
            return;
        }
        let Some(g) = self.game.as_ref() else { return };
        if g.world.network || self.hud.as_ref().is_some_and(|h| h.menu.is_some()) {
            return;
        }
        let due = *self.last_autosave.get_or_insert(g.world.time) + EVERY;
        if g.world.time < due {
            return;
        }
        self.last_autosave = Some(g.world.time);
        let map: String = w3_ui::strip_color_codes(&g.world.localized(&self.info.name)).chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '(' | ')')).collect();
        let path = self.saves_dir.join(format!("Autosave {}.{}", map.trim(), crate::saveload::EXTENSION));
        let res = self.save_files().and_then(|w3z| {
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(&path, w3z).map_err(Into::into)
        });
        match res {
            Ok(()) => log::info!("autosaved {}", path.display()),
            Err(e) => log::error!("autosaving {}: {e:#}", path.display()),
        }
    }

    /// Writes the game to a saved game file (the original's format) and returns to the
    /// game.
    fn write_save(&mut self, path: &std::path::Path) {
        let res = self.save_files().and_then(|w3z| {
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(path, w3z).map_err(Into::into)
        });
        if let Err(e) = res {
            log::error!("saving {}: {e:#}", path.display());
        }
        if let Some(h) = self.hud.as_mut() {
            h.save_panel = None;
            h.menu = None;
        }
    }

    /// Pointer movement, for tooltips.
    /// Lets go of the left button: ends dragging a game menu slider.
    pub fn left_release(&mut self, sx: f32, sy: f32, size: (u32, u32)) {
        if !std::mem::take(&mut self.menu_drag) {
            return;
        }
        let (ux, uy) = self.to_ui(sx, sy, size);
        if let Some(m) = self.hud.as_mut().and_then(|h| h.menu.as_mut()) {
            if let Some(i) = m.pointer_up(ux, uy) {
                let name = m.frames[i].name.clone();
                self.menu_button(&name);
            }
        }
    }

    /// The trackable under a screen point: the nearest whose model's bounds, projected,
    /// hold it.
    fn trackable_at(&self, sx: f32, sy: f32, size: (u32, u32)) -> Option<u32> {
        let g = self.game.as_ref()?;
        if self.over_console(sx, sy, size) {
            return None;
        }
        let mut best: Option<(f32, u32)> = None;
        for &h in &g.world.trackables {
            let Some(v) = self.effects.get(&h) else { continue };
            let c = v.inst.transform.w_axis.truncate();
            let r = v.inst.model.mdx.extent.radius.max(16.0);
            let (Some((px, py)), Some((ex, ey))) = (self.project(c, size), self.project(c + Vec3::Z * r, size)) else { continue };
            let screen_r = (ex - px).hypot(ey - py);
            let d = (sx - px).hypot(sy - py);
            if d <= screen_r && best.is_none_or(|b| d < b.0) {
                best = Some((d, h));
            }
        }
        best.map(|b| b.1)
    }

    pub fn hover(&mut self, sx: f32, sy: f32, size: (u32, u32)) {
        self.cursor = (sx, sy);
        // Moving onto a trackable tracks it (EVENT_GAME_TRACKABLE_TRACK).
        let tracked = self.trackable_at(sx, sy, size);
        if tracked != self.tracked {
            self.tracked = tracked;
            if let (Some(t), Some(g)) = (tracked, self.game.as_mut()) {
                let player = g.world.local_player;
                g.apply(w3_game::replay::Command::Trackable { player, trackable: t, hit: false });
            }
        }
        let p = self.to_ui(sx, sy, size);
        if let Some(h) = self.hud.as_mut() {
            h.pointer = p;
            // The menu's buttons light under the pointer; a slider held follows it.
            if let Some(m) = h.menu.as_mut() {
                m.pointer_move(p.0, p.1);
            }
            if let Some(s) = h.save_panel.as_mut() {
                s.pointer_move(p.0, p.1);
            }
            if let Some(q) = h.quests.as_mut() {
                q.pointer_move(p.0, p.1);
            }
            if let Some(l) = h.log_view.as_mut() {
                l.pointer_move(p.0, p.1);
            }
            // A script dialog's buttons light under the pointer (their
            // ControlMouseOverHighlight, as the original's defeat dialog shows).
            if let Some(d) = h.dialog.as_mut() {
                d.tree.pointer_move(p.0, p.1);
            }
        }
    }

    /// Whether a window over the world takes the pointer: a script dialog, the game
    /// menu, the quest or message log, or the Allies or chat dialog.
    fn window_open(&self) -> bool {
        self.hud.as_ref().is_some_and(|h| h.dialog.is_some() || h.menu.is_some() || h.quests.is_some() || h.log_view.is_some() || h.alliance.is_some() || h.chat_dialog.is_some())
    }

    /// A key press: command card hotkeys and Escape.
    /// Plays as a network game: the interface's commands go to the host, and the game
    /// moves only by the host's frames.
    pub fn start_net(&mut self, role: crate::net::Role, speed: u8) {
        if let Some(g) = self.game.as_mut() {
            g.outbox = Some(Vec::new());
            g.world.network = true;
            g.world.game_speed = speed as i32;
            if let Some(r) = g.recorder.as_mut() {
                r.replay.game_name = Some(role.game.clone());
                r.replay.net = Some(role.record.clone());
            }
        }
        self.net = Some(crate::net::Session::new(role));
    }

    /// The replay of the game played, to keep when it ends.
    pub fn take_replay(&mut self) -> Option<w3_game::replay::Replay> {
        let g = self.game.as_mut()?;
        g.close_record();
        let mut r = g.recorder.take()?.replay;
        // The local player leaves with 7 through the game menu, 11 through the victory or
        // defeat dialog (the script's EndGame) or as an observer (`FUN_6f1de050`;
        // provisional); a game over for them (a victory or a defeat) the program's games
        // count once more, however they leave (read: the original's LAN host left by the
        // menu after its victory, 7 and one more).
        let local = g.world.local_player;
        let observer = g.world.players.get(local as usize).is_some_and(|p| p.get_state(w3_game::types::player_state::OBSERVER) != 0);
        if self.left_by_script || observer {
            r.left = w3_game::replay::LEFT_OVER;
        }
        if g.world.player_results.contains_key(&local) || observer {
            r.over = true;
            crate::replays::game_over();
        }
        (!r.frames.is_empty()).then_some(r)
    }

    /// A line the player typed: a cheat, or chat shown as game.dll formats it
    /// (FUN_6f373470: "%s |c%2.2x%2.2x%2.2x%2.2x%s: |r%s", the recipient, the player's
    /// color and name, and the line).
    fn send_chat(&mut self, line: &str) {
        if self.slash_command(line) {
            return;
        }
        let to = self.hud.as_ref().map_or(0, |h| h.chat_to);
        let Some(g) = self.game.as_mut() else { return };
        let local = g.world.local_player;
        g.apply(w3_game::replay::Command::Chat { player: local, text: line.to_string(), to });
    }

    /// The next ally color mode: player colors, the minimap's, everywhere (FUN_6f3704f0).
    pub fn cycle_ally_colors(&mut self) {
        if let Some(g) = self.game.as_mut() {
            g.world.ally_color_filter = (g.world.ally_color_filter + 1) % 3;
            self.options.ally_filter = g.world.ally_color_filter as u32;
            self.options.store();
        }
    }

    /// Left, Right, Home, End, or Delete for the save panel's name or the chat bar's
    /// line, whichever has the keyboard.
    pub fn edit_key(&mut self, key: crate::editline::EditKey) {
        let Some(h) = self.hud.as_mut() else { return };
        if let Some(p) = h.save_panel.as_mut() {
            if !p.load && p.confirm.is_none() {
                p.text.key(key);
            }
        } else if let Some(line) = h.chat.as_mut() {
            line.key(key);
        }
    }

    /// A press in the save panel's name box or on the open chat bar, which puts its
    /// cursor there.  Returns whether it was taken.
    pub fn edit_click(&mut self, sx: f32, sy: f32, size: (u32, u32), db: &w3_ui::FrameDb) -> bool {
        let (x, y) = self.to_ui(sx, sy, size);
        let Some(h) = self.hud.as_mut() else { return false };
        if let (Some(p), Some(m)) = (h.save_panel.as_mut(), h.menu.as_ref()) {
            return p.edit_click(m, db, x, y);
        }
        h.chat_click(db, x, y)
    }

    pub fn key(&mut self, c: char) {
        if let Some(h) = self.hud.as_mut().filter(|h| h.chat.is_none() && h.menu.is_none()) {
            if h.replay.as_mut().is_some_and(|r| r.key(c)) {
                return;
            }
        }
        // The save panel's edit box takes typing; Enter saves and Escape cancels.
        if let Some(p) = self.hud.as_mut().and_then(|h| h.save_panel.as_mut()) {
            if p.confirm.is_none() {
                let load = p.load;
                match c {
                    '\u{1b}' => return self.menu_button(if load { "LoadGameCancelButton" } else { "SaveGameCancelButton" }),
                    '\r' | '\n' => return self.menu_button(if load { "LoadGameLoadButton" } else { "SaveGameSaveButton" }),
                    '\u{8}' if !p.load => p.text.backspace(),
                    c if !p.load && !c.is_control() && !"\\/:*?\"<>|".contains(c) => p.text.insert(c),
                    _ => {}
                }
            } else if c == '\u{1b}' {
                p.confirm = None;
            }
            return;
        }
        // The chat bar takes typing while it is open; Enter sends the line, Escape drops it.
        if let Some(text) = self.hud.as_mut().and_then(|h| h.chat.as_mut()) {
            match c {
                '\u{1b}' => {
                    self.hud.as_mut().unwrap().chat = None;
                }
                '\r' | '\n' => {
                    let line = self.hud.as_mut().unwrap().chat.take().unwrap_or_default().take();
                    if !line.trim().is_empty() {
                        self.send_chat(&line);
                    }
                }
                '\u{8}' => text.backspace(),
                c if !c.is_control() && text.chars().count() < 127 => text.insert(c),
                _ => {}
            }
            return;
        }
        if (c == '\r' || c == '\n') && self.user_control() && self.hud.as_ref().is_some_and(|h| h.menu.is_none() && h.quests.is_none() && h.log_view.is_none()) {
            // In a network game Ctrl+Enter speaks to allies, Shift+Enter to all, and Enter
            // to the chat dialog's choice, which starts as allies when the player has any
            // and everyone otherwise (CChatDialog's constructor); alone the prompt is
            // "Message:" (FUN_6f3af7f0, FUN_6f3d0500).
            let network = self.game.as_ref().is_some_and(|g| g.world.network);
            let default = self.chat_recipient();
            let to = if self.ctrl_held {
                1
            } else if self.shift_held {
                0
            } else {
                default
            };
            let key = if !network {
                "COLON_MESSAGE_SINGLEPLAYER"
            } else if to == 1 {
                "COLON_MESSAGE_ALLIES"
            } else {
                "COLON_MESSAGE_ALL"
            };
            let prompt = self.game.as_ref().map(|g| g.world.localized(key)).unwrap_or_default();
            if let Some(h) = self.hud.as_mut() {
                h.chat = Some(Default::default());
                h.chat_to = if network { to } else { 0 };
                h.chat_prompt = prompt;
            }
            return;
        }
        // Escape is the player's end-cinematic event (EVENT_PLAYER_END_CINEMATIC).
        if c == '\u{1b}' {
            if let Some(g) = self.game.as_mut() {
                let p = g.world.local_player;
                g.apply(w3_game::replay::Command::PlayerEvent { player: p, event: w3_game::event_ids::EVENT_PLAYER_END_CINEMATIC });
            }
        }
        if !self.user_control() && c != '\u{1b}' {
            return;
        }
        // Space: back to the latest event (CCameraWar3, key 0x20).
        if c == ' ' {
            self.quick_jump();
            return;
        }
        // Alt-A: the ally color mode (MINIMAPALLYCOLORTOOLTIP).
        if self.alt_held && c.eq_ignore_ascii_case(&'a') && self.hud.as_ref().is_none_or(|h| h.filter_buttons.0) {
            self.cycle_ally_colors();
            return;
        }
        // Other keys with Alt or Ctrl are the menu keys, not the command card's.
        if (self.alt_held || self.ctrl_held) && c != '\r' && c != '\n' && c != '\u{1b}' {
            return;
        }
        if c == '\u{1b}' {
            if let Some(h) = self.hud.as_mut().filter(|h| h.menu.is_some()) {
                h.menu = None;
                return;
            }
            if let Some(h) = self.hud.as_mut().filter(|h| h.quests.is_some()) {
                h.quests = None;
                return;
            }
            if let Some(h) = self.hud.as_mut().filter(|h| h.log_view.is_some()) {
                h.log_view = None;
                return;
            }
        }
        if c == '\u{1b}' && (self.item_target.take().is_some() || self.held_item.take().is_some()) {
            return;
        }
        if c == '\u{1b}' && (self.targeting.is_some() || self.placing.is_some()) {
            self.card_action(crate::card::Action::Cancel);
            return;
        }
        // Tab makes the next subgroup in the group panel active, after the last the
        // first (1.27: the panel keeps its order, the highlight moves).
        if c == '\t' {
            let next = self.hud.as_ref().and_then(|h| {
                let k = h.subgroups.iter().position(|g| self.selection.first().is_some_and(|l| g.contains(l)))?;
                h.subgroups.get((k + 1) % h.subgroups.len()).cloned()
            });
            if let Some(g) = next {
                self.activate_subgroup(&g);
            }
            return;
        }
        let c = c.to_ascii_uppercase();
        if let Some(b) = self.hud.as_ref().and_then(|h| h.card.iter().find(|b| b.hotkey.map(|k| k.to_ascii_uppercase()) == Some(c)).cloned()) {
            if b.enabled {
                self.card_action(b.action);
            }
        }
    }

    /// Right-click: a smart order to every selected unit the local player owns.
    pub fn command(&mut self, sx: f32, sy: f32, size: (u32, u32)) {
        if !self.user_control() {
            return;
        }
        if self.targeting.take().is_some() || self.placing.take().is_some() || self.item_target.take().is_some() || self.held_item.take().is_some() {
            return;
        }
        let (ux, uy) = self.to_ui(sx, sy, size);
        // A right click in the Allies dialog takes an amount away.
        let shift = self.shift_held;
        if let Some(d) = self.hud.as_mut().and_then(|h| h.alliance.as_mut()) {
            d.click(ux, uy, false, shift);
            return;
        }
        // A right-click on an item picks it up to move.
        if let Some(slot) = self.hud.as_ref().and_then(|h| h.inventory_at(ux, uy)) {
            if let (Some(&u), Some(g)) = (self.selection.first(), self.game.as_ref()) {
                if g.world.unit(u).is_some_and(|un| w3_game::natives::players::controls(&g.world, g.world.local_player, u) && un.inventory.get(slot).is_some_and(|&i| i != 0)) {
                    self.held_item = Some((u, slot));
                }
            }
            return;
        }
        if let Some((wx, wy)) = self.hud.as_ref().and_then(|h| h.minimap_to_world(ux, uy)) {
            let formation = self.formation_on();
            let mut done = false;
            if let Some(g) = self.game.as_mut() {
                let smart = w3_game::natives::basic::order_id("smart");
                let local = g.world.local_player;
                let controlled = self.selection.iter().any(|&h| w3_game::natives::players::controls(&g.world, local, h));
                done = selection_order(g, &self.selection, smart, Some((wx, wy)), 0, false, formation).ok().is_ok() && controlled;
            }
            // The point takes the order's confirmation, as one on the ground does
            // (FUN_6f394500 handing it to FUN_6f394680).
            if done {
                self.confirm_point(wx, wy, w3_game::natives::basic::order_id("move"));
            }
            return;
        }
        // Right-clicking an autocast button toggles its autocast for the selection.
        if let Some((on, off, state)) = self.hud.as_ref().and_then(|h| h.button_at(ux, uy)).and_then(|b| b.autocast) {
            if let Some(g) = self.game.as_mut() {
                let order = w3_game::natives::basic::order_id(if state { off } else { on });
                selection_order(g, &self.selection, order, None, 0, false, false);
            }
            return;
        }
        if self.over_console(sx, sy, size) {
            return;
        }
        let target = self.pick_unit(sx, sy, size).or_else(|| self.pick_item(sx, sy, size)).or_else(|| self.pick_order_destructable(sx, sy, size));
        let point = self.ground_at(sx, sy, size);
        let formation = self.formation_on();
        let Some(g) = self.game.as_mut() else { return };
        let local = g.world.local_player;
        let smart = w3_game::natives::basic::order_id("smart");
        let controlled = self.selection.iter().any(|&h| w3_game::natives::players::controls(&g.world, local, h));
        let ordered = target.is_some_and(|t| self.selection.iter().any(|&h| h != t && w3_game::natives::players::controls(&g.world, local, h)));
        let mut done = false;
        if target.is_some() || point.is_some() {
            done = selection_order(g, &self.selection, smart, point, target.unwrap_or(0), self.shift_held, formation).ok().is_ok();
        }
        // The target takes an indicator (FUN_6f392fa0, FUN_6f394840); a point on the
        // ground the order's confirmation, in the move's color whatever the order
        // becomes (FUN_6f394680), with Shift too.
        match (target, point) {
            (Some(t), _) if ordered && done => self.target_indicator(t),
            (None, Some((x, y))) if controlled && done => self.confirm_point(x, y, w3_game::natives::basic::order_id("move")),
            _ => {}
        }
        self.order_ack();
    }

    /// The first selected unit acknowledges an order: "YesAttack" when it is now
    /// attacking, else "Yes".
    fn order_ack(&mut self) {
        let Some(g) = &self.game else { return };
        let Some(&h) = self.selection.iter().find(|&&h| g.world.unit(h).is_some_and(|u| w3_game::natives::players::controls(&g.world, g.world.local_player, h) && !u.is_building)) else { return };
        let attacking = g.world.unit(h).is_some_and(|u| matches!(u.action, w3_game::types::Action::Attack { .. } | w3_game::types::Action::AttackMove { .. }));
        self.ack_clicks = 0;
        self.ack(h, if attacking { "YesAttack" } else { "Yes" }, None);
    }

    /// Creates and updates render instances for destructables.
    pub fn sync_destructables(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, assets: &mut Assets) {
        let Some(g) = self.game.as_ref() else { return };
        let w = &g.world;
        // A quarter of those shown are looked at each frame, new ones at once (a map's
        // thousands of trees, every frame, were a phone's millisecond and more).
        self.dest_phase = (self.dest_phase + 1) % 4;
        if self.dest_phase == 0 || self.dests.len() > w.destructable_order.len() {
            self.dests.retain(|h, _| matches!(w.handles.get(*h), Some(w3_game::types::Obj::Destructable(_))));
        }
        for (k, &h) in w.destructable_order.iter().enumerate() {
            let known = self.dests.contains_key(&h);
            if known && k % 4 != self.dest_phase {
                continue;
            }
            let Some(w3_game::types::Obj::Destructable(d)) = w.handles.get(h) else { continue };
            if !known {
                let Some(o) = w.objects.destructables.get(d.type_id) else { continue };
                let file = o.str("file");
                let model = assets
                    .model(device, queue, &format!("{file}{}", d.variation))
                    .or_else(|| assets.model(device, queue, &file));
                let Some(model) = model else { continue };
                let mut inst = ModelInstance::new(model);
                inst.transform = Mat4::from_scale_rotation_translation(
                    Vec3::splat(d.scale),
                    Quat::from_rotation_z(d.facing.to_radians()),
                    Vec3::new(d.x, d.y, d.z),
                );
                let tex_id = o.int("texID") as u32;
                let tex_file = o.str("texFile");
                if tex_id != 0 && !tex_file.is_empty() && tex_file != "_" {
                    let t = assets.textures.get_or_white(device, queue, &tex_file);
                    inst.replaceable.insert(tex_id, t);
                }
                // Its type's tint (DestructableData colorR, colorG, colorB; w3b bvcr...).
                let c = |f: &str| o.str(f).trim().parse::<f32>().map_or(1.0, |v| v / 255.0);
                inst.tint = glam::Vec4::new(c("colorR"), c("colorG"), c("colorB"), 1.0);
                let alive = d.life > 0.0;
                inst.play(if alive { "stand" } else { "death" });
                if !alive {
                    // Already dead when placed: show the end of the death animation.
                    // (The sequence's own length: a frame past what a u32 holds overflows
                    // the instance's time when read before its next advance.)
                    let seq = inst.sequence.and_then(|s| inst.model.mdx.sequences.get(s));
                    inst.frame = seq.map_or(0.0, |s| (s.end - s.start) as f32);
                }
                self.dests.insert(h, (inst, alive));
            }
            let (inst, alive) = self.dests.get_mut(&h).unwrap();
            inst.visible = d.visible;
            if *alive && d.life <= 0.0 {
                *alive = false;
                inst.play("death");
            } else if !*alive && d.life > 0.0 {
                *alive = true;
                inst.play("birth");
            }
            // A script's animation (SetDestructableAnimation), at its speed.  (Most never
            // have one: their serial stays 0, and they are not looked up.)
            if d.anim_serial != 0 || (!self.dest_anims.is_empty() && self.dest_anims.contains_key(&h)) {
                let seen = self.dest_anims.get(&h).map_or(0, |a| a.0);
                if d.anim_serial != seen {
                    if let Some(name) = &d.animation {
                        inst.play(name);
                    }
                }
                self.dest_anims.insert(h, (d.anim_serial, d.anim_speed));
            }
        }
    }

    /// Shows items on the ground with their ItemData model and scale, each only while the
    /// local player sees where it lies: an item has no fog ghost, so one in a fogged or
    /// masked cell is not drawn, picked, or hovered (measured on 1.27 with a script's
    /// items on Dark Forest: one seen, then fogged, vanished at once and showed again when
    /// seen; one made, moved, or removed in the fog changed nothing there until seen; one
    /// in the black mask stayed unseen when a script fogged its cell, and showed only
    /// while a fog modifier made it visible).
    /// Ground items face 270 degrees, south (measured on 1.27: Mini-RPG's Shimmerweed,
    /// whose fronds and fruit sit unevenly around it, matched only so; unturned it looked
    /// a third narrower).
    pub fn sync_items(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, assets: &mut Assets) {
        let Some(g) = self.game.as_ref() else { return };
        let w = &g.world;
        let local = w.local_player;
        self.items.retain(|h, _| w.item(*h).is_some_and(|i| i.owner_unit == 0 && i.visible));
        for &h in &w.item_order {
            let Some(it) = w.item(h) else { continue };
            if it.owner_unit != 0 || !it.visible {
                continue;
            }
            if !self.items.contains_key(&h) {
                let Some(o) = w.objects.items.get(it.type_id) else { continue };
                let Some(model) = assets.model(device, queue, &o.str("file")) else { continue };
                let mut inst = ModelInstance::new(model);
                inst.play("stand");
                let scale = o.real("scale");
                let z = self.terrain.height_at(it.x, it.y);
                inst.transform = Mat4::from_scale_rotation_translation(Vec3::splat(if scale > 0.0 { scale } else { 1.0 }), item_facing(), Vec3::new(it.x, it.y, z));
                self.items.insert(h, inst);
            }
            let inst = self.items.get_mut(&h).unwrap();
            let z = self.terrain.height_at(it.x, it.y);
            let s = inst.transform.to_scale_rotation_translation().0;
            inst.transform = Mat4::from_scale_rotation_translation(s, item_facing(), Vec3::new(it.x, it.y, z));
            inst.visible = w.fog_state(it.x, it.y, local) == w3_game::fog::FOG_VISIBLE;
        }
    }

    /// The ground item under a screen point.
    pub fn pick_item(&self, sx: f32, sy: f32, size: (u32, u32)) -> Option<u32> {
        let g = self.game.as_ref()?;
        let mut best: Option<(f32, u32)> = None;
        for (&h, inst) in &self.items {
            if !inst.visible {
                continue;
            }
            let p = inst.transform.w_axis.truncate();
            let Some(c) = self.project(p + Vec3::Z * 30.0, size) else { continue };
            let Some(e) = self.project(p + Vec3::new(40.0, 0.0, 30.0), size) else { continue };
            let r = (e.0 - c.0).abs().max(10.0);
            let d = (c.0 - sx).hypot(c.1 - sy);
            if d <= r && best.is_none_or(|b| d < b.0) {
                best = Some((d, h));
            }
        }
        let _ = g;
        best.map(|b| b.1)
    }

    /// Creates, updates, and removes effect instances to match the game's effects: each
    /// plays its birth then stand; a destroyed one plays its death (or finishes what it
    /// plays when it has none) and is then dropped from the game.
    pub fn sync_effects(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, assets: &mut Assets) {
        let Some(g) = self.game.as_ref() else { return };
        let w = &g.world;
        let local = w.local_player;
        // The game's effects listed again only after a step of the game (a map's
        // thousands of other handles walked each frame were a tenth of a phone's frame).
        let stamp = (w.game_ms, w.handles.len());
        let stepped = self.effect_list.0 != Some(stamp);
        if stepped {
            self.effects.retain(|h, _| *h >= LOCAL_FX || matches!(w.handles.get(*h), Some(w3_game::types::Obj::Effect(_))));
            self.effect_list = (Some(stamp), w.handles.of_kind(w3_game::types::kind::EFFECT).map(|(h, _)| h).collect());
        }
        let list = std::mem::take(&mut self.effect_list.1);
        let mut finished = Vec::new();
        for &h in &list {
            let Some(w3_game::types::Obj::Effect(e)) = w.handles.get(h) else { continue };
            if !self.effects.contains_key(&h) {
                let Some(model) = (!e.model.is_empty()).then(|| assets.model(device, queue, &e.model)).flatten() else {
                    if e.destroyed {
                        finished.push(h);
                    }
                    continue;
                };
                let mut inst = ModelInstance::new(model);
                let props = match &e.target {
                    Some((t, _)) => w.unit(*t).and_then(|u| w.objects.units.get(u.type_id)).map(|o| o.str("Attachmentanimprops").to_ascii_lowercase()).unwrap_or_default(),
                    None => String::new(),
                };
                let has = |i: &ModelInstance, n: &str| w3_render::anim::find_sequence(&i.model.mdx, n).is_some();
                let first = if e.destroyed && has(&inst, "death") { "death" } else if has(&inst, "birth") { "birth" } else { "stand" };
                play_with_props(&mut inst, first, &props);
                self.effects.insert(h, EffectView { inst, props, dying: e.destroyed, done: false });
            }
            let v = self.effects.get_mut(&h).unwrap();
            if e.destroyed && !v.dying {
                v.dying = true;
                if w3_render::anim::find_sequence(&v.inst.model.mdx, "death").is_some() {
                    play_with_props(&mut v.inst, "death", &v.props);
                } else if !v.inst.model.mdx.sequences.get(v.inst.sequence.unwrap_or(usize::MAX)).is_some_and(|s| s.non_looping) {
                    v.done = true;
                }
            }
            if v.inst.finished || v.inst.looped {
                let birth = v.inst.sequence.and_then(|s| v.inst.model.mdx.sequences.get(s)).is_some_and(|s| s.name.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("birth")));
                if v.dying {
                    v.done = true;
                } else if v.inst.finished || birth {
                    play_with_props(&mut v.inst, "stand", &v.props);
                }
                v.inst.looped = false;
            }
            if v.done {
                finished.push(h);
                v.inst.visible = false;
                continue;
            }
            // Art standing on its own moves and shows or hides only as the game steps.
            if e.target.is_none() && !stepped {
                continue;
            }
            let pos = match &e.target {
                Some((t, attach)) => match self.units.get(t) {
                    Some(uv) if uv.inst.visible => Some(attachment_point(&uv.inst, attach)),
                    Some(_) => None,
                    None => w.widget_pos(*t).map(|(x, y)| Vec3::new(x, y, self.terrain.height_at(x, y))),
                },
                None => Some(Vec3::new(e.x, e.y, e.z)),
            };
            // Art on a unit takes the unit's scale (measured: Vampiric Aura's ring on a
            // footman scaled to 2 is twice that on one at 1 in the original).
            let scale = e.target.as_ref().and_then(|(t, _)| w.unit(*t)).map_or(1.0, |u| u.scale);
            match pos {
                Some(p) => {
                    v.inst.transform = Mat4::from_scale_rotation_translation(Vec3::splat(scale), Quat::from_rotation_z(e.facing.to_radians()), p);
                    v.inst.visible = w.fog_state(p.x, p.y, local) != w3_game::fog::FOG_MASKED;
                }
                None => v.inst.visible = false,
            }
        }
        self.effect_list.1 = list;
        // Level-up art: one Stand on the hero's origin, where the local player sees it.
        for unit in std::mem::take(&mut self.level_fx.pending) {
            if let Some(m) = assets.model(device, queue, LEVELUP_ART) {
                let mut inst = ModelInstance::new(m);
                play_with_props(&mut inst, "stand", "");
                let key = LOCAL_FX + self.level_fx.next % 0x0fff_ffff;
                self.level_fx.next = self.level_fx.next.wrapping_add(1);
                self.effects.insert(key, EffectView { inst, props: String::new(), dying: true, done: false });
                self.level_fx.on.push((key, unit));
            }
        }
        let units = &self.units;
        let effects = &mut self.effects;
        self.level_fx.on.retain(|&(key, unit)| {
            let Some(v) = effects.get_mut(&key) else { return false };
            if v.inst.finished || v.inst.looped {
                effects.remove(&key);
                return false;
            }
            match units.get(&unit) {
                Some(uv) if uv.inst.visible => {
                    let p = attachment_point(&uv.inst, "origin");
                    v.inst.transform = Mat4::from_translation(p);
                    v.inst.visible = w.fog_state(p.x, p.y, local) != w3_game::fog::FOG_MASKED;
                }
                _ => v.inst.visible = false,
            }
            true
        });
        if let Some(g) = self.game.as_mut() {
            for h in finished {
                if matches!(g.world.handles.get(h), Some(w3_game::types::Obj::Effect(e)) if e.destroyed) {
                    g.world.handles.remove(h);
                    self.effects.remove(&h);
                }
            }
        }
    }

    /// The models answering orders and the selection, made and placed for this frame:
    /// the confirmation at the point last ordered to, the lead unit's waypoints, the
    /// selected structures' rally flags, and the color of each destructable an
    /// indicator flashes.  The flags take the local player's color (CWorldFrameWar3's
    /// +0x198, FUN_6f35b620) and show through the fog.
    fn sync_feedback(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, assets: &mut Assets) {
        let Some(g) = self.game.as_ref() else { return };
        let w = &g.world;
        let local = w.local_player;
        let team = w.players.get(local as usize).map_or(0, |p| p.color as u8);
        let controls = |h: u32| w3_game::natives::players::controls(w, local, h);
        let feedback = &mut self.feedback;
        let terrain = &self.terrain;
        // The confirmation (FUN_6f380fd0): laid on the ground at the point, colored,
        // and its Stand played once from its start.
        if let Some((x, y, color)) = feedback.confirm_at.take() {
            if feedback.confirm.is_none() {
                let path = assets.frames.decorate("TargetPointConfirm");
                feedback.confirm = assets.model(device, queue, &path).map(ModelInstance::new);
            }
            if let Some(inst) = feedback.confirm.as_mut() {
                inst.transform = ground_frame(terrain, x, y);
                inst.tint = glam::Vec4::from_array(color);
                inst.play("stand");
                inst.looped = false;
                inst.visible = true;
            }
        }
        // Where a widget stands: a unit as it is drawn.
        let widget_at = |h: u32| -> Option<Vec3> {
            match self.units.get(&h) {
                Some(v) => v.inst.visible.then(|| v.inst.transform.w_axis.truncate()),
                None => w.widget_pos(h).map(|(x, y)| Vec3::new(x, y, terrain.height_at(x, y))),
            }
        };
        let flag = |assets: &mut Assets, key: &str| -> Option<ModelInstance> {
            let path = assets.frames.decorate(key);
            let mut inst = ModelInstance::new(assets.model(device, queue, &path)?);
            inst.team = team;
            inst.play("birth");
            Some(inst)
        };
        // The waypoints of the local leader, the first unit selected when the player
        // commands it (FUN_6f293110 and FUN_6f38c0d0: all made again, from their births,
        // as the leader changes): a flag at each order given with Shift (FUN_6f38ba60;
        // FUN_6f386ee0 takes those flagged 4), at its point lying along the ground
        // (FUN_6f38b1c0) or on its target (FUN_6f38b7a0, FUN_6f38bc10), kept while the
        // order is waiting or carried out (FUN_6f386b00).
        let lead = self.selection.first().copied().filter(|&h| controls(h));
        if lead != feedback.lead {
            feedback.lead = lead;
            feedback.waypoints.clear();
        }
        // Its orders flagged 4 are the one taken from its queue that it carries out and
        // those waiting there; one on a unit its owner cannot see shows none
        // (FUN_6f69e1c0).
        let mut flagged: Vec<(i32, f32, f32, u32)> = Vec::new();
        if let Some(u) = lead.and_then(|h| w.unit(h)) {
            flagged.extend(u.extra.queued_current.filter(|_| !matches!(u.action, w3_game::types::Action::Idle)));
            flagged.extend(u.extra.order_queue.iter().copied().filter(|o| o.0 != w3_game::aiposts::AI_IDLE_ORDER));
            flagged.retain(|o| o.3 == 0 || w.unit(o.3).is_none() || w.unit_visible_to(o.3, u.owner));
        }
        feedback.waypoints.retain(|(o, _)| flagged.contains(o));
        for o in &flagged {
            if !feedback.waypoints.iter().any(|(k, _)| k == o) {
                if let Some(inst) = flag(assets, "WaypointIndicator") {
                    feedback.waypoints.push((*o, inst));
                }
            }
        }
        for (o, inst) in &mut feedback.waypoints {
            let at = if o.3 != 0 { widget_at(o.3) } else { Some(Vec3::new(o.1, o.2, 0.0)) };
            match at {
                Some(p) => {
                    inst.transform = ground_frame(terrain, p.x, p.y);
                    inst.visible = true;
                }
                None => inst.visible = false,
            }
        }
        // The rally flag of each selected unit with a rally point whose owner shares
        // control with the player (its selection, FUN_6f697a10, has its rally's
        // FUN_6f4352d0 test FUN_6f1ea8b0 and show it; its leaving the selection hides it,
        // FUN_6f41a2f0): on the ground facing away from the unit (FUN_6f3800f0), or
        // standing on a widget, a unit's at its "sprite rallypoint" attachment
        // (FUN_6f380460).
        let rallies: Vec<(u32, (u32, (f32, f32)), Mat4)> = self
            .selection
            .iter()
            .filter(|&&h| controls(h))
            .filter_map(|&h| {
                let u = w.unit(h)?;
                if u.dead || u.hidden {
                    return None;
                }
                let from = widget_at(h).unwrap_or(Vec3::new(u.x, u.y, terrain.height_at(u.x, u.y)));
                let t = u.extra.rally_target;
                if t != 0 && t != h {
                    // A dead one's (vf 0x13c, a unit's +0x5c bit 0x100) at its place on
                    // the ground, as a point's (FUN_6f435170).
                    let dead = match w.handles.get(t) {
                        Some(w3_game::types::Obj::Unit(v)) => v.dead,
                        Some(w3_game::types::Obj::Destructable(d)) => d.life <= 0.0,
                        _ => false,
                    };
                    let to = match self.units.get(&t) {
                        Some(v) if !dead => v.inst.visible.then(|| attachment_point(&v.inst, "sprite rallypoint"))?,
                        _ => widget_at(t)?,
                    };
                    let at = if dead { rally_frame(from, Vec3::new(to.x, to.y, terrain.height_at(to.x, to.y))) } else { Mat4::from_translation(to) };
                    return Some((h, (t, (0.0, 0.0)), at));
                }
                let (x, y) = u.rally?;
                Some((h, (0, (x, y)), rally_frame(from, Vec3::new(x, y, terrain.height_at(x, y)))))
            })
            .take(16)
            .collect();
        // A flag shows anew, from its birth, as its rally point changes (the rally's
        // FUN_6f4352d0 showing it again).
        feedback.rallies.retain(|(h, key, _)| rallies.iter().any(|r| r.0 == *h && r.1 == *key));
        for &(h, key, at) in &rallies {
            if !feedback.rallies.iter().any(|(k, _, _)| *k == h) {
                if let Some(inst) = flag(assets, "RallyIndicatorDst") {
                    feedback.rallies.push((h, key, inst));
                }
            }
            if let Some((_, _, inst)) = feedback.rallies.iter_mut().find(|(k, _, _)| *k == h) {
                inst.transform = at;
                inst.visible = true;
            }
        }
        // A destructable an indicator flashes takes its flash's color while it shows, and
        // its own otherwise (FUN_6f38da30: the sprite's color, vf 0x30, or the widget's
        // own again, vf 0xb4).
        let now = self.time;
        let lit: Vec<(u32, [f32; 4])> = self.indicators.iter().filter(|i| i.shown(now)).filter_map(|i| Some((i.widget, i.flash?))).collect();
        for h in feedback.tinted.drain(..).chain(lit.iter().map(|l| l.0)).collect::<Vec<_>>() {
            let Some((inst, _)) = self.dests.get_mut(&h) else { continue };
            if let Some((_, c)) = lit.iter().find(|l| l.0 == h) {
                inst.tint = glam::Vec4::new(c[0], c[1], c[2], 1.0);
            } else if let Some(w3_game::types::Obj::Destructable(d)) = w.handles.get(h) {
                // Its type's tint (DestructableData colorR, colorG, colorB).
                let o = w.objects.destructables.get(d.type_id);
                let c = |f: &str| o.and_then(|o| o.str(f).trim().parse::<f32>().ok()).map_or(1.0, |v| v / 255.0);
                inst.tint = glam::Vec4::new(c("colorR"), c("colorG"), c("colorB"), 1.0);
            }
        }
        feedback.tinted = lit.into_iter().map(|l| l.0).collect();
    }

    /// Draws each missile in flight at its place, rising from its launch height to its
    /// target's impact height (impactZ) along an arc whose peak is its arc times the
    /// distance (a parabola; the engine's own curve was not traced), facing along its
    /// path.  A missile that has landed plays its death where it fell, then goes.
    pub fn sync_missiles(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, assets: &mut Assets) {
        let Some(g) = self.game.as_ref() else { return };
        let w = &g.world;
        let local = w.local_player;
        let current: std::collections::HashSet<u32> = w.missiles.iter().map(|m| m.id).collect();
        let landing = self.presentation.previous.missiles.values().filter(|m| !current.contains(&m.id));
        let shown: Vec<_> = w.missiles.iter().chain(landing).collect();
        let target_of = |m: &w3_game::sim::Missile| m.bullet.as_ref().filter(|b| b.aimed).and_then(|b| b.seen)
            .or(m.impact).or_else(|| w.widget_pos(m.target)).unwrap_or((m.x, m.y));
        let samples: HashMap<_, _> = shown.iter().filter_map(|m| {
            self.presentation.missile(w, m, glam::Vec2::from(target_of(m))).map(|sample| (m.id, sample))
        }).collect();
        let live: std::collections::HashSet<u32> = shown.iter().filter(|m| {
            samples.get(&m.id).is_some_and(|(_, landed)| !landed)
                && (current.contains(&m.id) || self.presentation.alpha() < 1.0)
        }).map(|m| m.id).collect();
        // Landed: play the death, or drop at once without one.
        self.missiles.retain(|id, v| {
            if live.contains(id) {
                return true;
            }
            if !v.dying {
                v.dying = true;
                if w3_render::anim::find_sequence(&v.inst.model.mdx, "death").is_some() {
                    v.inst.play("death");
                    return true;
                }
                return false;
            }
            !(v.inst.finished || v.inst.looped)
        });
        for m in shown {
            if !live.contains(&m.id) && !self.missiles.contains_key(&m.id) {
                continue;
            }
            if m.id == 0 || m.model.is_empty() {
                continue;
            }
            if !self.missiles.contains_key(&m.id) {
                let Some(model) = assets.model(device, queue, &m.model) else { continue };
                let mut inst = ModelInstance::new(model);
                // Its birth first, which sounds its launch, then its stand.
                let birth = w3_render::anim::find_sequence(&inst.model.mdx, "birth").is_some();
                inst.play(if birth { "birth" } else { "stand" });
                inst.team = w.unit(m.source).map_or(0, |u| world_color(w, u.owner, w.players.get(u.owner as usize).map_or(0, |p| p.color)));
                self.missiles.insert(m.id, EffectView { inst, props: String::new(), dying: false, done: false });
            }
            let target = target_of(m);
            let Some(&(position, _)) = samples.get(&m.id) else {
                self.missiles.get_mut(&m.id).unwrap().inst.visible = false;
                continue;
            };
            let target_z = w.unit(m.target).map_or(self.terrain.height_at(target.0, target.1), |t| {
                let impact = w.objects.units.get(t.type_id).map_or(60.0, |o| o.real("impactZ"));
                self.terrain.height_at(t.x, t.y) + t.extra.shown_height.unwrap_or(t.fly_height) + impact
            });
            let total = (target.0 - m.start.0).hypot(target.1 - m.start.1).max(1.0);
            let left = (target.0 - position.x).hypot(target.1 - position.y);
            let t = (1.0 - left / total).clamp(0.0, 1.0);
            let z = m.z + (target_z - m.z) * t + m.arc * total * 4.0 * t * (1.0 - t);
            let slope = (target_z - m.z) / total + m.arc * 4.0 * (1.0 - 2.0 * t);
            let yaw = (target.1 - position.y).atan2(target.0 - position.x);
            let v = self.missiles.get_mut(&m.id).unwrap();
            if !v.dying && (v.inst.finished || v.inst.looped) {
                let stand = w3_render::anim::find_sequence(&v.inst.model.mdx, "stand");
                if stand.is_some() && stand != v.inst.sequence {
                    v.inst.set_sequence(stand);
                }
                v.inst.looped = false;
            }
            v.inst.transform = Mat4::from_rotation_translation(Quat::from_rotation_z(yaw) * Quat::from_rotation_y(-slope.atan()), Vec3::new(position.x, position.y, z));
            v.inst.visible = w.fog_state(position.x, position.y, local) == w3_game::fog::FOG_VISIBLE;
        }
    }

    /// Creates, updates, and removes render instances to match the game's units.
    pub fn sync_units(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, assets: &mut Assets) {
        { let _z = crate::perf::zones::zone("s effects"); self.sync_effects(device, queue, assets); }
        { let _z = crate::perf::zones::zone("s feedback"); self.sync_feedback(device, queue, assets); }
        { let _z = crate::perf::zones::zone("s missiles"); self.sync_missiles(device, queue, assets); }
        let z_head = crate::perf::zones::zone("s head");
        if let Some(g) = self.game.as_ref() {
            let terrain = &self.terrain;
            self.weather.sync(device, queue, assets, &g.world, |x, y| terrain.height_at(x, y), self.camera.target);
        }
        let light = self.target_light();
        let Some(g) = self.game.as_ref() else { return };
        let w = &g.world;
        self.units.retain(|h, _| w.unit(*h).is_some());
        self.selection.retain(|h| w.unit(*h).is_some_and(|u| !u.dead));
        if !self.selection.is_empty() {
            self.selected_widget = None;
        }
        // A chosen destructable stays chosen while it stands, an item while it lies on
        // the ground where the player sees it.
        let items = &self.items;
        self.selected_widget = self.selected_widget.filter(|&d| match w.handles.get(d) {
            Some(w3_game::types::Obj::Destructable(x)) => x.life > 0.0,
            Some(w3_game::types::Obj::Item(_)) => items.get(&d).is_some_and(|i| i.visible),
            _ => false,
        });
        // The portrait shows the first selected unit's portrait model, or a chosen
        // destructable's portraitmodel.
        let want = self.selection.first().copied().or(self.selected_widget);
        if self.portrait.as_ref().map(|p| p.0) != want {
            self.portrait = want.and_then(|h| {
                let file = match w.handles.get(h) {
                    Some(w3_game::types::Obj::Destructable(d)) => Some(w.objects.destructables.get(d.type_id)?.str("portraitmodel")),
                    Some(w3_game::types::Obj::Item(it)) => Some(w.objects.items.get(it.type_id)?.str("file")),
                    _ => None,
                };
                if let Some(file) = file {
                    let base = file.strip_suffix(".mdl").or_else(|| file.strip_suffix(".mdx")).unwrap_or(&file).to_string();
                    let model = assets.model(device, queue, &format!("{base}_Portrait")).or_else(|| assets.model(device, queue, &file))?;
                    let mut v = UnitView { inst: ModelInstance::new(model), type_id: [0; 4], children: Vec::new(), serial: 0, requested: "portrait".into(), anim: String::new(), rng: h, queued: 0 };
                    v.pick("portrait");
                    return Some((h, v));
                }
                let u = w.unit(h)?;
                let o = w.objects.units.get(u.type_id)?;
                let file = o.str("file");
                let base = file.strip_suffix(".mdl").or_else(|| file.strip_suffix(".mdx")).unwrap_or(&file);
                let model = assets.model(device, queue, &format!("{base}_Portrait")).or_else(|| assets.model(device, queue, &file))?;
                // Qualified by the type's Animprops, so a Keep on the Town Hall's model
                // shows "Portrait Upgrade First" and that sequence's camera.
                let mut name = String::from("portrait");
                for p in o.str("Animprops").split(',').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty() && p != "_") {
                    name.push(' ');
                    name.push_str(&p);
                }
                let mut v = UnitView { inst: ModelInstance::new(model), type_id: [0; 4], children: Vec::new(), serial: 0, requested: name.clone(), anim: String::new(), rng: h, queued: 0 };
                v.inst.team = world_color(w, u.owner, u.color);
                v.pick(&name);
                Some((h, v))
            });
        }
        if let Some((_, v)) = self.portrait.as_mut() {
            if v.inst.looped || v.inst.finished {
                v.inst.looped = false;
                let name = v.requested.clone();
                v.pick(&name);
            }
        }
        // The transmission's speaker: "portrait talk" while the voice plays.
        match w.cinematic.scene.as_ref() {
            Some(s) => {
                if self.cine_portrait.as_ref().map(|p| p.0) != Some(s.unit_type) {
                    self.cine_portrait = w.objects.units.get(s.unit_type).and_then(|o| {
                        let file = o.str("file");
                        let base = file.strip_suffix(".mdl").or_else(|| file.strip_suffix(".mdx")).unwrap_or(&file);
                        let model = assets.model(device, queue, &format!("{base}_Portrait")).or_else(|| assets.model(device, queue, &file))?;
                        let mut v = UnitView { inst: ModelInstance::new(model), type_id: [0; 4], children: Vec::new(), serial: 0, requested: String::new(), anim: String::new(), rng: 1, queued: 0 };
                        v.inst.team = s.color.clamp(0, 15) as u8;
                        Some((s.unit_type, v))
                    });
                }
                let talking = w.time < s.voice_ends;
                if let Some((_, v)) = self.cine_portrait.as_mut() {
                    let want = if talking { "portrait talk" } else { "portrait" };
                    if v.requested != want || v.inst.looped || v.inst.finished {
                        v.requested = want.into();
                        v.inst.looped = false;
                        v.pick(want);
                    }
                }
            }
            None => self.cine_portrait = None,
        }
        drop(z_head);
        let z_mm = crate::perf::zones::zone("s minimap");
        let footprint = self.camera_footprint();
        let team_rgb = self.team_rgb;
        if let Some(hud) = self.hud.as_mut() {
            let ally_mode = w.ally_color_filter as u8;
            hud.ally_mode = ally_mode;
            hud.show_creeps = w.creep_camp_filter;
            hud.filter_buttons = w.minimap_filter_buttons;
            // Where masked areas are partially visible (w3i 0x10) the icons show there too.
            let partial = self.info.flags & 0x10 != 0;
            // The icons are the world's own gold mines and neutral buildings (those whose
            // type has nbmmIcon, owned by Neutral Passive), wherever they stand now: a map's
            // script may make them (MiniRPG puts its shops and fountain in a random forest),
            // where war3map.mmp has only the editor's.
            hud.minimap_icons = w
                .unit_order
                .iter()
                .filter_map(|&h| w.unit(h))
                .filter(|u| !u.dead && !u.hidden)
                .filter_map(|u| {
                    if w.ability_with_code(u.handle, codes::ability::GOLD_MINE).is_some() {
                        Some((0, u.x, u.y))
                    } else if u.owner as usize == w3_game::types::PLAYER_NEUTRAL_PASSIVE as usize && w.objects.units.get(u.type_id).is_some_and(|o| o.int("nbmmIcon") == 1) {
                        Some((1, u.x, u.y))
                    } else {
                        None
                    }
                })
                .collect();
            let shown: Vec<bool> = hud.minimap_icons.iter().map(|&(_, x, y)| partial || w.fog_state(x, y, w.local_player) != w3_game::fog::FOG_MASKED).collect();
            hud.minimap_icons_shown = shown;
            // Creep camps, the map's first ones (`minimap_camps`) while a creep of theirs
            // lives, looked at twice a second: weak below MinimapMiddleCampThreshold
            // levels, middle (MinimapMiddleCampScale) below MinimapToughCampThreshold,
            // tough beyond, where the player has explored or masked areas are partially
            // visible.
            if self.minimap_camps.is_none() {
                self.minimap_camps = Some(
                    w.creep_camp_groups()
                        .into_iter()
                        .map(|c| {
                            let (x, y, l) = w.creep_camp_marker(&c);
                            (c, x, y, l)
                        })
                        .collect(),
                );
            }
            if (w.time * 2.0).floor() != ((w.time - self.frame_dt) * 2.0).floor() || hud.minimap_camps.is_empty() {
                let num = |k: &str, d: f32| w.misc.get_str("Minimap", k).and_then(|v| v.trim().parse().ok()).unwrap_or(d);
                let argb = |k: &str| -> [f32; 4] {
                    let v: Vec<f32> = w.misc.get_list("Minimap", k).iter().filter_map(|s| s.trim().parse().ok()).collect();
                    if v.len() == 4 { [v[1] / 255.0, v[2] / 255.0, v[3] / 255.0, v[0] / 255.0] } else { [1.0; 4] }
                };
                let (middle, tough, scale) = (num("MinimapMiddleCampThreshold", 10.0) as i32, num("MinimapToughCampThreshold", 20.0) as i32, num("MinimapMiddleCampScale", 1.3));
                hud.minimap_camps = self
                    .minimap_camps
                    .iter()
                    .flatten()
                    .filter(|c| c.0.iter().any(|&h| w.unit(h).is_some_and(|u| !u.dead)))
                    .map(|c| (c.1, c.2, c.3))
                    // Not where the camp is in view: its creeps show themselves
                    // (measured: with the fog off the original shows no camp markers,
                    // the creeps as dots).
                    .filter(|&(x, y, _)| (partial || w.fog_state(x, y, w.local_player) != w3_game::fog::FOG_MASKED) && w.fog_state(x, y, w.local_player) != w3_game::fog::FOG_VISIBLE)
                    .map(|(x, y, l)| {
                        if l >= tough {
                            (x, y, argb("MinimapToughCampColor"), -1.0)
                        } else if l >= middle {
                            (x, y, argb("MinimapMiddleCampColor"), scale)
                        } else {
                            (x, y, argb("MinimapWeakCampColor"), 1.0)
                        }
                    })
                    .collect();
            }
            // The four [FogOfWar] dot colors, read once a frame (not once a unit).
            let fog_color = |key: &str| -> Option<[f32; 3]> {
                let v: Vec<f32> = w.misc.get_list("FogOfWar", key).iter().filter_map(|s| s.trim().parse().ok()).collect();
                (v.len() == 4).then(|| [v[1] / 255.0, v[2] / 255.0, v[3] / 255.0])
            };
            let dot_colors = [fog_color("FogColorPlayer"), fog_color("FogColorCreepNormal"), fog_color("FogColorAlly"), fog_color("FogColorEnemy")];
            hud.minimap_dots = w
                .unit_order
                .iter()
                .filter(|&&h| w.unit_visible_to(h, w.local_player) || w.unit(h).is_some_and(|u| u.is_building && w.fog_state(u.x, u.y, w.local_player) != w3_game::fog::FOG_MASKED))
                .filter_map(|&h| w.unit(h))
                .filter(|u| !u.dead && !u.hidden && !w.is_locust(u))
                // Gold mines and neutral buildings show as the map's minimap icons, not
                // as dots, and the neutral's other units not at all (measured: the
                // original draws Twisted Meadows' mines as its yellow resource icons alone,
                // and none of its sheep and pigs).
                .filter(|u| !(w.ability_with_code(u.handle, codes::ability::GOLD_MINE).is_some() || u.owner as usize == w3_game::types::PLAYER_NEUTRAL_PASSIVE as usize))
                .map(|u| {
                    // Ally color modes use [FogOfWar] FogColorPlayer, FogColorAlly,
                    // FogColorEnemy, and FogColorCreepNormal; the local player's own
                    // take FogColorPlayer in every mode (measured: a red player's
                    // units show white on the original's minimap with the filter off,
                    // others in their team colors).
                    // And creeps FogColorCreepNormal in every mode (measured: Twisted
                    // Meadows' creeps show dark blue with the filter off).
                    let c = if ally_mode == 0 && u.owner != w.local_player && u.owner as usize != w3_game::types::PLAYER_NEUTRAL_AGGRESSIVE as usize {
                        team_rgb[u.color.clamp(0, 15) as usize]
                    } else {
                        let key = if u.owner == w.local_player {
                            0
                        } else if u.owner as usize == w3_game::types::PLAYER_NEUTRAL_AGGRESSIVE as usize {
                            1
                        } else if w3_game::natives::players::is_ally(w, w.local_player, u.owner) {
                            2
                        } else {
                            3
                        };
                        dot_colors[key].unwrap_or(team_rgb[u.color.clamp(0, 15) as usize])
                    };
                    (u.x, u.y, [c[0], c[1], c[2], 1.0], if u.is_building { 0.004 } else { 0.0025 })
                })
                .collect();
            hud.alt_icon = w.alt_minimap_icon.clone();
            hud.minimap_alt = w
                .unit_order
                .iter()
                .filter_map(|&h| w.unit(h).map(|u| (h, u)))
                .filter(|(h, u)| u.extra.alt_icon && !u.dead && !u.hidden && w.unit_visible_to(*h, w.local_player))
                .map(|(_, u)| (u.x, u.y))
                .collect();
            hud.camera_box = footprint;
            // The minimap's fog: black over the map image, leaving FogColorFogMaskAlpha of it
            // in fogged cells and FogColorBlackMaskAlpha (or FogColorDarkMaskAlpha where
            // masked areas are partially visible) in masked ones.
            // Blight on the minimap: a pixel whose four fog cells about it are all
            // blighted (any of a cell's sixteen pathing squares) takes FogColorBlightMask
            // bitwise, its red and green and'ed with it and its blue or'ed (FUN_6f3d5ee0;
            // 0,63,63,64 darkens it to a deep blue, as the original's undead bases show).
            if let (Some(area), Some(fog)) = (hud.minimap_area, w.fog.as_ref()) {
                if self.minimap_blight_serial != Some(w.blight_serial) {
                    self.minimap_blight_serial = Some(w.blight_serial);
                    if self.minimap_image.is_none() {
                        self.minimap_image = w.chain.read("war3mapMap.blp").ok().and_then(|b| w3_formats::blp::decode_texture("war3mapMap.blp", &b).ok()).and_then(|m| m.into_iter().next()).map(|i| (i.width, i.height, i.rgba));
                    }
                    let mask: Vec<u8> = w.misc.get_list("FogOfWar", "FogColorBlightMask").iter().filter_map(|s| s.trim().parse().ok()).collect();
                    let (mr, mg, mb) = if mask.len() == 4 { (mask[1], mask[2], mask[3]) } else { (63, 63, 64) };
                    let (fw, fh) = (fog.width as i32, fog.height as i32);
                    let cell_blighted: Vec<bool> = match w.pathing.as_ref() {
                        Some(p) => (0..fw * fh)
                            .map(|i| {
                                let (cx, cy) = (i % fw, i / fw);
                                let (x0, y0) = (fog.origin.0 + cx as f32 * w3_game::fog::FOG_CELL, fog.origin.1 + cy as f32 * w3_game::fog::FOG_CELL);
                                (0..16).any(|k| {
                                    let c = p.cell_of(x0 + (k % 4) as f32 * 32.0 + 16.0, y0 + (k / 4) as f32 * 32.0 + 16.0);
                                    p.flags_at(c).is_some_and(|f| f & w3_game::blight::BLIGHT_FLAG != 0)
                                })
                            })
                            .collect(),
                        None => Vec::new(),
                    };
                    let blighted_at = |cx: i32, cy: i32| cx >= 0 && cy >= 0 && cx < fw && cy < fh && cell_blighted.get((cy * fw + cx) as usize).copied().unwrap_or(false);
                    hud.minimap_blighted = false;
                    if cell_blighted.iter().any(|&b| b) {
                        if let Some((iw, ih, base)) = &self.minimap_image {
                            let (sx, sy, side) = area.square();
                            let mut rgba = base.clone();
                            for py in 0..*ih {
                                for px in 0..*iw {
                                    let x = sx + (px as f32 + 0.5) / *iw as f32 * side;
                                    let y = sy + (1.0 - (py as f32 + 0.5) / *ih as f32) * side;
                                    let (cx, cy) = (((x - fog.origin.0) / w3_game::fog::FOG_CELL).floor() as i32, ((y - fog.origin.1) / w3_game::fog::FOG_CELL).floor() as i32);
                                    if blighted_at(cx, cy) && blighted_at(cx - 1, cy) && blighted_at(cx, cy - 1) && blighted_at(cx - 1, cy - 1) {
                                        let i = ((py * iw + px) * 4) as usize;
                                        rgba[i] &= mr;
                                        rgba[i + 1] &= mg;
                                        rgba[i + 2] |= mb;
                                    }
                                }
                            }
                            assets.textures.set_dynamic(device, queue, crate::hud::MINIMAP_TERRAIN, *iw, *ih, &rgba);
                            hud.minimap_blighted = true;
                        }
                    }
                }
            }
            // (Made again only when the fog moved, or its switches: `FogMap::serial`.)
            let fog_key = w.fog.as_ref().map(|f| (f.serial, w.fog_enabled, w.fog_mask_enabled, w.fog_boundary, w.local_player));
            if let (Some(area), true, true) = (hud.minimap_area, w.fog.is_some(), fog_key != self.minimap_fog_key || !hud.minimap_fog) {
                self.minimap_fog_key = fog_key;
                let n = crate::hud::MINIMAP_FOG_SIZE;
                let (sx, sy, side) = area.square();
                let cover = |key: &str, default: u8| -> [u8; 4] {
                    let shown: u8 = w.misc.get_str("FogOfWar", key).and_then(|v| v.trim().parse().ok()).unwrap_or(default);
                    [0, 0, 0, 255 - shown]
                };
                let dark = self.info.flags & 0x10 != 0;
                let (fogged, masked) = (cover("FogColorFogMaskAlpha", 192), if dark { cover("FogColorDarkMaskAlpha", 96) } else { cover("FogColorBlackMaskAlpha", 0) });
                let mut rgba = vec![0u8; (n * n * 4) as usize];
                for py in 0..n {
                    for px in 0..n {
                        let x = sx + (px as f32 + 0.5) / n as f32 * side;
                        // Image rows run from the top (north).
                        let y = sy + (1.0 - (py as f32 + 0.5) / n as f32) * side;
                        let c = match w.fog_state(x, y, w.local_player) {
                            w3_game::fog::FOG_VISIBLE => [0; 4],
                            w3_game::fog::FOG_FOGGED => fogged,
                            _ => masked,
                        };
                        let i = ((py * n + px) * 4) as usize;
                        rgba[i..i + 4].copy_from_slice(&c);
                    }
                }
                assets.textures.set_dynamic(device, queue, crate::hud::MINIMAP_FOG, n, n, &rgba);
                hud.minimap_fog = true;
            }
        }
        drop(z_mm);
        let _z_units = crate::perf::zones::zone("s units");
        for &h in &w.unit_order {
            let Some(u) = w.unit(h) else { continue };
            // A unit that changed type (a morph), or shows as another (Polymorph), takes
            // that model.
            let shown = w.shown_type(h).unwrap_or(u.type_id);
            if self.units.get(&h).is_some_and(|v| v.type_id != shown) {
                self.units.remove(&h);
            }
            if !self.units.contains_key(&h) {
                let Some(o) = w.objects.units.get(shown) else { continue };
                let file = o.str("file");
                let Some(model) = assets.model(device, queue, &file) else { continue };
                let children = model
                    .mdx
                    .attachments
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| !a.path.is_empty())
                    .filter_map(|(i, a)| assets.model(device, queue, &a.path).map(|m| (i, ModelInstance::new(m))))
                    .collect();
                let inst = ModelInstance::new(model);
                let mut view = UnitView { inst, type_id: shown, children, serial: u32::MAX, requested: String::new(), anim: String::new(), rng: h, queued: 0 };
                view.update(&u.anim, u.anim_serial, &u.extra.anim_queue, u.is_hero);
                self.units.insert(h, view);
            }
            let (position, facing) = self.unit_pose(w, u);
            let view = self.units.get_mut(&h).unwrap();
            // A unit's animations cross-fade over its blend (UnitUI blend, or
            // SetUnitBlendTime).
            let (type_blend, type_props) = self.unit_type_anim.entry(u.type_id).or_insert_with(|| match w.objects.units.get(u.type_id) {
                Some(o) => (o.real("blend"), o.str("Animprops").split(',').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty() && p != "_").collect()),
                None => (0.15, Vec::new()),
            });
            let blend = u.extra.blend_time.unwrap_or(*type_blend);
            view.inst.blend_ms = blend * 1000.0;
            // The unit's color and transparency (UnitUI red, green, blue;
            // SetUnitVertexColor).
            view.inst.tint = glam::Vec4::new(u.vertex_color[0] as f32, u.vertex_color[1] as f32, u.vertex_color[2] as f32, u.vertex_color[3] as f32) / 255.0;
            // Shadowmelded, it shows half see-through (measured: a night elf archer
            // melded at night lets 0.47 to 0.48 of the ground through in the original,
            // its stand pose varying; one made invisible by Apiv shows whole).
            if u.buffs.iter().any(|b| b.invisible && w.ability_code_str(b.ability) == codes::ability::SHADOW_MELD) {
                view.inst.tint.w *= 0.5;
            }
            // Within an area spell's target light, units take its color (Tip35).
            if let Some((_, _, _, c)) = light.filter(|l| (u.x - l.0).hypot(u.y - l.1) <= l.2 + u.collision) {
                let a = c[3];
                let t = view.inst.tint;
                view.inst.tint = glam::Vec4::new(t.x * (1.0 - a) + c[0] * a, t.y * (1.0 - a) + c[1] * a, t.z * (1.0 - a) + c[2] * a, t.w);
            }
            // A rooted ancient takes the alternate of each animation, its model's rooted
            // form (measured: the original shows a rooted Tree of Life in its "Stand
            // Alternate" canopy and an uprooted one hunched in "Stand"; its models are
            // built in "Birth Alternate"); the type's Animprops ("upgrade,first" for a
            // Keep on the Town Hall's model) and those scripts add qualify every animation.
            let mut anim = if w.rooted_ancient(h) && !u.anim.starts_with("morph") && !u.anim.contains("alternate") { format!("{} alternate", u.anim) } else { u.anim.clone() };
            for p in type_props.iter().chain(u.extra.anim_props.iter()) {
                if !p.is_empty() && p != "_" && !anim.split_whitespace().any(|w| w == p) {
                    anim.push(' ');
                    anim.push_str(&p);
                }
            }
            view.update(&anim, u.anim_serial, &u.extra.anim_queue, u.is_hero);
            // Structures under construction show their birth animation in step with progress.
            if let (Some(left), Some(seq)) = (u.constructing, view.inst.sequence.and_then(|s| view.inst.model.mdx.sequences.get(s))) {
                let len = (seq.end - seq.start) as f32;
                view.inst.frame = len * (1.0 - left / u.build_time.max(0.01)).clamp(0.0, 1.0);
            }
            // SetUnitLookAt: the bone faces the target unit, offset.
            view.inst.look_at = u.extra.look_at.as_ref().and_then(|(bone, t, off)| {
                let tu = w.unit(*t)?;
                let tz = stand_z(&self.terrain, w, tu) + tu.extra.shown_height.unwrap_or(tu.fly_height);
                Some((bone.clone(), Vec3::new(tu.x + off[0], tu.y + off[1], tz + off[2])))
            });
            let inst = &mut view.inst;
            inst.transform = Mat4::from_scale_rotation_translation(
                Vec3::splat(u.scale),
                Quat::from_rotation_z(facing.to_radians()),
                position,
            );
            inst.team = world_color(w, u.owner, u.color);
            // Enemy units show only where the local player sees; structures stay where
            // they have been explored.
            let state = w.fog_state(u.x, u.y, w.local_player);
            // (Asked again only after the game stepped: nothing it reads changes between.)
            let visible = match self.seen_cache.get(&h) {
                Some(&(at, v)) if at == w.game_ms => v,
                _ => {
                    let v = w.unit_visible_to(h, w.local_player);
                    self.seen_cache.insert(h, (w.game_ms, v));
                    v
                }
            };
            let seen = visible || u.is_building && state != w3_game::fog::FOG_MASKED;
            inst.visible = !u.hidden && seen;
        }
    }

    pub fn update(&mut self, dt: f32) {
        self.time += dt;
        self.frame_dt = dt;
        self.autosave();
        // The game menu pauses a single-player game; the game speed (slow, normal, fast:
        // 3/5, 4/5, and 5/5 of real time in the original) scales the game and its
        // animation.
        // FlashQuestDialogButton: QuestLogModified, and QuestChangedParticles on the
        // Quests button for [QuestIndicatorTimeout] (at least 2 seconds) unless the
        // quest log is open (FUN_6f36c9b0, FUN_6f3b0ce0).
        if let Some(g) = self.game.as_mut().filter(|g| g.world.quest_flash) {
            g.world.quest_flash = false;
            let timeout = g.world.misc.get_str("QuestIndicatorTimeout", "QuestIndicatorTimeout").and_then(|v| v.trim().parse().ok()).unwrap_or(10.0f32).max(2.0);
            if let Some(h) = self.hud.as_mut().filter(|h| h.quests.is_none()) {
                h.quest_indicator = Some(h.now + timeout);
            }
            self.ui_sound("QuestLogModified");
        }
        // A network game does not stop for one player's menus.
        // A script dialog pauses too (CScriptDialogMode::vf9 sends CNetCommandPause
        // outside network games), while the player is still in the game: the original
        // goes on under the victory dialog, shown once the player is removed.
        // A game played alone's game menu pauses it, as the original's sends Pause as the
        // menu opens and Resume as it closes (noted for its replay: `Game::note`), but
        // for one the game is quit through (read: its replays' last Pause unanswered); so
        // does a script dialog that stops it (CScriptDialogMode's vf9 sends Pause, its
        // vf10 Unpause; read: the original frozen under a test map's dialog and going on
        // after its button; provisional: a dialog after the player's victory, which the
        // original paused under, where the port goes on).
        let dialog_pauses = self.dialog_pauses();
        if self.net.is_none() && self.playback.is_none() && !self.ended {
            let open = self.hud.as_ref().is_some_and(|h| h.menu.is_some());
            let shown = self.hud.as_ref().is_some_and(|h| h.dialog.is_some()) && dialog_pauses;
            if let Some(g) = self.game.as_mut() {
                let player = g.world.local_player;
                for (on, noted) in [(open, &mut self.menu_noted), (shown, &mut self.dialog_noted)] {
                    if on != *noted {
                        *noted = on;
                        g.note(w3_game::replay::Command::Pause { player, on });
                        // The Pause in a turn of its own as the game stops (read: the
                        // original's at its dialog's showing, the Resume with the button's
                        // actions).
                        if on {
                            g.close_record();
                        }
                    }
                }
            }
        }
        // (A game quit takes no more steps.)
        let paused = self.net.is_none() && (self.ended || self.hud.as_ref().is_some_and(|h| h.menu.is_some() || h.quests.is_some() || h.log_view.is_some() || (h.dialog.is_some() && dialog_pauses)));
        let speed = self.game.as_ref().map_or(1.0, |g| [0.6, 0.8, 1.0][g.world.game_speed.clamp(0, 2) as usize]);
        // The script's pause (PauseGame) stops a game played alone; its players' commands
        // and the script's answers to them still go on.
        let script_paused = self.net.is_none() && self.game.as_ref().is_some_and(|g| g.world.script_paused);
        let gdt = if paused || script_paused { 0.0 } else { dt * speed };
        // The turns' time is real time, the speed in how far each of their ticks moves
        // the game (`Game::advance`, `DAT_6fce54dc`).
        let tdt = if paused || script_paused { 0.0 } else { dt };
        // The selection: script changes come to the interface, the player's go to the
        // game (with its selection events).
        if let Some(g) = self.game.as_mut() {
            let local = g.world.local_player;
            if g.world.selection_serial != self.selection_serial {
                self.selection_serial = g.world.selection_serial;
                self.selection = g.world.selection.get(&local).cloned().unwrap_or_default();
            } else {
                let sel = self.selection.clone();
                g.apply(w3_game::replay::Command::Select { player: local, units: sel });
            }
        }
        // A network game: the commands go out, and the host's frames play as they come.
        if let (Some(g), Some(s)) = (self.game.as_mut(), self.net.as_mut()) {
            let local = g.world.local_player;
            s.word = crate::net::leave_word(&g.world, s.over);
            let out = g.outbox.as_mut().map(std::mem::take).unwrap_or_default();
            // Chat lines, sent and come, show as the game's (`Request::Chat`).
            let mut said = s.send_commands(&g.world, local, out);
            said.extend(s.pump(tdt));
            for (player, text, to) in said {
                g.world.requests.push(w3_game::world::Request::Chat { player, text, to });
            }
            let mut errors = Vec::new();
            let frames = s.due(tdt);
            let first = s.played - frames.len() as u32;
            for (k, f) in frames.iter().enumerate() {
                // Each turn's keepalive is the original's, made after its actions and
                // before its time passes; the games are compared by it (a player out of
                // step is dropped).
                g.world.capture_render_motion = true;
                let before = Snapshot::capture(&g.world);
                let (outcomes, keepalive) = g.play_turn(f);
                self.presentation.turn(before, &g.world, f.dt);
                for (p, o) in outcomes {
                    if let (true, w3_game::replay::Outcome::Error(e)) = (p == local, o) {
                        errors.push(e);
                    }
                }
                s.check(first + k as u32 + 1, f.dt, keepalive as u64);
            }
            self.presentation.elapsed = s.owed;
            // A network game's saves, each computer's copy made at the save's moment in
            // its turn (`Game::after_keepalive`): kept in Save\\Multiplayer under the name
            // the action gave, as the original's.
            for save in std::mem::take(&mut g.saves) {
                let path = crate::data::multiplayer_save_dir().map(|d| d.join(&save.name));
                let res = match (path.as_ref(), save.file) {
                    (Some(path), Ok(w3z)) => path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(path, w3z)).map_err(|e| e.to_string()),
                    (None, _) => Err("no saved games' folder".into()),
                    (_, Err(e)) => Err(e),
                };
                if let Err(e) = res {
                    log::error!("saving {}: {e}", save.name);
                }
            }
            let lost = s.lost;
            // The host waits on players who fall behind; a player waits on a silent host.
            self.net_waiting = (s.lagging(), s.host_silent());
            for e in errors {
                self.error(e);
            }
            // Without the host the game is over.
            if lost {
                self.ended = true;
                self.final_score = self.score_data();
            }
        } else if let Some(g) = self.game.as_mut().filter(|_| !paused) {
            match self.playback.as_mut() {
                // A replay plays its frames as their time comes, at the panel's speed, with
                // the game's own player and fog.
                Some(p) => {
                    let panel = self.hud.as_mut().and_then(|h| h.replay.as_mut());
                    p.owed += panel.as_ref().map_or(tdt, |r| r.scaled(tdt));
                    if let Some(r) = panel.as_ref() {
                        r.enter(&mut g.world);
                    }
                    while let Some(f) = p.replay.frames.get(p.next) {
                        if f.dt > p.owed {
                            break;
                        }
                        p.owed -= f.dt;
                        // Its chat lines show as they came, before its turn.
                        for (pid, to, text) in &f.chat {
                            let player = p.replay.net.as_ref().and_then(|n| n.slots.iter().position(|s| s.pid == *pid)).map_or(pid.saturating_sub(1), |k| k as u8);
                            g.world.requests.push(w3_game::world::Request::Chat { player, text: text.clone(), to: *to as u8 });
                        }
                        g.play_frame(f);
                        p.next += 1;
                    }
                    if let Some(r) = panel {
                        r.leave(&mut g.world);
                    }
                    let elapsed: f32 = p.replay.frames[..p.next].iter().map(|f| f.dt).sum();
                    if let Some(h) = self.hud.as_mut() {
                        if let Some(r) = h.replay.as_ref() {
                            r.sync(&mut h.tree, elapsed);
                        }
                    }
                }
                // A game played alone steps in whole milliseconds, as its replay's turns
                // are (the original's are too: about 100 a turn, and 0 while paused).
                None => {
                    self.step_owed += tdt * 1000.0;
                    let ms = self.step_owed.floor();
                    if ms >= 1.0 || tdt == 0.0 {
                        self.step_owed -= ms;
                        if self.defer_tick {
                            // Stepped while the frame goes to the display (`run_deferred_tick`).
                            self.tick_due = Some(self.tick_due.unwrap_or(0.0) + ms / 1000.0);
                        } else {
                            let _z = crate::perf::zones::zone("tick");
                            g.tick(ms / 1000.0);
                        }
                    }
                }
            }
        }
        // A game played alone and paused by PauseGame: its sleeping threads still wake in
        // real time, as the original's do; its menus' pause stops them (measured).
        if let Some(g) = self.game.as_mut().filter(|_| self.net.is_none() && self.playback.is_none() && script_paused && !paused) {
            g.tick_paused(dt);
        }
        self.apply_requests();
        let now = self.time;
        if let Some(h) = self.hud.as_mut() {
            h.tick(now);
        }
        // Without audio, keep only the music requests for when it starts.
        if self.audio.is_none() {
            self.pending_audio.retain(|r| {
                use w3_game::world::Request as R;
                matches!(r, R::PlayMusic(_) | R::StopMusic(_) | R::PlayThematic(_) | R::EndThematic | R::ResumeMusic | R::MusicVolume(_))
            });
        }
        let z_doodads = crate::perf::zones::zone("anim doodads");
        for inst in &mut self.instances {
            inst.advance_lazily(gdt * 1000.0);
        }
        drop(z_doodads);
        let _z_anim = crate::perf::zones::zone("anim rest");
        for (h, v) in self.units.iter_mut() {
            let progress = self.game.as_ref().and_then(|g| g.world.unit(*h)).and_then(|u| u.constructing.map(|left| 1.0 - left / u.build_time.max(0.01)));
            // SetUnitTimeScale speeds or slows the unit's animation, and a walk plays at
            // the unit's speed over its UnitUI walk speed times its model scale: a
            // bigger model's stride covers more ground (measured under Wine against a
            // twin playing the same sequence at its own pace beside it: a Grunt, 270
            // over 240 at scale 1.1, steps its 0.667 s walk in 0.66 s, not 0.59 s; an
            // Albatross, 100 over 110 at 1.2, beats its wings every 1.04-1.10 s, not
            // 0.92 s).  (Provisional: the type's modelScale, not SetUnitScale's.)
            let scale = self.game.as_ref().and_then(|g| g.world.unit(*h).map(|u| (g, u))).map_or(1.0, |(g, u)| {
                let walk = if u.anim.starts_with("walk") {
                    let o = g.world.objects.units.get(u.type_id);
                    let base = o.map_or(0.0, |o| o.real("walk") * o.real("modelScale").max(0.01));
                    if base > 0.0 { g.world.current_move_speed(*h) / base } else { 1.0 }
                } else {
                    1.0
                };
                // A corpse's decay plays over the game's DecayTime (its flesh) and
                // BoneDecayTime (its bones), whatever the model's sequences last (a
                // footman's run 60 seconds each; the original shows its bones some 2
                // seconds after its death has played, as the sim keeps the body
                // DecayTime and BoneDecayTime).
                let decay = match v.anim.as_str() {
                    "decay flesh" => Some(g.world.misc_f32("DecayTime", 2.0)),
                    "decay bone" => Some(g.world.misc_f32("BoneDecayTime", 88.0)),
                    _ => None,
                };
                let decay = decay.filter(|&t| t > 0.0).and_then(|t| v.inst.sequence.and_then(|s| v.inst.model.mdx.sequences.get(s)).map(|s| (s.end - s.start) as f32 / (t * 1000.0)));
                decay.unwrap_or(u.time_scale * walk)
            });
            match progress {
                // A structure's birth plays along with its construction.
                Some(p) => {
                    if let Some(s) = v.inst.sequence.and_then(|s| v.inst.model.mdx.sequences.get(s)) {
                        v.inst.frame = (s.end - s.start) as f32 * p.clamp(0.0, 1.0);
                    }
                    v.inst.global_time += gdt * 1000.0;
                }
                None => v.inst.advance(gdt * 1000.0 * scale),
            }
        }
        for (h, (inst, _)) in self.dests.iter_mut() {
            let speed = self.dest_anims.get(h).map_or(1.0, |a| a.1);
            inst.advance_lazily(gdt * 1000.0 * speed);
        }
        for inst in self.items.values_mut() {
            inst.advance(gdt * 1000.0);
        }
        for v in self.effects.values_mut() {
            v.inst.advance(gdt * 1000.0);
        }
        for v in self.missiles.values_mut() {
            v.inst.advance(gdt * 1000.0);
        }
        // The interface's feedback models run in real time, as its pings and cursor do:
        // the confirmation goes once its Stand has played; a flag's birth gives way to
        // its stand.
        if let Some(c) = self.feedback.confirm.as_mut() {
            c.advance(dt * 1000.0);
            if c.finished || c.looped {
                c.visible = false;
            }
        }
        let flags = self.feedback.waypoints.iter_mut().map(|(_, i)| i).chain(self.feedback.rallies.iter_mut().map(|(_, _, i)| i));
        for inst in flags {
            inst.advance(dt * 1000.0);
            let birth = inst.sequence.and_then(|s| inst.model.mdx.sequences.get(s)).is_some_and(|s| s.name.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("birth")));
            if birth && (inst.finished || inst.looped) {
                inst.play("stand");
            }
            inst.looped = false;
        }
        self.weather.advance(gdt * 1000.0);
        for fx in self.autocast_fx.values_mut() {
            fx.advance(gdt * 1000.0);
        }
        if let Some(fx) = self.quest_fx.as_mut() {
            fx.advance(dt * 1000.0);
        }
        if let Some(c) = self.cursor_model.as_mut() {
            c.advance(dt * 1000.0);
        }
        for p in self.pings.iter_mut() {
            if let Some(fx) = p.4.as_mut() {
                fx.advance(dt * 1000.0);
            }
        }
        if let Some((_, v)) = self.portrait.as_mut() {
            v.inst.advance(gdt * 1000.0);
        }
        if let Some((_, v)) = self.cine_portrait.as_mut() {
            v.inst.advance(gdt * 1000.0);
        }
        drop(_z_anim);
        self.update_tddash(dt);
        self.sync_camera();
    }

    /// Starts Mafarazzo TD's dashboard on the first update of a game of it this computer
    /// hosts or plays alone (not a replay: its host already had one), telling the player
    /// where to find it; then keeps it current.  A hosted game takes over the server its
    /// lobby opened, the pages open on it following the game.
    fn update_tddash(&mut self, dt: f32) {
        let Some(g) = self.game.as_ref() else { return };
        if !std::mem::replace(&mut self.tddash_checked, true) {
            let host = self.net.as_ref().map_or(true, |n| matches!(n.role.link, crate::net::Link::Host(_)));
            if host && self.playback.is_none() && crate::tddash::is_mafarazzo(g) {
                match crate::tddash::Dashboard::start(g, crate::tddash::DEFAULT_PORT) {
                    Ok(d) => {
                        log::info!("Mafarazzo TD dashboard at {}", d.url);
                        if let Some(h) = self.hud.as_mut() {
                            h.unit_message(&format!("|cffffcc00Level dashboard:|r {}", d.url), 0.0, 0.0, 20.0);
                        }
                        self.tddash = Some(d);
                    }
                    Err(e) => log::warn!("Mafarazzo TD dashboard: port {}: {e}", crate::tddash::DEFAULT_PORT),
                }
            }
            // A lobby's dashboard this game did not take over stops.
            crate::tddash::close_lobby();
        }
        if let Some(d) = self.tddash.as_mut() {
            d.update(g, dt);
        }
    }

    /// The render camera from the game's: target, distance, angles, field of view, far
    /// plane, and height offset.
    pub fn sync_camera(&mut self) {
        use w3_game::camera::*;
        if let Some(g) = self.game.as_ref() {
            let c = &g.world.camera;
            self.camera.target.x = c.x;
            self.camera.target.y = c.y;
            self.camera.distance = c.fields[FIELD_TARGET_DISTANCE];
            self.camera.far = c.fields[FIELD_FAR_Z];
            self.camera.angle_of_attack = c.fields[FIELD_ANGLE_OF_ATTACK];
            self.camera.fov = c.fields[FIELD_FIELD_OF_VIEW];
            self.camera.roll = c.fields[FIELD_ROLL];
            self.camera.rotation = c.fields[FIELD_ROTATION];
            self.camera.target.z = self.camera_ground(c.x, c.y) + c.fields[FIELD_ZOFFSET];
            // A cinematic camera model's first camera, over its first sequence (holding
            // its last frame), places the eye and target in map coordinates.
            if let Some((path, start)) = c.cinematic.clone() {
                if self.cine_camera.as_ref().map(|c| &c.0) != Some(&path) {
                    self.cine_camera = Some((path.clone(), Self::load_dnc(&g.world.chain, &path)));
                }
                let now = g.world.time;
                if let Some(m) = self.cine_camera.as_ref().and_then(|c| c.1.as_ref()) {
                    if let Some(cam) = m.cameras.first() {
                        let (s0, s1) = m.sequences.first().map_or((0, 0), |s| (s.start, s.end));
                        let frame = (s0 as f32 + (now - start).max(0.0) * 1000.0).min(s1 as f32) as u32;
                        let time = w3_render::anim::Time { frame, seq_start: s0, seq_end: s1, global: (now * 1000.0) as u32 };
                        let track = |tag: &[u8; 4]| cam.tracks.vec3s.iter().find(|(t, _)| t == tag).map(|(_, tr)| tr);
                        let pos = Vec3::from_array(cam.position) + Vec3::from_array(w3_render::anim::sample(track(b"KCTR"), &time, &m.global_sequences, [0.0; 3]));
                        let target = Vec3::from_array(cam.target) + Vec3::from_array(w3_render::anim::sample(track(b"KTTR"), &time, &m.global_sequences, [0.0; 3]));
                        let roll = cam.tracks.f32s.iter().find(|(t, _)| t == b"KCRL").map_or(0.0, |(_, tr)| w3_render::anim::sample(Some(tr), &time, &m.global_sequences, 0.0));
                        let d = target - pos;
                        let len = d.length().max(1.0);
                        self.camera.target = target;
                        self.camera.distance = len;
                        self.camera.angle_of_attack = (d.z / len).asin().to_degrees();
                        self.camera.rotation = d.y.atan2(d.x).to_degrees();
                        self.camera.roll = roll.to_degrees();
                        self.camera.fov = cam.fov.to_degrees();
                        self.camera.far = cam.far_clip.max(self.camera.far);
                        self.camera.eye_offset = Vec3::ZERO;
                        return;
                    }
                }
            }
            // Camera noise shakes the target and the eye.
            let t = noise_offset(c.target_noise, self.time);
            self.camera.target += Vec3::from_array(t);
            self.camera.eye_offset = Vec3::from_array(noise_offset(c.source_noise, self.time + 17.0));
            // The smoothing factor eases the target toward where it should be.
            let wanted = self.camera.target;
            if let Some(last) = self.smoothed_target {
                let fps = if self.frame_dt > 0.0 { 1.0 / self.frame_dt } else { 0.0 };
                let share = smoothing_share(c.smoothing, (wanted - last).length(), fps);
                self.camera.target = last + (wanted - last) * share;
            }
            self.smoothed_target = Some(self.camera.target);
        } else {
            self.camera.target.z = self.camera_ground(self.camera.target.x, self.camera.target.y);
        }
    }

    /// SetDoodadAnimation(Rect): the doodads of a type within the area (or only the
    /// nearest) play the animation, a random variant of it when asked.
    fn doodad_animation(&mut self, id: [u8; 4], area: &w3_game::world::DoodadArea, anim: &str, random: bool) {
        use w3_game::world::DoodadArea as A;
        let pos = |inst: &ModelInstance| (inst.transform.w_axis.x, inst.transform.w_axis.y);
        let mut hits: Vec<(usize, f32)> = self
            .instances
            .iter()
            .enumerate()
            .filter(|(k, _)| self.doodad_ids.get(*k) == Some(&id))
            .filter_map(|(k, inst)| {
                let (x, y) = pos(inst);
                match *area {
                    A::Circle { x: cx, y: cy, radius, .. } => {
                        let d = (x - cx).hypot(y - cy);
                        (d <= radius).then_some((k, d))
                    }
                    A::Rect { min_x, min_y, max_x, max_y } => (x >= min_x && x <= max_x && y >= min_y && y <= max_y).then_some((k, 0.0)),
                }
            })
            .collect();
        if matches!(area, A::Circle { nearest: true, .. }) {
            hits.sort_by(|a, b| a.1.total_cmp(&b.1));
            hits.truncate(1);
        }
        for (k, _) in hits {
            let inst = &mut self.instances[k];
            let seqs = w3_render::anim::sequences_named(&inst.model.mdx, anim);
            let s = if random && !seqs.is_empty() { seqs.get((self.time * 1000.0) as usize % seqs.len()).copied() } else { seqs.first().copied().or_else(|| w3_render::anim::find_sequence(&inst.model.mdx, anim)) };
            if s.is_some() {
                inst.set_sequence(s);
            }
        }
    }

    /// Brings the interface up to date with the game (done each frame before drawing).
    /// Whether a script dialog pauses a game played alone: only while the local player
    /// is still in it.
    fn dialog_pauses(&self) -> bool {
        self.game.as_ref().is_some_and(|g| g.world.players.get(g.world.local_player as usize).is_some_and(|p| p.slot_state != w3_game::types::slot_state::LEFT))
    }

    pub fn sync_hud(&mut self, db: &w3_ui::FrameDb, aspect: f32) {
        // Text is measured as it will be drawn on a screen of this shape, as high as the
        // window last drawn (text is set in whole pixels).
        let height = if self.screen.1 > 0 { self.screen.1 } else { 1000 };
        db.set_screen(self.hud.as_ref().map_or(w3_ui::UI_WIDTH, |h| h.tree.width), ((aspect * height as f32).round().max(1.0) as u32, height));
        // A menu key or a load request waits for the menu it opened.
        if self.hud.as_ref().is_some_and(|h| h.menu.is_some()) {
            if std::mem::take(&mut self.load_dialog_requested) {
                self.menu_button("LoadGameButton");
            }
            if let Some(b) = self.menu_shortcut.take() {
                self.menu_button(b);
            }
        }
        let recipient = self.chat_recipient();
        let tooltips = self.options.tooltips;
        let targeting = self.targeting.is_some();
        let (Some(hud), Some(g)) = (self.hud.as_mut(), self.game.as_ref()) else { return };
        hud.tooltips = tooltips;
        hud.set_targeting(targeting);
        hud.update(db, &g.world);
        hud.sync_dialog(db, &g.world, g.world.local_player, aspect);
        if std::mem::take(&mut self.chat_dialog_requested) {
            hud.chat_dialog = crate::chatdialog::ChatDialog::open(db, aspect, &g.world, &hud.chat_history, recipient);
        }
        if std::mem::take(&mut self.alliance_requested) {
            hud.alliance = crate::alliance::AllianceDialog::new(db, &g.world, aspect);
        }
        // The waiting dialogs of a network game.
        let (lagging, silent) = &self.net_waiting;
        if self.net.is_none() {
        } else if !lagging.is_empty() {
            if hud.net_dialog.as_ref().is_none_or(|d| d.players() != *lagging) {
                let players: Vec<(u8, String, i32)> = lagging.iter().map(|&p| (p, g.world.player_name(p), g.world.players[p as usize].color)).collect();
                hud.net_dialog = crate::netdialog::NetDialog::suspend(db, aspect, &players);
            }
        } else if *silent {
            if hud.net_dialog.is_none() {
                hud.net_dialog = crate::netdialog::NetDialog::unresponsive(db, aspect);
            }
        } else {
            hud.net_dialog = None;
        }
        if std::mem::take(&mut self.menu_requested) && hud.menu.is_none() {
            hud.quests = None;
            hud.log_view = None;
            hud.open_menu(db, aspect);
        }
        Self::update_quests(&mut self.quests_requested, &mut self.log_requested, hud, db, &g.world, &self.info, aspect);
        hud.sync_save_panel(db);
        if let Some(m) = hud.menu.as_mut() {
            // A page of the options opened shows the options (`update_menu`'s, which the
            // frame does not run).
            if std::mem::take(&mut self.options_fill) {
                let c = crate::options::panel::Context {
                    speed: g.world.game_speed.clamp(0, 2) as usize,
                    difficulty: self.campaign.then_some(g.world.difficulty),
                    resolution: self.screen,
                };
                crate::options::panel::fill(m, db, &self.options, &c);
            }
            if self.options_page == "GameplayPanel" {
                let speed = m.value("GameSpeedSlider").round() as usize;
                m.set_text("GameSpeedValue", &crate::options::panel::speed_name(db, speed));
            }
            // Network games cannot be restarted, saved, or loaded here.
            let net = g.world.network;
            m.set_enabled("RestartButton", !g.world.restart_disabled && !net);
            m.set_enabled("SaveGameButton", true);
            m.set_enabled("LoadGameButton", !net);
            // A network game pauses from here; a paused one resumes.
            m.set_visible("PauseButton", net);
            if net {
                m.set_text("PauseButtonText", &db.string(if g.world.net_paused.is_some() { "KEY_RESUME_GAME" } else { "KEY_PAUSE_GAME" }));
            }
        }
        // The lead is the first of its subgroup as the panel shows it, the unit the
        // portrait, card, and inventory show (1.27: a script's selection of footmen
        // added first shows the footman first in the panel, not the first added).
        if let Some(&lead) = self.selection.first() {
            if let Some(sg) = hud.order_group(&g.world, &self.selection).iter().find(|sg| sg.contains(&lead)) {
                if sg[0] != lead {
                    let mut ordered: Vec<u32> = sg.iter().copied().filter(|h| self.selection.contains(h)).collect();
                    ordered.extend(self.selection.iter().copied().filter(|h| !sg.contains(h)));
                    self.selection = ordered;
                }
            }
        }
        hud.show_unit(db, &g.world, self.selection.first().copied());
        // A chosen destructable's name (CInfoPanelDestructableDetail), or an item's name
        // and Description (CInfoPanelItemDetail::vf27).
        let chosen = self.selected_widget.filter(|_| self.selection.is_empty()).map(|h| g.world.handles.get(h));
        let dest_name = match chosen {
            Some(Some(w3_game::types::Obj::Destructable(d))) => g.world.objects.destructables.get(d.type_id).map(|o| g.world.localized(&o.str("Name"))),
            _ => None,
        };
        let item = match chosen {
            Some(Some(w3_game::types::Obj::Item(it))) => g.world.objects.items.get(it.type_id).map(|o| (g.world.localized(&o.str("Name")), g.world.localized(&o.str("Description")))),
            _ => None,
        };
        hud.show_destructable(dest_name.as_deref());
        hud.show_item(item.as_ref().map(|(n, d)| (n.as_str(), d.as_str())));
        let w = &g.world;
        let page = hud.page;
        let aiming = self.targeting.is_some() || self.placing.is_some() || self.item_target.is_some();
        hud.card = match self.selection.first() {
            Some(_) if aiming => self.commands.aiming_card(db),
            Some(&h) => card_of(&self.commands, db, w, h, page),
            None => Vec::new(),
        };
        hud.show_group(&g.world, &self.selection);
        hud.sync_cinematic(db, &g.world, aspect);
        hud.sync_heroes(db, &g.world);
        hud.sync_idle_workers(&g.world);
        crate::boards::sync(&mut hud.boards, db, &g.world, &self.team_rgb, aspect, hud.team_board_minimized);
    }

    /// Opens a requested quest log and shows a changed choice in it.
    fn update_quests(requested: &mut bool, log: &mut bool, hud: &mut crate::hud::Hud, db: &w3_ui::FrameDb, world: &w3_game::world::World, info: &MapInfo, aspect: f32) {
        if std::mem::take(log) && hud.menu.is_none() {
            hud.quests = None;
            hud.log_view = crate::msglog::LogView::open(db, aspect, &hud.log);
        }
        if std::mem::take(requested) && hud.menu.is_none() {
            hud.log_view = None;
            hud.quest_indicator = None;
            hud.quests = crate::quests::QuestView::open(db, aspect, world, (&info.loading_title, &info.loading_subtitle));
        }
        if let Some(q) = hud.quests.as_mut().filter(|q| q.dirty) {
            q.dirty = false;
            q.sync(db, world);
        }
    }

    /// Opens a requested game menu and updates its save panel (done each frame).
    pub fn update_menu(&mut self, db: &w3_ui::FrameDb, aspect: f32) {
        let Some(hud) = self.hud.as_mut() else { return };
        if let Some(g) = self.game.as_ref() {
            Self::update_quests(&mut self.quests_requested, &mut self.log_requested, hud, db, &g.world, &self.info, aspect);
        }
        if std::mem::take(&mut self.menu_requested) && hud.menu.is_none() {
            hud.open_menu(db, aspect);
        }
        if std::mem::take(&mut self.load_dialog_requested) && hud.menu.is_some() {
            self.menu_button("LoadGameButton");
        }
        let Some(hud) = self.hud.as_mut() else { return };
        hud.sync_save_panel(db);
        let Some(m) = hud.menu.as_mut() else { return };
        if std::mem::take(&mut self.options_fill) {
            let g = self.game.as_ref();
            let c = crate::options::panel::Context {
                speed: g.map_or(2, |g| g.world.game_speed.clamp(0, 2) as usize),
                difficulty: g.filter(|_| self.campaign).map(|g| g.world.difficulty),
                resolution: self.screen,
            };
            crate::options::panel::fill(m, db, &self.options, &c);
        }
        // The game speed's name follows its slider.
        if self.options_page == "GameplayPanel" {
            let speed = m.value("GameSpeedSlider").round() as usize;
            m.set_text("GameSpeedValue", &crate::options::panel::speed_name(db, speed));
        }
    }

    /// The selected unit's command card, as the interface would show it.
    pub fn card_now(&self, db: &w3_ui::FrameDb) -> Vec<crate::card::Button> {
        let (Some(g), Some(&h)) = (self.game.as_ref(), self.selection.first()) else { return Vec::new() };
        if self.targeting.is_some() || self.placing.is_some() || self.item_target.is_some() {
            return self.commands.aiming_card(db);
        }
        let page = self.hud.as_ref().map_or(crate::card::Page::Main, |h| h.page);
        card_of(&self.commands, db, &g.world, h, page)
    }

    /// The game as a saved game in the original's format (`.w3z`, its recorded-game
    /// container with the header the original's 1.27 writes; provisional, a Reign of
    /// Chaos game's product, as its replays'), the triggers hearing the save first
    /// (EVENT_GAME_SAVE; `Game::save_files`).
    pub fn save_files(&mut self) -> anyhow::Result<Vec<u8>> {
        let g = self.game.as_mut().context("no game")?;
        g.game_event(w3_game::event_ids::EVENT_GAME_SAVE);
        g.save_files()
    }

    /// The ground height the camera looks at: the terrain 500 units around the target
    /// on a 3 by 3 grid, weighted 2 at the corners and center and 3 at the edges.
    fn camera_ground(&self, x: f32, y: f32) -> f32 {
        let (mut sum, mut total) = (0.0, 0.0);
        for k in 0..9 {
            let (dx, dy) = ((1 - k / 3) as f32 * 500.0, (1 - k % 3) as f32 * 500.0);
            let w = if k % 2 == 1 { 3.0 } else { 2.0 };
            sum += w * self.terrain.height_at(x + dx, y + dy);
            total += w;
        }
        sum / total
    }

    /// Scrolling the view (keys and screen edges).
    pub fn scroll(&mut self, dx: f32, dy: f32) {
        if !self.user_control() {
            return;
        }
        if let Some(g) = self.game.as_mut() {
            let (x, y) = (g.world.camera.x + dx, g.world.camera.y + dy);
            let (x, y) = g.world.clamp_to_camera_bounds(x, y);
            g.world.camera.pan_to(x, y, 0.0);
        } else {
            self.camera.target.x += dx;
            self.camera.target.y += dy;
        }
    }

    /// The game camera at its zoom level and rotation (FUN_6f35ea80): each level's
    /// distance and angle of attack, the rotation for the level and state, a 70 degree
    /// field of view, and far Z 5000, over `secs`.
    fn apply_camera_level(&mut self, secs: f32) {
        const DISTANCE: [f32; 6] = [1650.0, 1600.0, 1500.0, 1400.0, 1275.0, 1200.0];
        const AOA: [f32; 6] = [304.0, 311.0, 318.0, 325.0, 332.0, 335.0];
        const ROTATION: [f32; 3] = [90.0, 20.0, 160.0];
        let (z, r) = (self.zoom_level.min(5), self.rotation_state.min(2));
        if let Some(g) = self.game.as_mut() {
            use w3_game::camera::*;
            let c = &mut g.world.camera;
            c.set_field(FIELD_TARGET_DISTANCE, DISTANCE[z], secs);
            c.set_field(FIELD_FAR_Z, 5000.0, secs);
            c.set_field(FIELD_ANGLE_OF_ATTACK, AOA[z], secs);
            c.set_field(FIELD_FIELD_OF_VIEW, 70.0, secs);
            c.set_field(FIELD_ROLL, 0.0, secs);
            c.set_field(FIELD_ROTATION, ROTATION[r], secs);
            c.set_field(FIELD_ZOFFSET, 0.0, secs);
        }
    }

    /// Whether the camera's wheel and keys work (CCameraWar3 vf3): the player has
    /// control, and no pan is under way (FUN_6f360e20: the camera's pan, which
    /// PanCameraToTimed and CameraSetupApply's pans start).  Zooming and turning also
    /// wait while a cinematic camera model plays (SetCinematicCamera: the camera's +0x5c).
    fn camera_input(&self, zoom_or_turn: bool) -> bool {
        self.user_control() && self.game.as_ref().is_none_or(|g| !g.world.camera.panning() && !(zoom_or_turn && g.world.camera.cinematic.is_some()))
    }

    /// Page Up, Page Down, and the wheel: a zoom level nearer or farther, over a second
    /// (FUN_6f361330).
    pub fn zoom_step(&mut self, nearer: bool) {
        if !self.camera_input(true) {
            return;
        }
        let level = if nearer { (self.zoom_level + 1).min(5) } else { self.zoom_level.saturating_sub(1) };
        if level != self.zoom_level {
            self.zoom_level = level;
            self.apply_camera_level(1.0);
        }
    }

    /// Insert and Delete: while held the camera turns to the second or third rotation,
    /// and back when let go, over half a second (FUN_6f361370).
    pub fn rotate_key(&mut self, state: usize, down: bool) {
        if !self.camera_input(true) {
            return;
        }
        let next = match (down, self.rotation_state) {
            (true, 0) => state,
            (false, s) if s == state => 0,
            _ => return,
        };
        self.rotation_state = next;
        self.apply_camera_level(0.5);
    }

    /// Backspace: to the local player's town halls in turn, the largest first; after a
    /// second's pause it starts again from the first (FUN_6f3613b0).
    pub fn town_hall_key(&mut self) {
        if !self.camera_input(false) {
            return;
        }
        let Some(g) = self.game.as_ref() else { return };
        let w = &g.world;
        let me = w.local_player;
        let mut halls: Vec<(f32, u32)> = w.unit_order.iter().filter_map(|&h| w.unit(h).filter(|u| u.owner == me && !u.dead && !u.hidden && w.is_town_hall(u)).map(|u| (u.max_life, h))).collect();
        halls.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        if halls.is_empty() {
            return;
        }
        let now = self.time;
        let k = match self.hall_cursor {
            Some((last, at)) if now < at + 1.0 => halls.iter().position(|&(_, h)| h == last).map_or(0, |i| (i + 1) % halls.len()),
            _ => 0,
        };
        let h = halls[k].1;
        let at = w.unit(h).map(|u| (u.x, u.y));
        self.hall_cursor = Some((h, now));
        if let (Some((x, y)), Some(g)) = (at, self.game.as_mut()) {
            let (x, y) = g.world.clamp_to_camera_bounds(x, y);
            g.world.camera.pan_to(x, y, 0.0);
        }
        self.sync_camera();
    }

    /// Uses the item in an inventory slot of the selected unit, as a click on it does;
    /// the number pad's 7, 8, 4, 5, 1, and 2 are the slots too (Tip50).
    pub fn use_inventory_slot(&mut self, slot: usize) {
        if let (Some(&u), Some(g)) = (self.selection.first(), self.game.as_mut()) {
            if w3_game::natives::players::controls(&g.world, g.world.local_player, u) && g.world.unit(u).is_some_and(|un| un.inventory.get(slot).is_some_and(|&i| i != 0)) {
                // A spell book opens its page (its base order, spellbook).
                let item = g.world.unit(u).map_or(0, |un| un.inventory[slot]);
                let book = g.world.item(item).map(|i| g.world.item_abilities(i.type_id)).unwrap_or_default().into_iter().find(|&a| g.world.ability_code_str(a) == codes::ability::SPELL_BOOK);
                if let Some(book) = book {
                    if let Some(h) = self.hud.as_mut() {
                        h.page = crate::card::Page::Book(book);
                    }
                    return;
                }
                // An item used on a unit or a point waits for the click on it.
                if g.world.item_targeting(u, slot) == w3_game::ability::Targeting::None {
                    selected_command(g, &self.selection, w3_game::replay::Command::UseItem { unit: u, slot });
                } else {
                    self.item_target = Some((u, slot));
                }
            }
        }
    }

    /// Runs the step `update` left owed (`defer_tick`) on the step thread while `beside`
    /// runs on this one, and waits for both (`run_deferred_tick(|| ())` just takes it).
    pub fn run_deferred_tick<R>(&mut self, beside: impl FnOnce() -> R) -> R {
        self.with_step_beside(|_| beside())
    }

    /// Runs the owed step on the step thread while `beside` runs here with the scene, the
    /// game taken out of it meanwhile: what runs beside must not read it (the drawing's
    /// second half, `render_encode`, reads none).
    pub fn with_step_beside<R>(&mut self, beside: impl FnOnce(&mut Scene) -> R) -> R {
        let Some(dt) = self.tick_due.take() else { return beside(self) };
        let Some(mut game) = self.game.take() else { return beside(self) };
        let worker = self.step_worker.take().unwrap_or_else(crate::stepthread::StepThread::new);
        // SAFETY: the game's shared pointers (the script machine's Rc's) are all its own,
        // and nothing else touches it until `wait` below (the guard waits on unwinding too):
        // it is out of the scene meanwhile.
        let running = unsafe { worker.start(&mut game, dt) };
        let r = beside(self);
        running.wait();
        self.game = Some(game);
        self.step_worker = Some(worker);
        r
    }

    /// The ground under a screen point on the flat plane through the camera's target (the
    /// touch camera's grip: it does not jump over hills under a moving finger).
    fn plane_at(&self, sx: f32, sy: f32, size: (u32, u32)) -> Option<Vec3> {
        let aspect = size.0 as f32 / size.1.max(1) as f32;
        let (nx, ny) = (sx / size.0 as f32 * 2.0 - 1.0, 1.0 - sy / size.1 as f32 * 2.0);
        let (o, d) = self.camera.ray(aspect, nx, ny);
        (d.z < -1e-3).then(|| {
            let t = (self.camera.target.z - o.z) / d.z;
            o + d * t
        })
    }

    /// Two fingers came down (or one of two lifted): the ground under each is held, and
    /// `touch_drag` keeps it under its finger.
    pub fn touch_grab(&mut self, points: &[(f32, f32)], size: (u32, u32)) {
        self.touch_grip = None;
        if !self.camera_input(true) || points.is_empty() {
            return;
        }
        let ground: Vec<Vec3> = points.iter().filter_map(|&(x, y)| self.plane_at(x, y, size)).collect();
        if ground.len() != points.len() {
            return;
        }
        let spread = if points.len() > 1 { ((points[0].0 - points[1].0).hypot(points[0].1 - points[1].1)).max(1.0) } else { 0.0 };
        self.touch_grip = Some((ground, spread, self.camera.distance));
    }

    /// The fingers moved: the camera moves (and, with two, zooms) so the ground each held
    /// is under it again, its midpoint exactly; the distance follows the fingers' spread.
    pub fn touch_drag(&mut self, points: &[(f32, f32)], size: (u32, u32)) {
        let Some((ground, spread0, dist0)) = self.touch_grip.clone() else { return };
        if ground.len() != points.len() || !self.camera_input(true) {
            return;
        }
        // A camera the script holds (following a unit, or set again and again as
        // MiniRPG's difficulty dial and hero ring do) stays where the script puts it.
        if self.game.as_ref().is_some_and(|g| g.world.camera.follow.is_some() || g.world.time - g.world.camera.scripted_at < 0.5) {
            return;
        }
        use w3_game::camera::*;
        let n = points.len() as f32;
        let mid = points.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0 / n, a.1 + p.1 / n));
        let want = ground.iter().fold(Vec3::ZERO, |a, g| a + *g / n);
        if points.len() > 1 {
            let spread = (points[0].0 - points[1].0).hypot(points[0].1 - points[1].1).max(1.0);
            let d = (dist0 * spread0 / spread).clamp(TOUCH_ZOOM.0, TOUCH_ZOOM.1);
            if let Some(g) = self.game.as_mut() {
                g.world.camera.set_field(FIELD_TARGET_DISTANCE, d, 0.0);
                g.world.camera.set_field(FIELD_FAR_Z, (d + 3500.0).max(5000.0), 0.0);
            }
        }
        // A few steps: move the target by what the midpoint's ground is off by.
        for _ in 0..3 {
            self.smoothed_target = None;
            self.sync_camera();
            let Some(at) = self.plane_at(mid.0, mid.1, size) else { break };
            let off = want - at;
            if off.x.abs() + off.y.abs() < 0.5 {
                break;
            }
            if let Some(g) = self.game.as_mut() {
                // Past the camera bounds by a little, so the fingers keep their ground
                // a while longer at the map's edge: a third of the camera's distance.
                let margin = g.world.camera.fields[FIELD_TARGET_DISTANCE] / 3.0;
                let (x, y) = g.world.clamp_to_camera_bounds_by(g.world.camera.x + off.x, g.world.camera.y + off.y, margin);
                g.world.camera.pan_to(x, y, 0.0);
            } else {
                self.camera.target.x += off.x;
                self.camera.target.y += off.y;
            }
        }
        self.smoothed_target = None;
        self.sync_camera();
    }

    pub fn touch_release(&mut self) {
        self.touch_grip = None;
    }

    /// The camera back to the game's own: the first zoom level, not turned.
    pub fn reset_camera(&mut self) {
        if !self.camera_input(true) {
            return;
        }
        self.zoom_level = 0;
        self.rotation_state = 0;
        self.apply_camera_level(0.4);
    }

    /// Whether a tap on the world at this point orders the selection (as a right click)
    /// rather than selects (a left click): nothing is being aimed or placed, no dialog
    /// is open, the point is over the world, and the local player controls a unit of the
    /// selection that is not a structure.
    pub fn tap_orders(&self, sx: f32, sy: f32, size: (u32, u32)) -> bool {
        let aiming = self.targeting.is_some() || self.placing.is_some() || self.item_target.is_some() || self.held_item.is_some();
        if aiming || self.over_console(sx, sy, size) || !self.user_control() {
            return false;
        }
        let (ux, uy) = self.to_ui(sx, sy, size);
        if self.touch_target_at(ux, uy).is_some() {
            return false;
        }
        if self.over_world_button(sx, sy, size) {
            return false;
        }
        if self.hud.as_ref().is_some_and(|h| h.menu.is_some() || h.dialog.is_some() || h.chat_dialog.is_some() || h.alliance.is_some() || h.quests.is_some() || h.log_view.is_some()) {
            return false;
        }
        let Some(g) = self.game.as_ref() else { return false };
        let w = &g.world;
        self.selection.iter().any(|&h| {
            w3_game::natives::players::controls(w, w.local_player, h) && w.unit(h).is_some_and(|u| !u.dead && w.objects.units.get(u.type_id).is_none_or(|o| !o.bool("isbldg")))
        })
    }

    /// Where an ordering tap aims: the point when it is on a unit, an item, or a
    /// destructable; else the nearest such within 6% of the screen's height, so a finger
    /// a little off its target still takes it.
    pub fn snap_tap(&self, sx: f32, sy: f32, size: (u32, u32)) -> (f32, f32) {
        self.snap_tap_to(sx, sy, size, false)
    }

    /// `snap_tap` for a selecting tap: only to a unit, and the point itself when it is
    /// on anything.
    pub fn snap_tap_unit(&self, sx: f32, sy: f32, size: (u32, u32)) -> (f32, f32) {
        if self.pick_item(sx, sy, size).is_some() || self.pick_order_destructable(sx, sy, size).is_some() {
            return (sx, sy);
        }
        self.snap_tap_to(sx, sy, size, true)
    }

    fn snap_tap_to(&self, sx: f32, sy: f32, size: (u32, u32), units: bool) -> (f32, f32) {
        let hit = |x: f32, y: f32| self.pick_unit(x, y, size).is_some() || (!units && (self.pick_item(x, y, size).is_some() || self.pick_order_destructable(x, y, size).is_some()));
        if hit(sx, sy) {
            return (sx, sy);
        }
        let reach = size.1 as f32 * 0.06;
        for ring in [0.35, 0.7, 1.0] {
            for k in 0..12 {
                let a = k as f32 * std::f32::consts::TAU / 12.0;
                let (x, y) = (sx + a.cos() * reach * ring, sy + a.sin() * reach * ring);
                if hit(x, y) && !self.over_console(x, y, size) {
                    return (x, y);
                }
            }
        }
        (sx, sy)
    }

    /// What a finger at this interface point presses in touch mode: a touch button, or an
    /// upper button by its bigger target (nothing while a window is open or the game is
    /// not the player's to control).
    pub fn touch_target_at(&self, ux: f32, uy: f32) -> Option<TouchTarget> {
        if !crate::touch::cursor_hidden() {
            return None;
        }
        let h = self.hud.as_ref()?;
        if h.cinematic || h.menu.is_some() || h.dialog.is_some() || h.chat_dialog.is_some() || h.alliance.is_some() || h.quests.is_some() || h.log_view.is_some() {
            return None;
        }
        let root = h.tree.frames[0].rect.unwrap_or_default();
        if self.user_control() {
            if let Some((b, _)) = crate::touch::button_rects(h.tree.width, root).into_iter().find(|(_, r)| r.contains(ux, uy)) {
                return Some(TouchTarget::Button(b));
            }
        }
        ["UpperButtonBarMenuButton", "UpperButtonBarAlliesButton", "UpperButtonBarQuestsButton", "UpperButtonBarChatButton"].into_iter().find_map(|name| {
            let i = h.tree.get(name)?;
            let f = &h.tree.frames[i];
            (f.enabled && h.tree.is_visible(i) && crate::touch::upper_target(f.rect?).contains(ux, uy)).then(|| TouchTarget::Upper(name.to_string()))
        })
    }

    /// Whether an order is armed (a targeted ability, an item's use, a placement): the next
    /// tap is its aim.
    pub fn aiming(&self) -> bool {
        self.targeting.is_some() || self.placing.is_some() || self.item_target.is_some() || self.held_item.is_some()
    }

    /// The selection's attack-move: the next left click is its aim (as A then a click).
    pub fn arm_attack_move(&mut self) {
        self.targeting = Some(w3_game::natives::basic::order_id("attack"));
    }

    /// Drops the selection (the touch console's Deselect button).
    pub fn deselect(&mut self) {
        // (The game takes the empty selection with the next step's Select.)
        self.selection.clear();
        self.selected_widget = None;
    }

    /// Zooming with the wheel: one message's `amount` notches (its delta over 120).
    pub fn zoom(&mut self, amount: f32) {
        // Over the game menu, the message log, or the chat dialog, the wheel scrolls the
        // text area under the pointer a line at a time.
        if let Some(h) = self.hud.as_mut() {
            let (px, py) = h.pointer;
            let notches = if amount > 0.0 { 1 } else if amount < 0.0 { -1 } else { 0 };
            if let Some(m) = h.menu.as_mut() {
                m.wheel_text_area(px, py, notches);
                return;
            }
            if h.log_view.as_mut().is_some_and(|l| l.wheel(px, py, notches)) || h.chat_dialog.as_mut().is_some_and(|d| d.wheel(px, py, notches)) {
                return;
            }
        }
        // Each wheel message is at most a zoom level (CCameraWar3 vf3: its delta divided by
        // 120): a notch or more nearer or farther is a level, and less than a notch, as a
        // touchpad sends, does nothing and isn't kept toward the next.
        let notches = amount.trunc();
        if notches != 0.0 {
            self.zoom_step(notches > 0.0);
        }
    }

    /// Draws the frame: `render_prepare`, then `render_encode`.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        size: (u32, u32),
        assets: &mut Assets,
    ) {
        let prep = self.render_prepare(device, queue, size, assets);
        self.render_encode(prep, device, queue, encoder, color, depth, size, assets);
    }

    /// The drawing's first half: everything it reads of the game (its terrain, fog, light,
    /// splats, the interface), so that the second, `render_encode`, needs none of it and
    /// can run while the game takes its next step on another thread
    /// (`Scene::with_step_beside`).
    pub fn render_prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, size: (u32, u32), assets: &mut Assets) -> RenderPrep {
        let _zp = crate::perf::zones::zone("r gather");
        let aspect = size.0 as f32 / size.1 as f32;
        // Text is measured as it will be drawn on this screen.
        assets.frames.set_screen(self.hud.as_ref().map_or(w3_ui::UI_WIDTH, |h| h.tree.width), size);
        if let Some(g) = self.game.as_ref() {
            self.shadows.update(&g.world, &mut self.terrain, device, queue);
        }
        let view_proj = self.camera.view_proj(aspect);
        let eye = self.camera.eye();
        let rot = self.camera.billboard_rotation();
        let mut globals = default_globals(view_proj, eye);
        let light = self.light;
        globals.light_dir = [light.x, light.y, light.z, 0.0];
        if let Some(g) = &self.game {
            if g.world.ground_serial != self.ground_serial {
                self.ground_serial = g.world.ground_serial;
                self.blight_serial = g.world.blight_serial;
                // Textures for tilesets painted in that the map lacked.
                let have = self.terrain.ground_texture_count();
                let mut added = Vec::new();
                if g.world.ground_tilesets.len() > have {
                    let slk = g.world.chain.read_string("TerrainArt\\Terrain.slk").map(|s| w3_formats::slk::Table::parse(&s)).unwrap_or_default();
                    for id in &g.world.ground_tilesets[have..] {
                        let key = String::from_utf8_lossy(id).into_owned();
                        let dir = slk.get(&key, "dir").map(|v| v.as_str()).unwrap_or_default();
                        let file = slk.get(&key, "file").map(|v| v.as_str()).unwrap_or_default();
                        let t = assets.textures.get_or_white(device, queue, &format!("{dir}\\{file}.blp"));
                        let ext = t.width > t.height;
                        let buildable = slk.get(&key, "buildable").map_or(true, |v| v.as_str().trim() != "0");
                        added.push((t, ext, buildable));
                    }
                }
                let (tex, var): (Vec<u8>, Vec<u8>) = g.world.ground.iter().copied().unzip();
                self.terrain.set_ground(device, &added, &tex, &var, &g.world.blight);
            }
            if g.world.blight_serial != self.blight_serial {
                self.blight_serial = g.world.blight_serial;
                self.terrain.set_blight(device, &g.world.blight);
            }
            let deform = (g.world.deform_generation, g.world.water_deforms);
            if deform != self.deform_serial {
                self.deform_serial = deform;
                let (w, h) = (self.terrain.width, self.terrain.height);
                let mut grid = vec![0.0f32; (w * h) as usize];
                for (&i, &v) in &g.world.deform_offsets {
                    if let Some(c) = grid.get_mut(i as usize) {
                        *c = v;
                    }
                }
                self.terrain.set_deformation(queue, &grid, g.world.water_deforms);
            }
            let paths = g.world.day_night_models.clone();
            if paths != self.dnc_paths {
                self.dnc = (Self::load_dnc(&g.world.chain, &paths.0), Self::load_dnc(&g.world.chain, &paths.1));
                self.dnc_paths = paths;
            }
            let hour = g.world.time_of_day;
            if let Some(l) = self.dnc.0.as_ref().and_then(|m| w3_render::dnc::light_at(m, hour)) {
                globals.light_dir = [l.direction.x, l.direction.y, l.direction.z, 0.0];
                globals.terrain_light_color = [l.diffuse.x, l.diffuse.y, l.diffuse.z, 1.0];
                globals.terrain_ambient = [l.ambient.x, l.ambient.y, l.ambient.z, 1.0];
            }
            if let Some(l) = self.dnc.1.as_ref().and_then(|m| w3_render::dnc::light_at(m, hour)) {
                globals.light_color = [l.diffuse.x, l.diffuse.y, l.diffuse.z, 1.0];
                globals.ambient = [l.ambient.x, l.ambient.y, l.ambient.z, 1.0];
            }
        }
        // Terrain fog, from the camera's distance: game.dll hands the style (modulo 3: linear,
        // exponential, squared exponential), range, and density to Direct3D unchanged.
        if let Some((style, start, end, density, color)) = self.game.as_ref().and_then(|g| g.world.terrain_fog) {
            globals.fog = [start, end, style.rem_euclid(3) as f32 + 1.0, density];
            globals.fog_color = [color[0], color[1], color[2], 1.0];
        }
        if let (Some(tex), Some(g)) = (&self.fog, &self.game) {
            let w = &g.world;
            // UI\MiscData.txt [FogOfWar]: alpha, red, green, blue.
            let argb = |key: &str| -> [f32; 4] {
                let v: Vec<f32> = w.misc.get_list("FogOfWar", key).iter().filter_map(|s| s.trim().parse().ok()).collect();
                if v.len() < 4 {
                    return [0.0; 4];
                }
                [v[1] / 255.0, v[2] / 255.0, v[3] / 255.0, v[0] / 255.0]
            };
            // (Made and sent again only when the fog moved: `FogMap::serial`.)
            let key = w.fog.as_ref().map(|f| (f.serial, w.fog_enabled, w.fog_mask_enabled, w.fog_boundary, w.local_player));
            if key != self.fog_image.0 {
                self.fog_image = (key, w.fog_image(w.local_player, 128));
                if let Some((_, _, img)) = self.fog_image.1.as_ref() {
                    tex.write(queue, img);
                }
            }
            if let (Some(f), Some(_)) = (w.fog.as_ref(), self.fog_image.1.as_ref()) {
                globals.fow_extent = [f.origin.0, f.origin.1, f.width as f32 * w3_game::fog::FOG_CELL, f.height as f32 * w3_game::fog::FOG_CELL];
                globals.fow_terrain = argb("FoggedTerrain");
                globals.fow_object = argb("FoggedObject");
                // w3i flag 0x10: masked areas partially visible.
                let dark = self.info.flags & 0x10 != 0;
                globals.fow_masked_terrain = argb(if dark { "DarkMaskedTerrain" } else { "BlackMaskedTerrain" });
                globals.fow_masked_object = argb(if dark { "DarkMaskedObject" } else { "BlackMaskedObject" });
                globals.fow_boundary_terrain = argb("BoundaryTerrain");
                globals.fow_fogged_boundary_terrain = argb("FoggedBoundaryTerrain");
                globals.fow_boundary_object = argb("BoundaryObject");
                globals.fow_fogged_boundary_object = argb("FoggedBoundaryObject");
                globals.water_tint = g.world.water_color.map(|v| v as f32 / 255.0);
            }
        }
        let sky_path = self.game.as_ref().and_then(|g| g.world.sky_model.clone());
        if self.sky.as_ref().map(|s| &s.0) != sky_path.as_ref() {
            self.sky = sky_path.and_then(|p| assets.model(device, queue, &p).map(|m| (p, ModelInstance::new(m))));
        }
        let hour = self.game.as_ref().map_or(12.0, |g| g.world.time_of_day);
        let day = self.game.as_ref().map_or(24.0, |g| g.world.misc_f32("DayHours", 24.0)).max(1.0);
        if let Some(g) = self.game.as_ref() {
            self.lightning.draw(assets, device, queue, &g.world, self.camera.view(), self.time, &mut self.models);
        }
        // The structure being placed, at the snapped point under the pointer.
        match self.placing {
            Some(id) => {
                let spot = self.ground_at(self.cursor.0, self.cursor.1, self.screen);
                let spot = spot.and_then(|(x, y)| self.game.as_mut().map(|g| g.world.snap_placement(id, x, y)));
                if let (Some((x, y)), Some(g)) = (spot, self.game.as_ref()) {
                    if self.ghost.as_ref().is_none_or(|(k, _)| *k != id) {
                        let file = g.world.objects.units.get(id).map(|o| o.str("file")).unwrap_or_default();
                        self.ghost = assets.model(device, queue, &file).map(|m| {
                            let mut i = ModelInstance::new(m);
                            i.play("Stand");
                            i.team = g.world.players.get(g.world.local_player as usize).map_or(0, |p| p.color as u8);
                            (id, i)
                        });
                    }
                    if let Some((_, inst)) = self.ghost.as_mut() {
                        let scale = g.world.objects.units.get(id).map_or(1.0, |o| o.real("modelScale").max(0.01));
                        let facing = g.world.misc_f32("BuildingAngle", 270.0).to_radians();
                        inst.transform = Mat4::from_scale_rotation_translation(Vec3::splat(scale), Quat::from_rotation_z(facing), Vec3::new(x, y, self.terrain.height_at(x, y)));
                        self.models.submit(inst, eye, rot);
                    }
                }
            }
            None => self.ghost = None,
        }
        let mut decals = self.ubersplat_decals(device, queue, assets);
        // Ground splats are lit as the flat ground they lie on is, by the terrain's day
        // and night light (as the original's Human01 opening shows its tents' and tower's
        // splats darkened with the ground at dusk; ours drew them at full brightness).
        {
            let d = Vec3::new(globals.light_dir[0], globals.light_dir[1], globals.light_dir[2]).normalize_or_zero();
            let lit = (-d).dot(Vec3::Z).max(0.0);
            let shade = [0, 1, 2].map(|k| (globals.terrain_ambient[k] + globals.terrain_light_color[k] * lit).min(1.0));
            // Under fog of war they take the ground's fogged and masked colors (the
            // terrain shader's fow, here at each splat's middle: in Human01's opening
            // the original's splats sit dark in the unexplored shade, ours glowed).
            if let (Some(g), true) = (self.game.as_ref(), globals.fow_extent[2] > 0.0) {
                let w = &g.world;
                if let (Some(f), Some((fw, fh, img))) = (w.fog.as_ref(), self.fog_image.1.as_ref()) {
                    let (fw, fh) = (*fw, *fh);
                    for dc in &mut decals {
                        let (cx, cy) = (((dc.center[0] - f.origin.0) / w3_game::fog::FOG_CELL).floor(), ((dc.center[1] - f.origin.1) / w3_game::fog::FOG_CELL).floor());
                        if cx < 0.0 || cy < 0.0 || cx as usize >= fw || cy as usize >= fh {
                            continue;
                        }
                        let v = img[(cy as usize * fw + cx as usize) * 2] as f32 / 255.0;
                        let (ft, mt) = (globals.fow_terrain, globals.fow_masked_terrain);
                        for k in 0..3 {
                            let c = dc.color[k];
                            let fogged = c + (ft[k] - c) * ft[3];
                            let masked = c + (mt[k] - c) * mt[3];
                            let inside = masked + (fogged - masked) * (v / 0.5).clamp(0.0, 1.0);
                            dc.color[k] = inside + (c - inside) * (v * 2.0 - 1.0).clamp(0.0, 1.0);
                        }
                    }
                }
            }
            // And darkened by the shadows under them, baked and trees', not by
            // structures' own (measured: Human01's tents and tower, in the shade of its
            // trees, show their splats dark; a farm's in the open at full brightness
            // though its shadow falls on it).
            for dc in &mut decals {
                let s = 1.0 - self.terrain.shadow_at(dc.center[0], dc.center[1]) * 0.6667;
                for k in 0..3 {
                    dc.color[k] *= shade[k] * s;
                }
            }
        }
        decals.extend(self.image_decals(device, queue, assets));
        decals.extend(self.shadow_decals(device, queue, assets));
        decals.extend(self.selection_decals(device, queue, assets));
        decals.extend(self.area_cursor_decal(device, queue, assets));
        decals.extend(self.placement_decals(device, queue, assets));
        let mut ui = None;
        let mut tag_draws = self.health_bar_draws(&assets.frames, size);
        tag_draws.extend(self.text_tag_draws(&assets.frames, size));
        tag_draws.extend(self.drag_box_draws(size));
        self.screen = size;
        self.sync_hud(&assets.frames, size.0 as f32 / size.1.max(1) as f32);
        let group_icons = if crate::touch::cursor_hidden() { self.touch_group_icons() } else { Default::default() };
        if let (Some(hud), Some(_)) = (self.hud.as_mut(), self.game.as_ref()) {
            hud.touch_groups = group_icons;
            // Text tags lie under the interface.
            // A paused game's world shows at 100/255 of its brightness under the
            // interface (as the original draws it; the menus of a game played alone pause
            // it, as does a network pause).  PauseGame's pause is not dimmed: the
            // original shows a paused cinematic at full brightness.
            let alone = self.net.is_none();
            let dialog_pauses = self.game.as_ref().is_some_and(|g| g.world.players.get(g.world.local_player as usize).is_some_and(|p| p.slot_state != w3_game::types::slot_state::LEFT));
            let world_paused = self.game.as_ref().is_some_and(|g| g.world.net_paused.is_some());
            let paused = world_paused || (alone && (hud.menu.is_some() || hud.quests.is_some() || hud.log_view.is_some() || (hud.dialog.is_some() && dialog_pauses)));
            hud.paused = paused;
            let mut draws = Vec::new();
            if paused {
                let w = hud.tree.width;
                draws.push(w3_ui::Draw::Image { texture: String::new(), rect: w3_ui::Rect { x0: -1.0, x1: w + 1.0, y0: -1.0, y1: w3_ui::UI_HEIGHT + 1.0 }, uv: [0.0, 0.0, 1.0, 1.0], color: [0.0, 0.0, 0.0, 155.0 / 255.0], blend: w3_ui::Blend::Alpha, rotated: false });
            }
            draws.extend(tag_draws);
            // The side panels' wall, made from the race's first console tile once.
            let side = crate::consoleside::texture_name(&assets.frames.skin);
            if hud.tree.width > w3_ui::UI_WIDTH && !assets.textures.has(&side) {
                let tile = assets.frames.skin_value("ConsoleTexture01").map(|t| t.trim_matches('"').to_string()).unwrap_or_default();
                let made = w3_render::texture::candidates(&tile).into_iter().find_map(|n| {
                    let data = assets.textures.chain().read(&n).ok()?;
                    let img = w3_formats::blp::decode_texture(&n, &data).ok()?.into_iter().next()?;
                    let wall = crate::consoleside::wall_from_console(&img.rgba, img.width as usize, img.height as usize)?;
                    Some((img.width, img.height, wall))
                });
                match made {
                    Some((w, h, wall)) => assets.textures.set_dynamic(device, queue, &side, w, h, &wall),
                    None => assets.textures.set_dynamic(device, queue, &side, 1, 1, &[0, 0, 0, 0]),
                }
            }
            draws.extend(hud.draws(&assets.frames));
            let cinematic = hud.cinematic;
            let tod = self.game.as_ref().map_or((0.0, 24.0, 60.0), |g| (g.world.time_of_day, g.world.misc_f32("DayHours", 24.0), g.world.misc_f32("ScaledAnimTime", 60.0)));
            ui = Some((draws, cinematic, tod));
        }
        // The cursor's look, as it reads the game (a unit under it, the held item).
        self.cursor_reads = (
            self.screen.0 > 0 && !self.window_open() && !crate::touch::cursor_hidden() && self.pick_unit(self.cursor.0, self.cursor.1, self.screen).is_some(),
            self.held_item.and_then(|(u, slot)| {
                let g = self.game.as_ref()?;
                let item = g.world.unit(u)?.inventory.get(slot).copied()?;
                let t = g.world.item(item)?.type_id;
                g.world.objects.items.get(t).map(|o| o.str("Art"))
            }),
        );
        RenderPrep { globals, eye, rot, hour, day, decals, ui }
    }

    /// The drawing's second half: posing and drawing the models, the ground, its splats,
    /// and the interface gathered, without reading the game.
    #[allow(clippy::too_many_arguments)]
    pub fn render_encode(
        &mut self,
        prep: RenderPrep,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        size: (u32, u32),
        assets: &mut Assets,
    ) {
        let RenderPrep { mut globals, eye, rot, decals, .. } = prep;
        let view_proj = self.camera.view_proj(size.0 as f32 / size.1.max(1) as f32);
        let mut zr = crate::perf::zones::zone("r prep");
        // The sky, centered on the eye, at the time of day through its first sequence.
        let (hour, day) = (prep.hour, prep.day);
        if let Some((_, sky)) = self.sky.as_mut() {
            if let Some(seq) = sky.model.mdx.sequences.first() {
                sky.sequence = Some(0);
                sky.frame = (seq.end - seq.start) as f32 * (hour / day).rem_euclid(1.0);
            }
            sky.transform = Mat4::from_translation(eye);
            self.sky_renderer.submit(sky, eye, rot);
        }
        // The model lights' cells cover the map (see w3_render::lights).
        let grid = LightGrid::new(&self.terrain);
        let cell = |inst: &ModelInstance| grid.cell(inst.transform.w_axis.truncate());
        // Doodads and destructables out of view are neither posed nor drawn either (a
        // map's thousands of trees were most of a phone's frame).
        let frustum = w3_render::camera::Frustum::new(view_proj);
        for inst in &mut self.instances {
            // Cull instances well outside the view.
            let p = inst.transform.w_axis.truncate();
            inst.out_of_view = p.distance(self.camera.target) > self.camera.far * 1.5 || (cull_static() && !inst.in_view(&frustum));
            if inst.out_of_view {
                continue;
            }
            inst.light_cell = cell(inst);
            self.models.submit(inst, eye, rot);
        }
        drop(zr);
        zr = crate::perf::zones::zone("r submit");
        // Units and effects out of view are neither animated nor drawn: on a map with
        // its units spread wide (a tower defense's lanes), posing and drawing them all
        // took most of the frame.  Their particles start over as they come back.
        for v in self.units.values_mut() {
            if !v.inst.in_view(&frustum) {
                v.inst.particles.clear();
                v.children.iter_mut().for_each(|(_, c)| c.particles.clear());
                continue;
            }
            v.inst.light_cell = cell(&v.inst);
            for (_, c) in &mut v.children {
                c.light_cell = v.inst.light_cell;
            }
            self.models.submit(&mut v.inst, eye, rot);
            submit_children(&mut self.models, v, eye, rot);
        }
        let far = self.camera.far * 1.5;
        let target = self.camera.target;
        for (inst, _) in self.dests.values_mut() {
            inst.out_of_view = inst.transform.w_axis.truncate().distance(target) > far || (cull_static() && !inst.in_view(&frustum));
            if inst.out_of_view {
                continue;
            }
            inst.light_cell = cell(inst);
            self.models.submit(inst, eye, rot);
        }
        for v in self.effects.values_mut().filter(|v| v.inst.visible) {
            if !v.inst.in_view(&frustum) {
                v.inst.particles.clear();
                continue;
            }
            v.inst.light_cell = cell(&v.inst);
            self.models.submit(&mut v.inst, eye, rot);
        }
        let feedback = &mut self.feedback;
        let flags = feedback.waypoints.iter_mut().map(|(_, i)| i).chain(feedback.rallies.iter_mut().map(|(_, _, i)| i));
        for inst in feedback.confirm.iter_mut().chain(flags).filter(|i| i.visible) {
            inst.light_cell = cell(inst);
            self.models.submit(inst, eye, rot);
        }
        for v in self.missiles.values_mut().filter(|v| v.inst.visible) {
            v.inst.light_cell = cell(&v.inst);
            self.models.submit(&mut v.inst, eye, rot);
        }
        for inst in self.weather.instances() {
            self.models.submit(inst, eye, rot);
        }
        for inst in self.items.values_mut() {
            inst.light_cell = cell(inst);
            self.models.submit(inst, eye, rot);
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        drop(zr);
        zr = crate::perf::zones::zone("r lights");
        // The lights the posed models give off, and each nearby cell's choice of them.
        let mut lights = Vec::new();
        {
            let mut add = |i: &ModelInstance| w3_render::lights::instance_lights(i, &mut lights);
            self.instances.iter().filter(|i| i.transform.w_axis.truncate().distance(target) <= far).for_each(&mut add);
            for v in self.units.values() {
                add(&v.inst);
                v.children.iter().for_each(|(_, c)| add(c));
            }
            self.dests.values().map(|(i, _)| i).filter(|i| i.transform.w_axis.truncate().distance(target) <= far).for_each(&mut add);
            self.effects.values().for_each(|v| add(&v.inst));
            self.missiles.values().for_each(|v| add(&v.inst));
            self.items.values().for_each(&mut add);
        }
        // Lights per object by the Lights option: 1, 4, or 8 (FUN_6f1206b0).
        let n = [1, 4, 8][self.options.lights.min(2) as usize];
        let sun = self.dnc.1.as_ref().and_then(|m| w3_render::dnc::light_at(m, prep.hour)).map_or(1.0, |l| l.intensity + l.ambient_intensity);
        let cells = grid.choose(&self.terrain, target, far, sun, &lights, n);
        let gpu: Vec<w3_render::lights::GpuLight> = lights.iter().map(|l| l.gpu()).collect();
        self.models.lights.write(queue, &gpu, &cells);
        globals.light_grid = grid.uniform();
        queue.write_buffer(&self.models.globals_buf, 0, bytemuck::bytes_of(&globals));
        drop(zr);
        zr = crate::perf::zones::zone("r world");
        // The world shows inside the same frame in cinematics; the panel covers the rest.
        if self.hud.is_some() {
            // The world shows only inside the game interface's world frame, which CGameUI
            // places from 0.13 to 0.58 of the 0.6-tall screen (game.dll 0x6f367710).
            let top = ((0.6 - 0.58) / 0.6 * size.1 as f32) as u32;
            let bottom = ((0.6 - 0.13) / 0.6 * size.1 as f32) as u32;
            pass.set_scissor_rect(0, top, size.0, bottom - top);
        }
        if self.sky.is_some() {
            // Unfogged and unhidden by the fog of war.
            let aspect = size.0 as f32 / size.1.max(1) as f32;
            let mut sky_globals = w3_render::model::Globals { fow_extent: [0.0; 4], fog: [0.0; 4], view_proj: self.camera.view_proj_beyond(aspect, 100_000.0).to_cols_array_2d(), ..globals };
            // The sky is lit by its own light (the model's FDirectSun) at the time of day.
            let hour = prep.hour;
            if let Some(l) = self.sky.as_ref().and_then(|(_, s)| w3_render::dnc::light_at(&s.model.mdx, hour)) {
                sky_globals.light_dir = [l.direction.x, l.direction.y, l.direction.z, 0.0];
                sky_globals.light_color = [l.diffuse.x, l.diffuse.y, l.diffuse.z, 1.0];
                sky_globals.ambient = [l.ambient.x, l.ambient.y, l.ambient.z, 1.0];
            }
            self.sky_renderer.render(device, queue, &mut pass, &sky_globals);
        }
        self.terrain.render_ground(&mut pass);
        let terrain = &self.terrain;
        self.decals.render(device, queue, &mut pass, &decals, &|x, y| terrain.height_at(x, y));
        // Particles over the water: the shores' foam lies on its surface (measured:
        // Orc01's shore shows bright white foam along it; ours, drawing the water over
        // it, showed it dim).
        self.models.defer_particles = true;
        self.models.render(device, queue, &mut pass, &globals);
        self.terrain.render_water(&mut pass, self.time);
        self.models.render_particles(device, queue, &mut pass);
        drop(zr);
        let _zr2 = crate::perf::zones::zone("r hud+ui");
        drop(pass);
        if let Some((mut draws, cinematic, tod)) = prep.ui {
            let Some(hud) = self.hud.as_ref() else { return };

            // The unit portrait goes under the console, whose arch masks it (as the
            // original draws it: the footman's plume stays within the arch).
            if !hud.cinematic {
                let rect = hud.portrait_rect();
                self.render_portrait(device, queue, encoder, color, depth, size, rect, false);
            }
            let Some(hud) = self.hud.as_mut() else { return };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("interface"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            draws.extend(std::mem::take(&mut self.overlay));
            self.ui.render(device, queue, &mut assets.textures, &mut pass, &draws, hud.tree.width, size);
            drop(pass);
            let cine_rect = if hud.cinematic { hud.cine_portrait_rect() } else { None };
            let rect = hud.portrait_rect();
            let (width, root) = (hud.tree.width, hud.tree.frames[0].rect.unwrap_or_default());
            if cinematic {
                if let Some(r) = cine_rect {
                    self.render_portrait(device, queue, encoder, color, depth, size, r, true);
                }
            } else {
                let _ = rect;
                self.render_time_indicator(device, queue, encoder, color, depth, assets, width, root, tod);
            }
        }
    }

    /// CTimeOfDayIndicator: the TimeOfDayIndicator model with its origin on the
    /// interface's lower left, its Stand animation at (time of day / DayHours) x
    /// ScaledAnimTime seconds (FUN_6f3d35f0), drawn as CSpriteFrame draws.
    #[allow(clippy::too_many_arguments)]
    fn render_time_indicator(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, color: &wgpu::TextureView, depth: &wgpu::TextureView, assets: &mut Assets, width: f32, root: w3_ui::Rect, (tod, hours, scaled): (f32, f32, f32)) {
        if self.time_indicator.is_none() {
            let path = assets.frames.decorate("TimeOfDayIndicator");
            let Some(m) = assets.model(device, queue, &path) else { return };
            let mut inst = ModelInstance::new(m);
            inst.sequence = w3_render::anim::find_sequence(&inst.model.mdx, "Stand");
            self.time_indicator = Some(inst);
        }
        let Some(inst) = self.time_indicator.as_mut() else { return };
        if let Some(s) = inst.sequence.and_then(|s| inst.model.mdx.sequences.get(s)) {
            let len = (s.end - s.start) as f32;
            inst.frame = ((tod / hours.max(1e-3)) * scaled * 1000.0).rem_euclid(len.max(1.0));
            inst.finished = false;
            inst.looped = false;
        }
        inst.transform = Mat4::from_translation(Vec3::new(root.x0, root.y0, 0.0));
        let ortho = Mat4::orthographic_rh(0.0, width, 0.0, w3_ui::UI_HEIGHT, -500.0, 500.0);
        let mut globals = default_globals(ortho, Vec3::new(0.0, 0.0, 50.0));
        globals.light_dir = [0.0, 0.0, -1.0, 0.0];
        globals.ambient = [1.0, 1.0, 1.0, 1.0];
        self.hud_sprites.submit(inst, Vec3::new(0.0, 0.0, 50.0), Quat::IDENTITY);
        // The cursor (war3skins Cursor): Scroll with the edge scrolling, Target while
        // a target is awaited (TargetSelect over a unit), Select over a unit, Normal
        // otherwise; its origin is the pointer.
        let pointer = self.hud.as_ref().map(|h| h.pointer);
        if let Some((px, py)) = pointer.filter(|p| p.0 >= 0.0) {
            if self.cursor_model.is_none() {
                let path = assets.frames.skin_value("Cursor").unwrap_or_default();
                if let Some(m) = assets.model(device, queue, path.trim_matches('"')) {
                    self.cursor_model = Some(ModelInstance::new(m));
                }
            }
            let (over_unit, held_icon) = self.cursor_reads.clone();
            let targeting = self.targeting.is_some() || self.item_target.is_some();
            let seq = match self.scroll_dir {
                (0, 1) => "Scroll Up",
                (0, -1) => "Scroll Down",
                (-1, 0) => "Scroll Left",
                (1, 0) => "Scroll Right",
                (-1, 1) => "Scroll Up Left",
                (1, 1) => "Scroll Up Right",
                (-1, -1) => "Scroll Down Left",
                (1, -1) => "Scroll Down Right",
                _ if held_icon.is_some() => "HoldItem",
                _ if targeting && over_unit => "TargetSelect",
                _ if targeting => "Target",
                _ if over_unit => "Select",
                _ => "Normal",
            };
            let icon = held_icon.map(|p| assets.textures.get_or_white(device, queue, &p));
            if let Some(c) = self.cursor_model.as_mut() {
                // The held item's icon is the cursor's replaceable texture 21.
                match icon {
                    Some(t) => {
                        c.replaceable.insert(21, t);
                    }
                    None => {
                        c.replaceable.remove(&21);
                    }
                }
                if self.cursor_sequence != seq {
                    self.cursor_sequence = seq.to_string();
                    c.play(seq);
                }
                c.transform = Mat4::from_translation(Vec3::new(px, py, 0.0));
            }
        }
        // Minimap pings: MinimapIndicator at each point on the minimap.
        let now = self.time;
        self.pings.retain(|p| p.2 > now);
        let path = assets.frames.skin_value("MinimapIndicator").unwrap_or_default();
        for k in 0..self.pings.len() {
            let (x, y, _, color, _) = self.pings[k];
            let Some((mx, my)) = self.hud.as_ref().and_then(|h| h.world_to_minimap(x, y)) else { continue };
            if self.pings[k].4.is_none() {
                if let Some(m) = assets.model(device, queue, path.trim_matches('"')) {
                    let mut fx = ModelInstance::new(m);
                    fx.play("stand");
                    self.pings[k].4 = Some(fx);
                }
            }
            if let Some(fx) = self.pings[k].4.as_mut() {
                fx.transform = Mat4::from_translation(Vec3::new(mx, my, 0.0));
                fx.tint = glam::Vec4::from_array(color);
                self.hud_sprites.submit(fx, Vec3::new(0.0, 0.0, 50.0), Quat::IDENTITY);
            }
        }
        // QuestChangedParticles over the Quests button while it shows.
        let quest_button = self.hud.as_ref().filter(|h| h.quest_indicator.is_some_and(|t| h.now < t)).and_then(|h| h.tree.get("UpperButtonBarQuestsButton").and_then(|i| h.tree.frames[i].rect));
        match quest_button {
            Some(r) => {
                if self.quest_fx.is_none() {
                    let path = assets.frames.skin_value("QuestChangedParticles").unwrap_or_default();
                    if let Some(m) = assets.model(device, queue, path.trim_matches('"')) {
                        let mut fx = ModelInstance::new(m);
                        fx.play("stand");
                        self.quest_fx = Some(fx);
                    }
                }
                if let Some(fx) = self.quest_fx.as_mut() {
                    fx.transform = Mat4::from_translation(Vec3::new(r.x0, r.y0, 0.0));
                    self.hud_sprites.submit(fx, Vec3::new(0.0, 0.0, 50.0), Quat::IDENTITY);
                }
            }
            None => self.quest_fx = None,
        }
        // CommandButtonAutocast over each button whose autocast is on, from its lower left.
        let slots = self.hud.as_ref().map(|h| h.autocast_slots()).unwrap_or_default();
        self.autocast_fx.retain(|k, _| slots.iter().any(|s| (s.0, s.1) == *k));
        for (sx, sy, r) in slots {
            if !self.autocast_fx.contains_key(&(sx, sy)) {
                let path = assets.frames.skin_value("CommandButtonAutocast").unwrap_or_default();
                let Some(m) = assets.model(device, queue, path.trim_matches('"')) else { continue };
                let mut fx = ModelInstance::new(m);
                fx.play("stand");
                self.autocast_fx.insert((sx, sy), fx);
            }
            let fx = self.autocast_fx.get_mut(&(sx, sy)).unwrap();
            fx.transform = Mat4::from_translation(Vec3::new(r.x0, r.y0, 0.0));
            self.hud_sprites.submit(fx, Vec3::new(0.0, 0.0, 50.0), Quat::IDENTITY);
        }
        // CommandButtonCooldown over each button cooling down, from its lower left, its
        // Stand at the share of the cooldown gone.
        let cooling = self.hud.as_ref().map(|h| h.cooldown_slots()).unwrap_or_default();
        self.cooldown_fx.retain(|k, _| cooling.iter().any(|s| (s.0, s.1) == *k));
        for (sx, sy, r, gone) in cooling {
            if !self.cooldown_fx.contains_key(&(sx, sy)) {
                let path = assets.frames.skin_value("CommandButtonCooldown").unwrap_or_default();
                let Some(m) = assets.model(device, queue, path.trim_matches('"')) else { continue };
                let mut fx = ModelInstance::new(m);
                fx.sequence = w3_render::anim::find_sequence(&fx.model.mdx, "Stand");
                self.cooldown_fx.insert((sx, sy), fx);
            }
            let fx = self.cooldown_fx.get_mut(&(sx, sy)).unwrap();
            if let Some(s) = fx.sequence.and_then(|s| fx.model.mdx.sequences.get(s)) {
                fx.frame = gone * (s.end - s.start) as f32;
                fx.finished = false;
                fx.looped = false;
            }
            fx.transform = Mat4::from_translation(Vec3::new(r.x0, r.y0, 0.0));
            self.hud_sprites.submit(fx, Vec3::new(0.0, 0.0, 50.0), Quat::IDENTITY);
        }
        // The cursor over everything else (not under a finger, but for an armed order).
        let finger = crate::touch::cursor_hidden() && !self.aiming();
        if let Some(c) = self.cursor_model.as_mut().filter(|_| !finger) {
            self.hud_sprites.submit(c, Vec3::new(0.0, 0.0, 50.0), Quat::IDENTITY);
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("console sprites"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        self.hud_sprites.render(device, queue, &mut pass, &globals);
    }

    /// Draws the portrait model through its own camera in the console's portrait slot.
    #[allow(clippy::too_many_arguments)]
    fn render_portrait(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, color: &wgpu::TextureView, depth: &wgpu::TextureView, size: (u32, u32), rect: w3_ui::Rect, cine: bool) {
        let width = self.hud.as_ref().map_or(w3_ui::UI_WIDTH, |h| if cine { h.cine.as_ref().map_or(h.tree.width, |c| c.width) } else { h.tree.width });
        let view = if cine { self.cine_portrait.as_mut().map(|p| &mut p.1) } else { self.portrait.as_mut().map(|p| &mut p.1) };
        let Some(v) = view else { return };
        let Some(cam) = v.inst.model.mdx.cameras.first().cloned() else { return };
        let px = |x: f32| x / width * size.0 as f32;
        let py = |y: f32| (1.0 - y / w3_ui::UI_HEIGHT) * size.1 as f32;
        let (x0, x1, y0, y1) = (px(rect.x0), px(rect.x1), py(rect.y1), py(rect.y0));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        // The camera moves with its tracks in the playing sequence (a building shown by
        // its own model plays "Portrait", where the Town Hall's camera comes in close).
        let (time, g) = (v.inst.time(), &v.inst.model.mdx.global_sequences);
        let eye = Vec3::from_array(cam.position) + Vec3::from_array(w3_render::anim::sample(cam.tracks.vec3(b"KCTR"), &time, g, [0.0; 3]));
        let target = Vec3::from_array(cam.target) + Vec3::from_array(w3_render::anim::sample(cam.tracks.vec3(b"KTTR"), &time, g, [0.0; 3]));
        let view = Mat4::look_at_rh(eye, target, Vec3::Z);
        let aspect = (x1 - x0) / (y1 - y0);
        // The unit portrait is a CSpriteFrame (CPortraitButton) seen through its model's
        // camera (FUN_6f0f64e0, FUN_6f1adf40, FUN_6f126e30), which shares the field of
        // view out along the diagonal of the frame in interface units, the angle and not
        // its tangent, as the menu background does; the cinematic one (a SPRITE frame)
        // takes it as the vertical extent (matched against the original's).  Unlike the
        // menu background, the portrait is stretched with the console on a wider screen
        // (the original's Arrow Tower at 1272 by 686: as tall as at 4:3, 1.39 times as
        // wide), so it keeps the frame's shape in interface units.
        let frame = (rect.x1 - rect.x0) / (rect.y1 - rect.y0);
        let half_h = if cine { (cam.fov / 2.0).tan() } else { (cam.fov / 2.0 / (1.0 + frame * frame).sqrt()).tan() };
        let proj = Mat4::perspective_rh(2.0 * half_h.atan(), if cine { aspect } else { frame }, cam.near_clip.max(1.0), cam.far_clip.max(100.0));
        let mut globals = default_globals(proj * view, eye);
        // Lit from the camera's way and its left (compared against the original: faces
        // and walls toward the viewer show bright, where a light from above left the Town
        // Hall's clock tower dim; a footman's helmet is brighter on the viewer's left).
        let look = (target - eye).normalize_or_zero();
        let right = look.cross(Vec3::Z).normalize_or_zero();
        let light = (look * 0.5 + right).normalize_or_zero();
        globals.light_dir = [light.x, light.y, light.z, 0.0];
        globals.ambient = [0.4, 0.4, 0.4, 1.0];
        let rot = Quat::IDENTITY;
        v.inst.transform = Mat4::IDENTITY;
        self.portrait_renderer.submit(&mut v.inst, eye, rot);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("portrait"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_viewport(x0, y0, x1 - x0, y1 - y0, 0.0, 1.0);
        pass.set_scissor_rect(x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32);
        self.portrait_renderer.render(device, queue, &mut pass, &globals);
    }
}

/// UI\\TipStrings.txt [General]: TipCount tips, Tip1 on.
fn load_tips(chain: &w3_mpq::Chain) -> Vec<String> {
    let p = w3_formats::profile::Profile::parse(&chain.read_string("UI\\TipStrings.txt").unwrap_or_default());
    let n: usize = p.get_str("General", "TipCount").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    (1..=n).filter_map(|k| p.get_str("General", &format!("Tip{k}"))).map(|t| t.trim_matches('"').to_string()).collect()
}

/// The map's cells for the model lights (w3_render::lights): the first cell's indices
/// and the count across and up.
struct LightGrid {
    first: (i32, i32),
    size: (i32, i32),
}

impl LightGrid {
    fn new(t: &TerrainRenderer) -> LightGrid {
        use w3_render::lights::cell_of;
        let (x0, y0) = (t.offset[0], t.offset[1]);
        let (x1, y1) = (x0 + t.width.saturating_sub(1) as f32 * 128.0, y0 + t.height.saturating_sub(1) as f32 * 128.0);
        let first = (cell_of(x0), cell_of(y0));
        let size = (cell_of(x1) - first.0 + 1, cell_of(y1) - first.1 + 1);
        if (size.0 * size.1) as usize > w3_render::lights::MAX_CELLS {
            return LightGrid { first, size: (0, 0) };
        }
        LightGrid { first, size }
    }

    fn index(&self, i: i32, j: i32) -> Option<u32> {
        let (a, b) = (i - self.first.0, j - self.first.1);
        (a >= 0 && b >= 0 && a < self.size.0 && b < self.size.1).then(|| (b * self.size.0 + a) as u32)
    }

    fn cell(&self, p: Vec3) -> u32 {
        use w3_render::lights::{NO_LIGHT, cell_of};
        self.index(cell_of(p.x), cell_of(p.y)).unwrap_or(NO_LIGHT)
    }

    fn uniform(&self) -> [f32; 4] {
        [self.first.0 as f32, self.first.1 as f32, self.size.0 as f32, self.size.1 as f32]
    }

    /// Every cell's lights: those within `far` of `target` chosen at their points (on
    /// the ground), the rest the day/night light alone.
    fn choose(&self, t: &TerrainRenderer, target: Vec3, far: f32, sun: f32, lights: &[w3_render::lights::ModelLight], n: usize) -> Vec<[u32; w3_render::lights::PER_CELL]> {
        use w3_render::lights::{CELL, NO_LIGHT, PER_CELL, SUN, choose};
        let mut only_sun = [NO_LIGHT; PER_CELL];
        only_sun[0] = SUN;
        let mut out = vec![only_sun; (self.size.0 * self.size.1).max(0) as usize];
        if lights.is_empty() {
            return out;
        }
        for b in 0..self.size.1 {
            for a in 0..self.size.0 {
                let (x, y) = ((self.first.0 + a) as f32 * CELL, (self.first.1 + b) as f32 * CELL);
                if Vec3::new(x, y, target.z).distance(target) > far + CELL {
                    continue;
                }
                let p = Vec3::new(x, y, t.height_at(x, y));
                out[(b * self.size.0 + a) as usize] = choose(p, sun, lights, n);
            }
        }
        out
    }
}

/// A command to one of the player's units as the interface gives it: after the player's
/// selection, as the original's actions carry it first (the subgroup's unit the one
/// commanded, `actions::Codec`).
fn selected_command(g: &mut w3_game::Game, selection: &[u32], c: w3_game::replay::Command) -> w3_game::replay::Outcome {
    let player = g.world.local_player;
    g.apply(w3_game::replay::Command::Select { player, units: selection.to_vec() });
    g.apply(c)
}

/// An order to the selection, as the original sends one: the selection goes first, so
/// the game's is the interface's, then the order, which each selected unit the player
/// commands takes.
fn selection_order(g: &mut w3_game::Game, selection: &[u32], order: i32, at: Option<(f32, f32)>, target: u32, queue: bool, formation: bool) -> w3_game::replay::Outcome {
    let player = g.world.local_player;
    g.apply(w3_game::replay::Command::Select { player, units: selection.to_vec() });
    g.apply(w3_game::replay::Command::SelectionOrder { player, order, at, target, queue, formation })
}

/// Whether a unit's owner shares control with the local player, as each player does
/// with itself (FUN_6f1ea970, the owner's +0x98): the original's test in selecting
/// (CSelectMode, FUN_6f396cf0 and FUN_6f391390).
fn shares_control(w: &w3_game::World, h: u32) -> bool {
    const SHARED_CONTROL: usize = 6;
    let local = w.local_player;
    w.unit(h).is_some_and(|u| u.owner == local || w.players.get(u.owner as usize).is_some_and(|o| o.alliances[local as usize % w3_game::types::PLAYER_COUNT][SHARED_CONTROL]))
}

/// Whether a unit is a structure or a ward, which a selection takes only with its own
/// kind (FUN_6f3978e0).
fn fixed_kind(w: &w3_game::World, h: u32) -> bool {
    w.unit(h).is_some_and(|u| u.is_building || w.objects.units.get(u.type_id).is_some_and(|o| o.str("type").to_ascii_lowercase().split(',').any(|c| c.trim() == "ward")))
}

/// A color of UI\MiscData.txt (alpha, red, green, blue) as red, green, blue, alpha.
fn misc_argb(w: &w3_game::World, section: &str, key: &str, default: [f32; 4]) -> [f32; 4] {
    let v: Vec<f32> = w.misc.get_list(section, key).iter().filter_map(|s| s.trim().parse().ok()).collect();
    match v.as_slice() {
        [a, r, g, b] => [r / 255.0, g / 255.0, b / 255.0, a / 255.0],
        _ => default,
    }
}

/// An order's feedback model on the ground, lying along it (FUN_6f380fd0 and
/// FUN_6f38b1c0): its up is the ground's normal from the heights 10 west of the point
/// and 7 east and 7 south and north of it, its y the normal crossed with east, its x
/// that crossed with the normal.
fn ground_frame(terrain: &TerrainRenderer, x: f32, y: f32) -> Mat4 {
    let at = |x: f32, y: f32| Vec3::new(x, y, terrain.height_at(x, y));
    let p0 = at(x - 10.0, y);
    let n = (at(x + 7.0, y - 7.0) - p0).cross(at(x + 7.0, y + 7.0) - p0).normalize_or(Vec3::Z);
    let ay = n.cross(Vec3::X).normalize_or(Vec3::Y);
    let ax = ay.cross(n).normalize_or(Vec3::X);
    Mat4::from_cols(ax.extend(0.0), ay.extend(0.0), n.extend(0.0), at(x, y).extend(1.0))
}

/// A rally flag on the ground (FUN_6f3800f0): at the point, its x along the way from
/// its structure to the point, its y level and square to that, its z up; standing as
/// it is when the point is at the structure.
fn rally_frame(from: Vec3, to: Vec3) -> Mat4 {
    let d = to - from;
    let (ax, ay) = if d.length_squared() > 0.01 { (d.normalize(), Vec3::new(-d.y, d.x, 0.0).normalize_or(Vec3::Y)) } else { (Vec3::X, Vec3::Y) };
    Mat4::from_cols(ax.extend(0.0), ay.extend(0.0), Vec3::Z.extend(0.0), to.extend(1.0))
}

/// Whether a screen point is on a model's collision shape placed by `transform`, and how
/// far it is from the shape's middle on the screen (spheres by their projected circle,
/// boxes and cylinders by their projected faces; planes take nothing).
fn shape_hit(transform: Mat4, shape: &w3_formats::mdx::Shape, project: &impl Fn(Vec3) -> Option<(f32, f32)>, sx: f32, sy: f32) -> Option<f32> {
    use w3_formats::mdx::Shape;
    let at = |p: Vec3| transform.transform_point3(p);
    let (lo, hi) = match *shape {
        Shape::Sphere(c, r) => {
            let wc = at(Vec3::from(c));
            let scale = transform.x_axis.truncate().length();
            let sc = project(wc)?;
            let rad = [Vec3::X, Vec3::Y, Vec3::Z].iter().filter_map(|&d| project(wc + d * r * scale)).map(|e| (e.0 - sc.0).hypot(e.1 - sc.1)).fold(0.0, f32::max);
            let dd = (sc.0 - sx).hypot(sc.1 - sy);
            return (dd <= rad.max(4.0)).then_some(dd);
        }
        Shape::Box(a, b) => (Vec3::from(a).min(Vec3::from(b)), Vec3::from(a).max(Vec3::from(b))),
        Shape::Cylinder(a, b, r) => (Vec3::from(a).min(Vec3::from(b)) - Vec3::new(r, r, 0.0), Vec3::from(a).max(Vec3::from(b)) + Vec3::new(r, r, 0.0)),
        Shape::Plane(..) => return None,
    };
    let corner = |i: usize| Vec3::new(if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z });
    let pts: Vec<(f32, f32)> = (0..8).map(|i| project(at(corner(i)))).collect::<Option<_>>()?;
    // A point in a convex quad: on the same side of each of its edges.
    let inside = |q: [usize; 4]| {
        let mut sign = 0.0f32;
        for k in 0..4 {
            let (a, b) = (pts[q[k]], pts[q[(k + 1) % 4]]);
            let cross = (b.0 - a.0) * (sy - a.1) - (b.1 - a.1) * (sx - a.0);
            if cross.abs() < 1e-6 {
                continue;
            }
            if sign != 0.0 && cross.signum() != sign {
                return false;
            }
            sign = cross.signum();
        }
        true
    };
    let faces = [[0, 1, 3, 2], [4, 5, 7, 6], [0, 1, 5, 4], [2, 3, 7, 6], [0, 2, 6, 4], [1, 3, 7, 5]];
    if !faces.into_iter().any(inside) {
        return None;
    }
    let c = pts.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0 / 8.0, a.1 + p.1 / 8.0));
    Some((c.0 - sx).hypot(c.1 - sy))
}

/// The facing ground items are drawn at (Scene::sync_items).
fn item_facing() -> Quat {
    Quat::from_rotation_z(270f32.to_radians())
}
