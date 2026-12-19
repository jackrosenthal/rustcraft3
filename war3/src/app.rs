//! Window, input, and the frame loop.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::monitor::MonitorHandle;
use winit::window::{Fullscreen, Window, WindowId};

use crate::cli::Args;
use crate::data::{self, GameData};
use crate::scene::{Assets, Scene};

struct Running {
    window: Arc<Window>,
    gpu: w3_render::Gpu,
    scene: Option<Scene>,
    /// The menus, shown when no game is running.
    glue: Option<crate::glue::Glue>,
    /// The menus kept while a game runs, to return to afterwards.
    glue_saved: Option<crate::glue::Glue>,
    /// A map to load once the loading screen has been drawn.
    /// The map to load next, with the setup screen's choices or a saved game's state.
    pending: Option<(std::path::PathBuf, Option<Vec<w3_game::LobbySlot>>, Option<w3_formats::w3z::SaveGame>)>,
    /// A replay to watch on the pending map.
    pending_replay: Option<w3_game::replay::Replay>,
    /// The glue cinematic's scene sound.
    scene_sound: Option<u64>,
    /// The network game the pending map is for.
    pending_net: Option<(crate::net::Role, u8)>,
    /// A loaded network game's player for this computer.
    pending_local: Option<u8>,
    /// A loaded campaign mission waiting for a key on its loading screen.
    ready: Option<Scene>,
    /// Sound output, handed to each game.
    audio: Option<w3_audio::Audio>,
    assets: Assets,
    last: Instant,
    keys: HashSet<KeyCode>,
    cursor: PhysicalPosition<f64>,
    /// Whether the pointer has been over the window: until then where it is isn't known,
    /// and the screen's edges don't scroll.
    cursor_known: bool,
    /// Whether the system cursor is hidden for the game's own.
    cursor_hidden: bool,
    /// Screen captures (Print Screen).
    capture: crate::screenshot::Capture,
    /// The window's sides still to take from its display (`fit_window`).
    fit: Option<(Option<u32>, Option<u32>)>,
    /// The window is hidden (behind others, minimized; as the platform says): the game
    /// goes on undrawn.
    occluded: bool,
    /// The window has the keyboard.
    focused: bool,
    /// The app is in the background (Android): its window's surface is gone until it
    /// resumes, and the game steps undrawn.
    suspended: bool,
    /// A frame kept the game waiting while the window was away (`HIDDEN_WAIT`): it is
    /// drawn again from then, or as it shows or takes the keyboard.
    draw_after: Option<Instant>,
    /// The next RedrawRequested only steps the game and the menus (`about_to_wait`).
    update_only: bool,
    /// The performance overlay (F7).
    perf: crate::perf::Perf,
    /// Touch controls (crate::touch).
    touch: crate::touch::Touch,
    /// The device's on-screen keyboard is up (touch: a text box was tapped).
    keyboard_shown: bool,
    /// The share of the window's pixels drawn, and the frame drawn at that size to be
    /// scaled up (`render_scale`).
    scale: f32,
    offscreen: Option<w3_render::gpu::Offscreen>,
    /// When the frame rate was last logged (`--perf-log`).
    perf_logged: Instant,
    perf_frames: u32,
    /// The last step's time (`last`) and when the loop first waited after it: the idle
    /// time is counted from then (`about_to_wait`).
    idle: (Instant, Instant),
}

/// The longest the game goes without a step.  Redraws stop while the window is hidden
/// (Wayland sends no frame callbacks then; a surface's frame can take a second to come),
/// but a network game must go on: its turns, keepalives, and the host's waits on players
/// all run on the game's steps, so a game left behind an Alt+Tab stalls everyone and is
/// dropped.
const IDLE_STEP: std::time::Duration = std::time::Duration::from_millis(50);

/// A frame this slow to come to a window without the keyboard is a hidden window's (X11
/// gives a minimized one a frame a second, saying nothing of its hiding): drawing stops
/// for `HIDDEN_RETRY`, the game stepping undrawn.
const HIDDEN_WAIT: std::time::Duration = std::time::Duration::from_millis(250);
const HIDDEN_RETRY: std::time::Duration = std::time::Duration::from_secs(5);

/// A frame this slow while a game runs is logged with where its time went: the window
/// system's events wait unread meanwhile, and a compositor whose queue to the game fills
/// drops it (Mutter: "WL: error in client communication", the game's "Connection reset
/// by peer").
const SLOW_FRAME: std::time::Duration = std::time::Duration::from_millis(500);

/// Logs a frame that took `SLOW_FRAME` or longer from `start`, with its drawing's
/// `phases` when it was drawn.
fn slow_frame(r: &Running, start: Instant, phases: Option<crate::perf::Phases>) {
    let took = start.elapsed();
    if took < SLOW_FRAME {
        return;
    }
    let Some(s) = r.scene.as_ref() else { return };
    let time = s.game.as_ref().map_or(0.0, |g| g.world.time);
    let ms = |x: f32| x * 1000.0;
    match phases {
        Some(p) => log::warn!("slow frame: {:.0} ms at game time {time:.2} (step {:.0}, acquire {:.0}, render {:.0}, present {:.0} ms)", ms(took.as_secs_f32()), ms(p.update), ms(p.acquire), ms(p.render), ms(p.present)),
        None => log::warn!("slow step: {:.0} ms at game time {time:.2}", ms(took.as_secs_f32())),
    }
}

/// Whether W, A, S, and D pan the camera (as the arrow keys do) rather than type or press
/// the command card's hotkeys: not while chat, a save's name, or the game menu takes the
/// keyboard, and not with Ctrl or Alt held, whose shortcuts (Ctrl+S, Alt+S) keep them.
fn wasd_pans(scene: &Scene) -> bool {
    let typing = scene.hud.as_ref().is_some_and(|h| h.chat.is_some() || h.save_panel.is_some() || h.menu.is_some());
    !typing && !scene.alt_held && !scene.ctrl_held
}

impl Running {
    /// The size the game is drawn at (smaller than the window's with `render_scale`),
    /// which pointer positions are given in.
    fn size(&self) -> (u32, u32) {
        draw_size(&self.gpu, &self.window, self.scale)
    }

    /// Whether the window is not drawn now (`occluded`, `draw_after`).
    fn hidden(&self) -> bool {
        self.suspended || self.occluded || self.draw_after.is_some_and(|t| Instant::now() < t)
    }

    /// Starts the loaded game: the music stops, the menus are kept for afterwards.
    fn start_ready(r: &mut Running) {
        let Some(mut s) = r.ready.take() else { return };
        s.defer_tick = true;
        if let Some(mut a) = r.audio.take() {
            a.stop_music();
            s.audio = Some(a);
        }
        r.scene = Some(s);
        r.glue_saved = r.glue.take();
        if let Some(g) = r.glue_saved.as_mut() {
            g.press_a_key = false;
            let back = g.back;
            g.show(back, &mut r.assets);
        }
    }
}

struct App {
    args: Args,
    data: GameData,
    running: Option<Running>,
    error: Option<anyhow::Error>,
}

pub fn run(args: Args) -> anyhow::Result<()> {
    if args.crash_test {
        panic!("crash test (--crash-test)");
    }
    run_with(args, EventLoop::new()?)
}

/// Runs the game on an event loop made by the caller (an Android activity's).
pub fn run_with(args: Args, event_loop: EventLoop<()>) -> anyhow::Result<()> {
    if let Some(d) = args.userdir.clone() {
        let _ = std::fs::create_dir_all(&d);
        data::set_user_dir(d);
    }
    data::set_extra_maps(args.maps.clone());
    // The game's console keeps its 4:3 shape on a wider screen, with side panels.
    w3_ui::set_hold_aspect(true);
    // A first start with a player's name (or on a touch device) has its profile made.
    let first = args.profile.clone().or_else(|| args.touch.then(|| "Player".to_string()));
    if let Some(name) = first.map(|n| n.chars().take(data::PROFILE_NAME_MAX).collect::<String>()).filter(|n| !n.trim().is_empty()) {
        if data::Profiles::load().entries.is_empty() {
            data::Profiles::choose(&name);
        }
    }
    let dir = data::find_data_dir(args.datadir.as_deref())?;
    let data = GameData::open(&dir, args.classic)?;
    log::info!("game data: {} ({:?})", dir.display(), data.version);
    event_loop.set_control_flow(ControlFlow::Poll);
    crate::lan::set_direct(args.connect.clone());
    w3_game::structupgrade::TOWER_CLONE_BUG.store(args.tower_clone_bug, std::sync::atomic::Ordering::Relaxed);
    let mut app = App { args, data, running: None, error: None };
    event_loop.run_app(&mut app)?;
    match app.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

impl App {
    fn start(&mut self, el: &ActiveEventLoop) -> anyhow::Result<()> {
        let mut attrs = Window::default_attributes().with_title(match self.data.version {
            data::Version::FrozenThrone => "Warcraft III: The Frozen Throne",
            data::Version::ReignOfChaos => "Warcraft III",
        });
        // A window given both sides opens at them; one given fewer takes the rest from its
        // display once it has one (`fit_window`).
        let mut fit = None;
        if self.args.window {
            match (self.args.width, self.args.height) {
                (Some(w), Some(h)) => attrs = attrs.with_inner_size(PhysicalSize::new(w, h)),
                sides => fit = Some(sides),
            }
        } else if !cfg!(target_os = "android") {
            attrs = attrs.with_fullscreen(Some(Fullscreen::Borderless(fullscreen_monitor(el))));
        }
        let window = Arc::new(el.create_window(attrs)?);
        fit_window(&window, &mut fit);
        let scale = render_scale(&self.args, &window);
        let inner = window.inner_size();
        // Android draws with OpenGL ES unless asked for Vulkan: phones' older Vulkan
        // drivers crashed (Adreno 540) or left models out (Adreno 616).
        let backends = if self.args.opengl || (cfg!(target_os = "android") && !self.args.vulkan) {
            wgpu::Backends::GL
        } else if self.args.d3d {
            wgpu::Backends::DX12
        } else {
            wgpu::Backends::PRIMARY
        };
        // (A backend without what the renderer needs is left for the platform's others:
        // Android's OpenGL ES on a Mali GPU for Vulkan.)
        let gpu = match w3_render::Gpu::new(window.clone(), inner.width, inner.height, backends, !self.args.no_vsync) {
            Ok(g) => g,
            Err(e) if backends != wgpu::Backends::PRIMARY => {
                log::warn!("{e:#}; trying the platform's other graphics");
                w3_render::Gpu::new(window.clone(), inner.width, inner.height, wgpu::Backends::PRIMARY, !self.args.no_vsync)?
            }
            Err(e) => return Err(e),
        };
        let mut assets = Assets::new(&gpu.device, &gpu.queue, &self.data);
        let mut audio = Some(w3_audio::Audio::new(self.data.chain.clone()));
        // A map or saved game given with -loadfile is played with the World Editor's test
        // profile, made when missing, which stays chosen (FUN_6f2e2850; not for a replay).
        if self.args.loadfile.as_ref().is_some_and(|p| !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("w3g"))) {
            data::Profiles::choose(data::TEST_PROFILE);
            *self.data.persist.borrow_mut() = data::load_persist(self.data.version, &self.data.chain);
        }
        let mut scene = match &self.args.loadfile {
            // A saved game starts its map with the saved state.
            Some(path) if path.extension().is_some_and(|e| e.eq_ignore_ascii_case(crate::saveload::EXTENSION)) => {
                let save = w3_game::save::read(path)?;
                let map = self.data.map_of_save(&save);
                Some(Scene::load(&gpu.device, &gpu.queue, gpu.config.format, &self.data, &mut assets, &map, inner.width as f32 / inner.height.max(1) as f32, None, Some(save), None)?)
            }
            Some(path) => Some(Scene::load(&gpu.device, &gpu.queue, gpu.config.format, &self.data, &mut assets, path, inner.width as f32 / inner.height.max(1) as f32, None, None, None)?),
            None => None,
        };
        let glue = match scene.as_mut() {
            Some(s) => {
                s.defer_tick = true;
                s.audio = audio.take();
                None
            }
            None => {
                // The glue plays war3skins.txt GlueMusic_V<n>.
                if let (Some(a), Some(music)) = (audio.as_mut(), assets.frames.skin_value("GlueMusic")) {
                    a.play_music(&music, false, 0);
                }
                Some(crate::glue::Glue::new(&gpu.device, &gpu.queue, gpu.config.format, &self.data, &mut assets))
            }
        };
        let mut perf = crate::perf::Perf::new(&gpu.device, &gpu.queue, gpu.config.format);
        perf.shown = self.args.perf;
        crate::perf::zones::enable(self.args.perf_log);
        crate::perf::start_profile();
        if self.args.no_cull {
            // SAFETY: set before the game's threads start.
            unsafe { std::env::set_var("RC3_NO_CULL", "1") };
        }
        if self.args.perf_log {
            // SAFETY: set before the game's threads start; read by the game's step.
            unsafe { std::env::set_var("W3PROF", "1") };
        }
        crate::touch::set_cursor_hidden(self.args.touch);
        crate::stepthread::PIN.store(!self.args.no_pin, std::sync::atomic::Ordering::Relaxed);
        crate::stepthread::pin_to_fast_cores();
        self.running = Some(Running {
            window,
            gpu,
            scene,
            glue,
            glue_saved: None,
            pending: None,
            pending_replay: None,
            scene_sound: None,
            pending_net: None,
            pending_local: None,
            ready: None,
            audio,
            assets,
            last: Instant::now(),
            keys: HashSet::new(),
            cursor: PhysicalPosition::new(0.0, 0.0),
            cursor_known: false,
            cursor_hidden: false, capture: Default::default(),
            fit,
            occluded: false,
            focused: true,
            suspended: false,
            draw_after: None,
            update_only: false,
            perf,
            touch: crate::touch::Touch::new(self.args.touch),
            keyboard_shown: false,
            perf_logged: Instant::now(),
            scale,
            offscreen: None,
            perf_frames: 0,
            idle: (Instant::now(), Instant::now()),
        });
        Ok(())
    }
}

/// The share of the window's pixels the game draws: all of them but on Android, where
/// at most 1080 lines are drawn on the short side (`--render-scale` sets it) and the
/// display scales the frame up: a tablet's 2560 by 1600 cost its GPU more than it has at
/// 60 frames a second.
fn render_scale(args: &Args, window: &Window) -> f32 {
    if !cfg!(target_os = "android") {
        return 1.0;
    }
    let size = window.inner_size();
    let short = size.width.min(size.height).max(1) as f32;
    args.render_scale.unwrap_or(1080.0 / short).clamp(0.3, 1.0)
}

/// The size the game is drawn at (`Running::size`), by its parts.
fn draw_size(gpu: &w3_render::Gpu, window: &Window, scale: f32) -> (u32, u32) {
    if scale >= 1.0 {
        return (gpu.config.width, gpu.config.height);
    }
    let s = scaled(window, scale);
    (s.width, s.height)
}

/// The window's size as drawn (`render_scale`).
fn scaled(window: &Window, scale: f32) -> PhysicalSize<u32> {
    let size = window.inner_size();
    if scale >= 1.0 {
        return size;
    }
    let (w, h) = (((size.width as f32 * scale) as u32).max(2) & !1, ((size.height as f32 * scale) as u32).max(2) & !1);
    PhysicalSize::new(w, h)
}

/// The display to go fullscreen on.  The original takes Windows' primary display.  Elsewhere
/// none is named, so the game opens on the display the user works on: on Wayland, which has
/// no primary display, the compositor puts it on the focused output (sway does); on X11
/// winit takes the display the window is on, first guessed from the pointer.  Naming the
/// first listed display, as before, put the game on a laptop's own screen whichever display
/// the user worked on.
fn fullscreen_monitor(el: &ActiveEventLoop) -> Option<MonitorHandle> {
    if cfg!(windows) {
        el.primary_monitor()
    } else {
        None
    }
}

/// Gives a window the sides it was not given from its display's native size, once the
/// window is on a display: at once on X11 and Windows, and on Wayland once its first frame
/// has shown it on an output.  Returns the new size when it is taken at once.
fn fit_window(window: &Window, fit: &mut Option<(Option<u32>, Option<u32>)>) -> Option<PhysicalSize<u32>> {
    let (w, h) = (*fit)?;
    let native = window.current_monitor()?.size();
    *fit = None;
    window.request_inner_size(PhysicalSize::new(w.unwrap_or(native.width), h.unwrap_or(native.height)))
}

impl App {
    /// Says what touch gestures ask for to the game, as the mouse would (crate::touch).
    fn touch_acts(&mut self, el: &ActiveEventLoop, acts: Vec<crate::touch::Act>) {
        use crate::touch::Act;
        // SAFETY: a placeholder device for the events said for the fingers.
        let device_id = unsafe { winit::event::DeviceId::dummy() };
        let Some(id) = self.running.as_ref().map(|r| r.window.id()) else { return };
        let mouse = |state, button| WindowEvent::MouseInput { device_id, state, button };
        let to = |x: f32, y: f32| WindowEvent::CursorMoved { device_id, position: PhysicalPosition::new(x as f64, y as f64) };
        for a in acts {
            let Some(r) = self.running.as_mut() else { return };
            let size = r.size();
            match a {
                Act::Move(x, y) => self.window_event(el, id, to(x, y)),
                Act::LeftDown => self.window_event(el, id, mouse(ElementState::Pressed, MouseButton::Left)),
                Act::LeftUp => self.window_event(el, id, mouse(ElementState::Released, MouseButton::Left)),
                Act::Right(x, y) => {
                    self.window_event(el, id, to(x, y));
                    self.window_event(el, id, mouse(ElementState::Pressed, MouseButton::Right));
                    self.window_event(el, id, mouse(ElementState::Released, MouseButton::Right));
                }
                Act::Tap(x, y) if r.scene.is_none() && r.glue.is_some() => {
                    self.window_event(el, id, to(x, y));
                    self.window_event(el, id, mouse(ElementState::Pressed, MouseButton::Left));
                    self.window_event(el, id, mouse(ElementState::Released, MouseButton::Left));
                    // A tap on a text box brings up the device's keyboard, one elsewhere
                    // puts it away.
                    let Some(r) = self.running.as_mut() else { return };
                    let text = r.glue.as_ref().is_some_and(|g| g.text_box_under_pointer());
                    if text != r.keyboard_shown {
                        r.keyboard_shown = text;
                        r.window.set_ime_allowed(text);
                    }
                }
                Act::Tap(x, y) => {
                    let order = r.ready.is_none() && r.scene.as_ref().is_some_and(|s| s.tap_orders(x, y, size));
                    if order {
                        let attack = crate::touch::attack_move();
                        let scene = r.scene.as_mut().unwrap();
                        let (x, y) = scene.snap_tap(x, y, size);
                        self.window_event(el, id, to(x, y));
                        let Some(scene) = self.running.as_mut().and_then(|r| r.scene.as_mut()) else { return };
                        if attack {
                            scene.arm_attack_move();
                            self.window_event(el, id, mouse(ElementState::Pressed, MouseButton::Left));
                            self.window_event(el, id, mouse(ElementState::Released, MouseButton::Left));
                        } else {
                            self.window_event(el, id, mouse(ElementState::Pressed, MouseButton::Right));
                            self.window_event(el, id, mouse(ElementState::Released, MouseButton::Right));
                        }
                    } else {
                        // A tap on the world beside a unit takes the unit (a finger is
                        // wider than a pointer; MiniRPG's heroes circle on their ring).
                        let (x, y) = match r.scene.as_ref() {
                            Some(s) if r.ready.is_none() && !s.aiming() && !s.over_console(x, y, size) && !s.over_world_button(x, y, size) => s.snap_tap_unit(x, y, size),
                            _ => (x, y),
                        };
                        self.window_event(el, id, to(x, y));
                        self.window_event(el, id, mouse(ElementState::Pressed, MouseButton::Left));
                        self.window_event(el, id, mouse(ElementState::Released, MouseButton::Left));
                    }
                }
                Act::Wheel(n) => self.window_event(el, id, WindowEvent::MouseWheel { device_id, delta: MouseScrollDelta::LineDelta(0.0, n), phase: winit::event::TouchPhase::Moved }),
                Act::Grab(pts) => {
                    if let Some(s) = r.scene.as_mut() {
                        s.touch_grab(&pts, size);
                    }
                }
                Act::Drag(pts) => {
                    if let Some(s) = r.scene.as_mut() {
                        s.touch_drag(&pts, size);
                    }
                }
                Act::Release => {
                    if let Some(s) = r.scene.as_mut() {
                        s.touch_release();
                    }
                }
            }
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        match self.running.as_mut() {
            None => {
                if let Err(e) = self.start(el) {
                    self.error = Some(e);
                    el.exit();
                }
            }
            // Back from the background (Android): a new surface on the window's new one.
            Some(r) if r.suspended => {
                let size = r.window.inner_size();
                if let Err(e) = r.gpu.recreate_surface(r.window.clone(), size.width, size.height) {
                    log::error!("surface: {e:#}");
                }
                r.suspended = false;
                r.draw_after = None;
            }
            Some(_) => {}
        }
    }

    fn suspended(&mut self, _el: &ActiveEventLoop) {
        if let Some(r) = self.running.as_mut() {
            r.suspended = true;
            r.keys.clear();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(r) = self.running.as_mut() else { return };
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(s) => r.gpu.resize(s.width, s.height),
            WindowEvent::Occluded(hidden) => {
                r.occluded = hidden;
                if !hidden {
                    r.draw_after = None;
                }
            }
            WindowEvent::Focused(true) => {
                r.focused = true;
                r.draw_after = None;
            }
            // Keys let go while the window was away never reach it (Alt+Tab leaves Alt
            // down here, every click then a ping and every hotkey ignored): on losing
            // focus every key is let go, the arrow and turning keys with their events.
            WindowEvent::Focused(false) => {
                r.focused = false;
                if let Some(scene) = r.scene.as_mut() {
                    for (k, code) in [KeyCode::ArrowLeft, KeyCode::ArrowRight, KeyCode::ArrowDown, KeyCode::ArrowUp].into_iter().enumerate() {
                        if r.keys.contains(&code) {
                            scene.arrow_key(k, false);
                        }
                    }
                    for (n, code) in [(1, KeyCode::Insert), (2, KeyCode::Delete)] {
                        if r.keys.contains(&code) {
                            scene.rotate_key(n, false);
                        }
                    }
                }
                r.keys.clear();
            }
            // The system's word on the modifiers outranks the presses seen, which miss
            // any let go elsewhere.
            WindowEvent::ModifiersChanged(m) => {
                let m = m.state();
                for (down, codes) in [(m.alt_key(), [KeyCode::AltLeft, KeyCode::AltRight]), (m.control_key(), [KeyCode::ControlLeft, KeyCode::ControlRight]), (m.shift_key(), [KeyCode::ShiftLeft, KeyCode::ShiftRight])] {
                    if !down {
                        for c in codes {
                            r.keys.remove(&c);
                        }
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                // Android's Back is Escape: it closes a menu or a dialog, opens the game menu.
                if event.logical_key == winit::keyboard::Key::Named(winit::keyboard::NamedKey::BrowserBack) {
                    if event.state == ElementState::Pressed && !event.repeat {
                        if let Some(scene) = r.scene.as_mut() {
                            scene.key('\u{1b}');
                        } else if let Some(glue) = r.glue.as_mut().filter(|g| g.interactive()) {
                            glue.key('\u{1b}', &mut r.assets);
                        }
                    }
                    return;
                }
                if event.state == ElementState::Pressed && r.ready.is_some() {
                    Running::start_ready(r);
                    return;
                }
                if event.state == ElementState::Pressed {
                    if let (Some(scene), Some(text)) = (r.scene.as_mut(), event.text.as_ref()) {
                        // W, A, S, and D pan the camera instead of reaching the command card.
                        let wasd = matches!(event.physical_key, PhysicalKey::Code(KeyCode::KeyW | KeyCode::KeyA | KeyCode::KeyS | KeyCode::KeyD));
                        if !(wasd && wasd_pans(scene)) {
                            // Escape comes through its key code below.
                            for c in text.chars().filter(|&c| c != '\u{1b}') {
                                scene.key(c);
                            }
                        }
                    }
                    if event.physical_key == PhysicalKey::Code(KeyCode::Escape) {
                        if let Some(scene) = r.scene.as_mut() {
                            scene.key('\u{1b}');
                        }
                    }
                    for (k, key) in [KeyCode::F1, KeyCode::F2, KeyCode::F3].into_iter().enumerate() {
                        if event.physical_key == PhysicalKey::Code(key) {
                            if let Some(scene) = r.scene.as_mut() {
                                scene.hero_key(k);
                            }
                        }
                    }
                    if event.physical_key == PhysicalKey::Code(KeyCode::F11) {
                        if let Some(scene) = r.scene.as_mut() {
                            scene.toggle_allies();
                        }
                    }
                    if event.physical_key == PhysicalKey::Code(KeyCode::PrintScreen) {
                        r.capture.requested = true;
                    }
                    // The performance overlay (F11 being the allies' panel), once a press: a
                    // key held repeats, which would turn it off and on again.
                    if event.physical_key == PhysicalKey::Code(KeyCode::F7) && !event.repeat {
                        r.perf.shown = !r.perf.shown;
                    }
                    if event.physical_key == PhysicalKey::Code(KeyCode::F12) {
                        if let Some(scene) = r.scene.as_mut() {
                            scene.open_log();
                        }
                    }
                    if event.physical_key == PhysicalKey::Code(KeyCode::F9) {
                        if let Some(scene) = r.scene.as_mut() {
                            scene.open_quests();
                        }
                    }
                    // Digits: control groups.
                    let digits = [KeyCode::Digit0, KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3, KeyCode::Digit4, KeyCode::Digit5, KeyCode::Digit6, KeyCode::Digit7, KeyCode::Digit8, KeyCode::Digit9];
                    if let Some(n) = digits.iter().position(|&d| event.physical_key == PhysicalKey::Code(d)) {
                        let ctrl = r.keys.contains(&KeyCode::ControlLeft) || r.keys.contains(&KeyCode::ControlRight);
                        let shift = r.keys.contains(&KeyCode::ShiftLeft) || r.keys.contains(&KeyCode::ShiftRight);
                        if let Some(scene) = r.scene.as_mut() {
                            scene.control_group(n, ctrl, shift);
                        }
                    }
                    // The menu keys of UI\HelpStrings.txt.
                    if let (Some(scene), PhysicalKey::Code(code)) = (r.scene.as_mut(), event.physical_key) {
                        let typing = scene.hud.as_ref().is_some_and(|h| h.chat.is_some() || h.save_panel.is_some());
                        let (alt, ctrl) = (scene.alt_held, scene.ctrl_held);
                        if !typing {
                            match code {
                                KeyCode::KeyQ if alt => scene.menu_key("EndGameButton"),
                                KeyCode::KeyO if alt => scene.menu_key("OptionsButton"),
                                KeyCode::KeyS if alt => scene.menu_key("SaveGameButton"),
                                KeyCode::KeyL if alt => scene.menu_key("LoadGameButton"),
                                KeyCode::KeyH if alt => scene.menu_key("HelpButton"),
                                KeyCode::KeyM if ctrl => scene.toggle_sound(true),
                                KeyCode::KeyS if ctrl => scene.toggle_sound(false),
                                KeyCode::KeyC if alt || ctrl => scene.center_on_portrait(),
                                // ~ selects idle workers as F8 does.
                                KeyCode::Backquote => scene.idle_worker_key(),
                                KeyCode::F6 => scene.quick_save(&r.assets.frames.misc_ui),
                                _ => {}
                            }
                        }
                    }
                    if event.physical_key == PhysicalKey::Code(KeyCode::F8) {
                        if let Some(scene) = r.scene.as_mut() {
                            scene.idle_worker_key();
                        }
                    }
                    if event.physical_key == PhysicalKey::Code(KeyCode::F10) {
                        if let Some(scene) = r.scene.as_mut() {
                            scene.open_menu(draw_size(&r.gpu, &r.window, r.scale));
                        }
                    }
                    // An edit box's cursor keys.
                    use crate::editline::EditKey as E;
                    let edit = match event.physical_key {
                        PhysicalKey::Code(KeyCode::ArrowLeft) => Some(E::Left),
                        PhysicalKey::Code(KeyCode::ArrowRight) => Some(E::Right),
                        PhysicalKey::Code(KeyCode::Home) => Some(E::Home),
                        PhysicalKey::Code(KeyCode::End) => Some(E::End),
                        PhysicalKey::Code(KeyCode::Delete) => Some(E::Delete),
                        _ => None,
                    };
                    if let (Some(k), Some(scene)) = (edit, r.scene.as_mut()) {
                        scene.edit_key(k);
                    }
                    if let Some(glue) = r.glue.as_mut().filter(|g| g.interactive()) {
                        // A list's keys (game.dll's FUN_6f090a80 names them).
                        use crate::skirmish::ListKey as L;
                        let edited = edit.is_some_and(|k| glue.edit_key(k, &r.assets));
                        let list = match event.physical_key {
                            _ if edited => None,
                            PhysicalKey::Code(KeyCode::ArrowUp) => Some(L::Up),
                            PhysicalKey::Code(KeyCode::ArrowDown) => Some(L::Down),
                            PhysicalKey::Code(KeyCode::PageUp) => Some(L::PageUp),
                            PhysicalKey::Code(KeyCode::PageDown | KeyCode::Space) => Some(L::PageDown),
                            PhysicalKey::Code(KeyCode::Home) => Some(L::Home),
                            PhysicalKey::Code(KeyCode::End) => Some(L::End),
                            PhysicalKey::Code(KeyCode::Backspace | KeyCode::ArrowLeft) => Some(L::Back),
                            PhysicalKey::Code(KeyCode::ArrowRight) => Some(L::Open),
                            PhysicalKey::Code(KeyCode::Enter | KeyCode::NumpadEnter) => Some(L::Enter),
                            _ => None,
                        };
                        if let Some(k) = list {
                            glue.list_key(k, &r.assets);
                        }
                        if event.physical_key == PhysicalKey::Code(KeyCode::Escape) {
                            glue.key('\u{1b}', &mut r.assets);
                        } else if let Some(text) = event.text.as_ref() {
                            for c in text.chars() {
                                glue.key(c, &mut r.assets);
                            }
                        }
                    }
                }
                if let PhysicalKey::Code(code) = event.physical_key {
                    // The arrow keys are also the player's arrow events, pressed and let go.
                    let arrow = [KeyCode::ArrowLeft, KeyCode::ArrowRight, KeyCode::ArrowDown, KeyCode::ArrowUp].iter().position(|&k| k == code);
                    match event.state {
                        ElementState::Pressed => {
                            if let (Some(k), true, Some(scene)) = (arrow, !r.keys.contains(&code), r.scene.as_mut()) {
                                scene.arrow_key(k, true);
                            }
                            // The camera's keys (CCameraWar3 vf3): Page Up and Page Down
                            // zoom, Insert and Delete turn while held, Backspace goes to
                            // the town halls.
                            if let Some(scene) = r.scene.as_mut().filter(|s| s.hud.as_ref().is_none_or(|h| h.chat.is_none() && h.menu.is_none())) {
                                let repeat = r.keys.contains(&code);
                                match code {
                                    KeyCode::PageUp => scene.zoom_step(true),
                                    KeyCode::PageDown => scene.zoom_step(false),
                                    KeyCode::Insert if !repeat => scene.rotate_key(1, true),
                                    KeyCode::Delete if !repeat => scene.rotate_key(2, true),
                                    KeyCode::Backspace => scene.town_hall_key(),
                                    KeyCode::Numpad7 => scene.use_inventory_slot(0),
                                    KeyCode::Numpad8 => scene.use_inventory_slot(1),
                                    KeyCode::Numpad4 => scene.use_inventory_slot(2),
                                    KeyCode::Numpad5 => scene.use_inventory_slot(3),
                                    KeyCode::Numpad1 => scene.use_inventory_slot(4),
                                    KeyCode::Numpad2 => scene.use_inventory_slot(5),
                                    _ => {}
                                }
                            }
                            r.keys.insert(code);
                        }
                        ElementState::Released => {
                            if let (Some(k), Some(scene)) = (arrow, r.scene.as_mut()) {
                                scene.arrow_key(k, false);
                            }
                            if let Some(scene) = r.scene.as_mut() {
                                match code {
                                    KeyCode::Insert => scene.rotate_key(1, false),
                                    KeyCode::Delete => scene.rotate_key(2, false),
                                    _ => {}
                                }
                            }
                            r.keys.remove(&code);
                        }
                    }
                }
            }
            WindowEvent::Touch(t) => {
                use winit::event::TouchPhase as P;
                let p = (t.location.x as f32 * r.scale, t.location.y as f32 * r.scale);
                let size = r.size();
                let menu = r.scene.is_none();
                let aiming = r.scene.as_ref().is_some_and(|s| s.aiming());
                crate::touch::set_cursor_hidden(true);
                let acts = match t.phase {
                    P::Started => r.touch.down(t.id, p, menu),
                    P::Moved => r.touch.moved(t.id, p, size, menu, aiming),
                    P::Ended => r.touch.up(t.id, false),
                    P::Cancelled => r.touch.up(t.id, true),
                };
                self.touch_acts(el, acts);
            }
            WindowEvent::CursorMoved { position, device_id } => {
                // A real mouse takes the pointer back from the fingers.
                if device_id != unsafe { winit::event::DeviceId::dummy() } && r.touch.last_touch.is_none_or(|t| t.elapsed().as_millis() > 500) && crate::touch::cursor_hidden() {
                    crate::touch::set_cursor_hidden(false);
                }
                r.cursor = position;
                r.cursor_known = true;
                if let Some(glue) = r.glue.as_mut() {
                    let size = draw_size(&r.gpu, &r.window, r.scale);
                    glue.pointer_move(position.x as f32, position.y as f32, size);
                }
                if let Some(scene) = r.scene.as_mut() {
                    let size = draw_size(&r.gpu, &r.window, r.scale);
                    scene.hover(position.x as f32, position.y as f32, size);
                    if let Some(d) = scene.drag.as_mut() {
                        d.1 = (position.x as f32, position.y as f32);
                    }
                    if scene.minimap_held {
                        scene.minimap_drag(position.x as f32, position.y as f32, size);
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if state == ElementState::Pressed && r.ready.is_some() {
                    Running::start_ready(r);
                    return;
                }
                let size = r.size();
                let p = (r.cursor.x as f32, r.cursor.y as f32);
                let shift = r.keys.contains(&KeyCode::ShiftLeft) || r.keys.contains(&KeyCode::ShiftRight);
                if let Some(glue) = r.glue.as_mut().filter(|g| g.interactive()) {
                    match (button, state) {
                        (MouseButton::Left, ElementState::Pressed) => {
                            glue.pointer_down(&mut r.assets);
                        }
                        (MouseButton::Left, ElementState::Released) => {
                            if glue.pointer_up(&mut r.assets).is_some() {
                                if let Some(a) = r.audio.as_mut() {
                                    // UISounds GlueScreenClick on glue buttons.
                                    a.play_label("GlueScreenClick", None);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(scene) = r.scene.as_mut() {
                    match (button, state) {
                        (MouseButton::Left, ElementState::Pressed) => {
                            // (A press on an edit box puts its cursor there.)
                            if !scene.edit_click(p.0, p.1, size, &r.assets.frames) && !scene.left_click(p.0, p.1, size) {
                                scene.drag = Some((p, p));
                            }
                        }
                        (MouseButton::Left, ElementState::Released) => {
                            scene.minimap_held = false;
                            scene.left_release(p.0, p.1, size);
                            if let Some((a, b)) = scene.drag.take() {
                                scene.select(a, b, size, shift);
                            }
                        }
                        (MouseButton::Right, ElementState::Pressed) => scene.command(p.0, p.1, size),
                        _ => {}
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // In notches: a touchpad's pixels are 40 to a notch (provisional, not
                // measured against the original's touchpad deltas).
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                };
                if let Some(scene) = r.scene.as_mut() {
                    scene.zoom(lines);
                } else if let Some(glue) = r.glue.as_mut() {
                    glue.wheel(lines);
                }
            }
            WindowEvent::RedrawRequested => {
                let draw = !std::mem::take(&mut r.update_only) && !r.hidden();
                // The game and the menus draw their own cursor.
                let hide = r.scene.is_some() || r.glue.is_some();
                if hide != r.cursor_hidden {
                    r.window.set_cursor_visible(!hide);
                    r.cursor_hidden = hide;
                }
                let now = Instant::now();
                let dt = (now - r.last).as_secs_f32().min(0.25);
                r.last = now;
                if let Some(scene) = r.scene.as_mut() {
                    // Keyboard and screen-edge scrolling (UI\MiscData.txt [CameraRates]), at
                    // the rates the options set; the options can turn edge scrolling off, and
                    // a pointer not yet seen over the window isn't at an edge.
                    scene.alt_held = r.keys.contains(&KeyCode::AltLeft) || r.keys.contains(&KeyCode::AltRight);
                    scene.shift_held = r.keys.contains(&KeyCode::ShiftLeft) || r.keys.contains(&KeyCode::ShiftRight);
                    scene.ctrl_held = r.keys.contains(&KeyCode::ControlLeft) || r.keys.contains(&KeyCode::ControlRight);
                    let (keys, mouse) = scene.options.scroll_factors();
                    let edges = !scene.options.mousescrolldisable && r.cursor_known && !crate::touch::cursor_hidden();
                    let (w, h) = draw_size(&r.gpu, &r.window, r.scale);
                    let (w, h) = (w as f64, h as f64);
                    let edge = 2.0;
                    let (mut k, mut m) = (glam::Vec2::ZERO, glam::Vec2::ZERO);
                    let key = |c: KeyCode| r.keys.contains(&c);
                    // (Left and Right move the cursor of a line being typed instead.)
                    if scene.hud.as_ref().is_none_or(|h| h.chat.is_none() && h.save_panel.is_none()) {
                        k.x += key(KeyCode::ArrowRight) as i32 as f32 - key(KeyCode::ArrowLeft) as i32 as f32;
                    }
                    k.y += key(KeyCode::ArrowUp) as i32 as f32 - key(KeyCode::ArrowDown) as i32 as f32;
                    if wasd_pans(scene) {
                        k.x += key(KeyCode::KeyD) as i32 as f32 - key(KeyCode::KeyA) as i32 as f32;
                        k.y += key(KeyCode::KeyW) as i32 as f32 - key(KeyCode::KeyS) as i32 as f32;
                    }
                    if edges {
                        m.x += (r.cursor.x >= w - 1.0 - edge) as i32 as f32 - (r.cursor.x <= edge) as i32 as f32;
                        m.y += (r.cursor.y <= edge) as i32 as f32 - (r.cursor.y >= h - 1.0 - edge) as i32 as f32;
                    }
                    scene.scroll_dir = (m.x as i32, m.y as i32);
                    // A step still owed from a frame that was not drawn (a hidden window).
                    scene.run_deferred_tick(|| ());
                    let d = (k * keys + m * mouse) * 3000.0 * dt;
                    if d != glam::Vec2::ZERO {
                        scene.scroll(d.x, d.y);
                    }
                    { let _z = crate::perf::zones::zone("scene.update"); scene.update(dt); }
                    { let _z = crate::perf::zones::zone("audio"); scene.update_audio(&r.assets); }
                    if scene.exit {
                        el.exit();
                        return;
                    }
                    // A saved game chosen in the game menu, or a restart: the map's loading
                    // screen, then the game.
                    // A replay restarts as itself.
                    let restart = std::mem::take(&mut scene.restart_requested).then(|| match scene.playback.as_ref() {
                        Some(p) => crate::glue::GlueAction::PlayReplay(Box::new(p.replay.clone())),
                        None => crate::glue::GlueAction::Restart(std::path::PathBuf::from(&scene.map_path), scene.lobby.clone()),
                    });
                    // LoadGame opens a map archive when its name does not end in .w3z.
                    // A save that cannot load stays in the game with the reason.
                    let mut map_load = None;
                    if let Some(file) = scene.load_requested.take() {
                        if !crate::saveload::is_save(&file) {
                            map_load = Some(crate::glue::GlueAction::Restart(file, None));
                        } else if let Some(text) = crate::saveload::load_error(&self.data, &r.assets.frames, &file) {
                            if let Some(h) = scene.hud.as_mut() {
                                h.unit_message(&text, 0.0, 0.0, 10.0);
                            }
                        } else {
                            scene.load_requested = Some(file);
                        }
                    }
                    if let Some(action) = scene.load_requested.take().map(crate::glue::GlueAction::LoadSave).or(map_load).or(restart) {
                        let mut audio = scene.audio.take();
                        if let Some(a) = audio.as_mut() {
                            a.stop_music();
                        }
                        r.audio = audio;
                        r.scene = None;
                        r.assets.frames.map_strings.clear();
                        r.glue = r.glue_saved.take();
                        if r.glue.is_none() {
                            r.glue = Some(crate::glue::Glue::new(&r.gpu.device, &r.gpu.queue, r.gpu.config.format, &self.data, &mut r.assets));
                        }
                        if let Some(glue) = r.glue.as_mut() {
                            glue.action = Some(action);
                        }
                        return;
                    }
                    // The game's profile changes (campaign progress, saved caches) are kept.
                    let change = scene.change_level.take();
                    let mut scene_score = scene.final_score.take();
                    // A model cinematic the level asked for plays first (PlayModelCinematic,
                    // FUN_6f1e05a0), then what follows.
                    let cinematic = if scene.ended || change.is_some() { scene.game.as_mut().and_then(|g| g.world.model_cinematic.take()) } else { None };
                    let campaign_select = scene.game.as_ref().is_some_and(|g| g.world.force_campaign_select);
                    if scene.ended || change.is_some() {
                        if let Some(g) = scene.game.as_ref() {
                            *self.data.persist.borrow_mut() = g.world.persist.clone();
                            self.data.save_profile();
                        }
                        if let (true, Some(glue)) = (campaign_select, r.glue_saved.as_mut()) {
                            glue.campaigns.open = None;
                        }
                        // DoNotSaveReplay: the game keeps no replay.
                        let keep = scene.game.as_ref().is_none_or(|g| !g.world.no_replay);
                        if let Some(replay) = scene.take_replay().filter(|_| keep) {
                            crate::replays::keep(&replay);
                        }
                    }
                    if let Some(path) = cinematic {
                        let mut audio = scene.audio.take();
                        if let Some(a) = audio.as_mut() {
                            a.stop_music();
                        }
                        r.audio = audio;
                        r.scene = None;
                        r.assets.frames.map_strings.clear();
                        r.glue = r.glue_saved.take();
                        if r.glue.is_none() {
                            r.glue = Some(crate::glue::Glue::new(&r.gpu.device, &r.gpu.queue, r.gpu.config.format, &self.data, &mut r.assets));
                        }
                        if let Some(glue) = r.glue.as_mut() {
                            glue.play_cinematic(path, scene_score.take(), change, &mut r.assets);
                        }
                        return;
                    }
                    if let Some(map) = change {
                        // ChangeLevel: the next mission's loading screen, then the mission.
                        let mut audio = scene.audio.take();
                        if let Some(a) = audio.as_mut() {
                            a.stop_music();
                        }
                        r.audio = audio;
                        r.scene = None;
                        r.assets.frames.map_strings.clear();
                        r.glue = r.glue_saved.take();
                        if r.glue.is_none() {
                            r.glue = Some(crate::glue::Glue::new(&r.gpu.device, &r.gpu.queue, r.gpu.config.format, &self.data, &mut r.assets));
                        }
                        if let Some(glue) = r.glue.as_mut() {
                            // The score screen first when ChangeLevel asks for it.
                            match scene_score.take() {
                                Some(d) => glue.show_score(d, Some(map), &mut r.assets),
                                None => glue.action = Some(crate::glue::GlueAction::Campaign(map)),
                            }
                        }
                        return;
                    }
                    if scene.ended {
                        // Back to the screen the game started from, with the glue music.
                        let mut audio = scene.audio.take();
                        if let (Some(a), Some(music)) = (audio.as_mut(), r.assets.frames.skin_value("GlueMusic")) {
                            a.play_music(&music, false, 0);
                        }
                        r.audio = audio;
                        r.scene = None;
                        r.assets.frames.map_strings.clear();
                        r.glue = r.glue_saved.take();
                        if r.glue.is_none() {
                            r.glue = Some(crate::glue::Glue::new(&r.gpu.device, &r.gpu.queue, r.gpu.config.format, &self.data, &mut r.assets));
                        }
                        if let (Some(glue), Some(d)) = (r.glue.as_mut(), scene_score.take()) {
                            glue.show_score(d, None, &mut r.assets);
                        }
                        return;
                    }
                    { let _z = crate::perf::zones::zone("sync units"); scene.sync_units(&r.gpu.device, &r.gpu.queue, &mut r.assets); }
                    { let _z = crate::perf::zones::zone("sync dests"); scene.sync_destructables(&r.gpu.device, &r.gpu.queue, &mut r.assets); }
                    { let _z = crate::perf::zones::zone("sync items"); scene.sync_items(&r.gpu.device, &r.gpu.queue, &mut r.assets); }
                }
                let size = r.size();
                // The glue's requests: quitting or starting a game.
                if let Some(glue) = r.glue.as_mut() {
                    glue.display = size;
                    glue.update(dt, &mut r.assets);
                    let anim_sounds = std::mem::take(&mut glue.anim_sounds);
                    if let Some(a) = r.audio.as_mut() {
                        let (sound, music) = glue.options.volumes();
                        a.set_volumes(sound, music);
                        if std::mem::take(&mut glue.stop_scene_sound) {
                            if let Some(id) = r.scene_sound.take() {
                                a.stop(id);
                            }
                        }
                        for label in glue.sounds.drain(..) {
                            r.scene_sound = a.play_label(&label, None);
                        }
                        // (Not the scene's sound: a cinematic's end must not stop them.)
                        // Each plays on the dashboard's pages too (while this computer's
                        // lobby serves them): the same file this computer plays.
                        for s in glue.chat_sounds.drain(..) {
                            if let Some(page) = crate::chatsound::play(a, s) {
                                crate::tddash::lobby_sound(page);
                            }
                        }
                        // The lobby's /play and /sounds take the game's labels; the
                        // soundboard's nuke and scream are the program's own files.
                        if !glue.lan.has_sound_labels() {
                            glue.lan.set_sound_labels(a.labels());
                            crate::chatsound::register_files(a);
                        }
                        for code in anim_sounds {
                            let code = String::from_utf8_lossy(&code).to_ascii_uppercase();
                            if let Some(label) = a.anim_lookups.get(&code).cloned() {
                                a.play_label(&label, None);
                            }
                        }
                        a.update([0.0; 3]);
                    }
                    match glue.action.take() {
                        Some(crate::glue::GlueAction::Quit) => {
                            el.exit();
                            return;
                        }
                        Some(crate::glue::GlueAction::Play(path, slots, flags)) => {
                            // Draw the loading screen first; the map loads next frame.
                            self.data.campaign_game.set(false);
                            self.data.setup_flags.set(flags);
                            // A game played alone is seeded as the original's setup seeds
                            // one: by its milliseconds since the computer started.
                            self.data.setup_seed.set(crate::data::tick_count());
                            glue.show_loading(&mut r.assets);
                            r.pending = Some((path, Some(slots), None));
                        }
                        Some(crate::glue::GlueAction::Campaign(map)) => {
                            self.data.campaign_game.set(true);
                            glue.skirmish.summary = crate::skirmish::summarize_from(&self.data.chain, &map);
                            glue.show_loading(&mut r.assets);
                            r.pending = Some((std::path::PathBuf::from(map), None, None));
                        }
                        Some(crate::glue::GlueAction::Restart(path, slots)) => {
                            let map = path.to_string_lossy().to_string();
                            glue.skirmish.summary = if path.is_file() { crate::skirmish::summarize_path(&path) } else { crate::skirmish::summarize_from(&self.data.chain, &map) };
                            glue.show_loading(&mut r.assets);
                            r.pending = Some((path, slots, None));
                        }
                        Some(crate::glue::GlueAction::LoadSave(file)) => {
                            match w3_game::save::read(&file) {
                                Ok(save) => {
                                    let map = save.map.clone();
                                    let path = self.data.map_of_save(&save);
                                    // (A campaign's mission is a map inside the game's
                                    // archives, as its save names it: read, the original's
                                    // save of NightElfX01, Maps\FrozenThrone\Campaign\.)
                                    self.data.campaign_game.set(!path.is_file() && self.data.chain.contains(&map));
                                    glue.skirmish.summary = if path.is_file() { crate::skirmish::summarize_path(&path) } else { crate::skirmish::summarize_from(&self.data.chain, &map) };
                                    glue.show_loading(&mut r.assets);
                                    r.pending = Some((path, None, Some(save)));
                                }
                                Err(e) => log::error!("loading {}: {e:#}", file.display()),
                            }
                        }
                        Some(crate::glue::GlueAction::WatchReplay(file)) => match std::fs::read(&file).map_err(anyhow::Error::from).and_then(|b| w3_game::replay::Replay::parse(&b)) {
                            Ok(replay) => glue.action = Some(crate::glue::GlueAction::PlayReplay(Box::new(replay))),
                            Err(e) => log::error!("replay {}: {e:#}", file.display()),
                        },
                        Some(crate::glue::GlueAction::PlayNet(path, slots, role, speed, flags)) => {
                            self.data.campaign_game.set(false);
                            self.data.setup_flags.set(flags);
                            glue.skirmish.summary = crate::skirmish::summarize_path(&path);
                            glue.show_loading(&mut r.assets);
                            r.pending = Some((path, Some(slots), None));
                            r.pending_net = role.borrow_mut().take().map(|r| (r, speed));
                            self.data.setup_seed.set(r.pending_net.as_ref().map_or(0, |n| n.0.seed));
                        }
                        // (This computer's copy, its map started with the lobby's setup,
                        // seeded from the slot table as a new network game, then loaded.)
                        Some(crate::glue::GlueAction::PlayNetSave(path, bytes, lobby, role, speed, me)) => match w3_game::save::parse(&bytes) {
                            Ok(load) => {
                                self.data.campaign_game.set(false);
                                glue.skirmish.summary = crate::skirmish::summarize_path(&path);
                                glue.show_loading(&mut r.assets);
                                r.pending = Some((path, Some(lobby), Some(load)));
                                r.pending_net = role.borrow_mut().take().map(|r| (r, speed));
                                self.data.setup_seed.set(r.pending_net.as_ref().map_or(0, |n| n.0.seed));
                                r.pending_local = Some(me);
                            }
                            Err(e) => log::error!("loading the network game: {e:#}"),
                        },
                        Some(crate::glue::GlueAction::PlayReplay(replay)) => {
                            match Ok::<_, anyhow::Error>(*replay) {
                                Ok(replay) => {
                                    self.data.campaign_game.set(replay.campaign);
                                    // The original's replays name the map from the game's folder.
                                    let path = std::path::PathBuf::from(&replay.map);
                                    let path = if path.is_file() { path } else { Some(self.data.dir.join(replay.map.replace('\\', "/"))).filter(|p| p.is_file()).or_else(|| crate::data::extra_map_file(&replay.map)).unwrap_or(path) };
                                    glue.skirmish.summary = if path.is_file() { crate::skirmish::summarize_path(&path) } else { crate::skirmish::summarize_from(&self.data.chain, &replay.map) };
                                    glue.show_loading(&mut r.assets);
                                    r.pending = Some((path, None, None));
                                    r.pending_replay = Some(replay);
                                }
                                Err(e) => log::error!("replay: {e:#}"),
                            }
                        }
                        None if r.pending.is_some() => {
                            let (path, slots, restore) = r.pending.take().unwrap();
                            let aspect = size.0 as f32 / size.1.max(1) as f32;
                            let replay = r.pending_replay.take();
                            match Scene::load(&r.gpu.device, &r.gpu.queue, r.gpu.config.format, &self.data, &mut r.assets, &path, aspect, slots.as_deref(), restore, replay) {
                                Ok(mut s) => {
                                    // The map's tileset forgot the textures made at run
                                    // time (TextureCache::set_tileset), the map preview
                                    // among them: the glue makes it again when it next
                                    // draws (the loading screen, or the screen the game
                                    // goes back to).
                                    glue.skirmish.preview_dirty = true;
                                    // A loaded network game: each computer plays its own
                                    // player.
                                    if let (Some(me), Some(g)) = (r.pending_local.take(), s.game.as_mut()) {
                                        g.world.local_player = me;
                                    }
                                    if let Some((role, speed)) = r.pending_net.take() {
                                        s.start_net(role, speed);
                                    }
                                    if self.data.campaign_game.get() {
                                        // Campaign missions wait on their loading screen for a
                                        // key (LOADING_PRESS_A_KEY).
                                        glue.loading_done(&mut r.assets);
                                        r.ready = Some(s);
                                    } else {
                                        r.ready = Some(s);
                                        Running::start_ready(r);
                                        return;
                                    }
                                }
                                Err(e) => log::error!("loading {}: {e:#}", path.display()),
                            }
                        }
                        None => {}
                    }
                }
                if !draw {
                    slow_frame(r, now, None);
                    return;
                }
                let mut phases = crate::perf::Phases { update: now.elapsed().as_secs_f32(), ..Default::default() };
                let asked = Instant::now();
                let frame = match r.gpu.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
                    // A hidden window's frame: none, the surface as it is, and no more
                    // tries for a while.
                    wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                        r.draw_after = Some(Instant::now() + HIDDEN_RETRY);
                        return;
                    }
                    _ => {
                        r.gpu.resize(r.gpu.config.width, r.gpu.config.height);
                        return;
                    }
                };
                phases.acquire = asked.elapsed().as_secs_f32();
                if !r.focused && asked.elapsed() >= HIDDEN_WAIT {
                    r.draw_after = Some(Instant::now() + HIDDEN_RETRY);
                }
                let acquired = Instant::now();
                let frame_view = frame.texture.create_view(&Default::default());
                // Drawn smaller and scaled up (`render_scale`): into a frame of its own.
                if r.scale < 1.0 && r.offscreen.as_ref().is_none_or(|o| o.size != size) {
                    r.offscreen = Some(w3_render::gpu::Offscreen::new(&r.gpu, size));
                } else if r.scale >= 1.0 {
                    r.offscreen = None;
                }
                let view = r.offscreen.as_ref().map_or_else(|| frame_view.clone(), |o| o.color.clone());
                let depth = r.offscreen.as_ref().map_or_else(|| r.gpu.depth.clone(), |o| o.depth.clone());
                let mut enc = r.gpu.device.create_command_encoder(&Default::default());
                let mut prep = None;
                let overlay: Vec<w3_ui::Draw> = r.capture.overlay(&r.assets.frames).into_iter().collect();
                if let Some(glue) = r.glue.as_mut() {
                    glue.overlay = overlay;
                    glue.render(&r.gpu.device, &r.gpu.queue, &mut enc, &view, &depth, size, &mut r.assets);
                } else if let Some(scene) = r.scene.as_mut() {
                    scene.overlay = overlay;
                    { let _z = crate::perf::zones::zone("scene.render"); prep = Some(scene.render_prepare(&r.gpu.device, &r.gpu.queue, size, &mut r.assets)); }
                } else {
                    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("clear"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        ..Default::default()
                    });
                }
                // (The overlay's game figures read before the game steps beside the drawing.)
                let perf_game = r.perf.shown.then(|| r.scene.as_ref().and_then(|s| {
                    let g = s.game.as_ref()?;
                    let units = g.world.handles.iter().filter(|(_, o)| matches!(o, w3_game::types::Obj::Unit(u) if !u.dead)).count();
                    let net = s.net.as_ref().map(|n| (matches!(n.role.link, crate::net::Link::Host(_)), n.queue.len(), n.played, n.lagging().len()));
                    Some(crate::perf::GameInfo { time: g.world.time, speed: g.world.game_speed, units, net })
                })).flatten();
                // The frame is drawn and goes to the display while a game played alone takes its
                // step on a second thread (`Scene::with_step_beside`); what the drawing reads of
                // the game was gathered above (`Scene::render_prepare`).
                let after = |scene: Option<&mut Scene>| {
                if let (Some(scene), Some(p)) = (scene, prep) {
                    let _z = crate::perf::zones::zone("scene.encode");
                    scene.render_encode(p, &r.gpu.device, &r.gpu.queue, &mut enc, &view, &depth, size, &mut r.assets);
                }
                if let Some(o) = r.offscreen.as_ref() {
                    o.blit(&mut enc, &frame_view);
                }
                let view = frame_view;
                let size = (r.gpu.config.width, r.gpu.config.height);
                // A requested capture copies the frame out before it is shown.
                let capture = std::mem::take(&mut r.capture.requested).then(|| {
                    let (w, h) = size;
                    let stride = (w * 4).div_ceil(256) * 256;
                    let buf = r.gpu.device.create_buffer(&wgpu::BufferDescriptor { label: Some("capture"), size: (stride * h) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
                    let ok = r.gpu.config.usage.contains(wgpu::TextureUsages::COPY_SRC);
                    if ok {
                        enc.copy_texture_to_buffer(
                            frame.texture.as_image_copy(),
                            wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(h) } },
                            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                        );
                    }
                    (buf, stride, ok)
                });
                // The performance overlay, over all of it but kept out of captures.
                if r.perf.shown {
                    let game = perf_game;
                    let adapter = r.gpu.adapter.get_info();
                    let refresh = r.window.current_monitor().and_then(|m| m.refresh_rate_millihertz());
                    let info = crate::perf::Info { adapter: &adapter, present_mode: r.gpu.config.present_mode, size, refresh, game };
                    r.perf.draw(&r.gpu.device, &r.gpu.queue, &mut enc, &view, &info);
                }

                { let _z = crate::perf::zones::zone("submit"); r.gpu.queue.submit([enc.finish()]); }
                if let Some((buf, stride, ok)) = capture {
                    let (w, h) = size;
                    let bgra = matches!(r.gpu.config.format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb);
                    let pixels = ok
                        .then(|| {
                            buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
                            r.gpu.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
                            let data = buf.slice(..).get_mapped_range().ok()?;
                            let mut px = Vec::with_capacity((w * h * 4) as usize);
                            for row in 0..h {
                                let s = (row * stride) as usize;
                                px.extend_from_slice(&data[s..s + (w * 4) as usize]);
                            }
                            Some(px)
                        })
                        .flatten();
                    r.capture.save(&r.assets.frames, pixels.as_deref(), w, h, bgra);
                }
                phases.render = acquired.elapsed().as_secs_f32();
                let presenting = Instant::now();
                r.window.pre_present_notify();
                r.gpu.queue.present(frame);
                phases.present = presenting.elapsed().as_secs_f32();
                };
                match r.scene.as_mut() {
                    Some(scene) => scene.with_step_beside(|s| after(Some(s))),
                    None => after(None),
                }
                r.perf.frame(now, phases);
                r.perf_frames += 1;
                if self.args.perf_log && r.perf_logged.elapsed().as_secs() >= 5 {
                    r.perf_logged = Instant::now();
                    let units = r.scene.as_ref().and_then(|s| s.game.as_ref()).map_or(0, |g| g.world.handles.iter().filter(|(_, o)| matches!(o, w3_game::types::Obj::Unit(u) if !u.dead)).count());
                    log::info!("{} ({}x{}, {} units)", r.perf.log_line(), r.gpu.config.width, r.gpu.config.height, units);
                    let [d, p, t, b] = w3_render::counts::take();
                    let n = r.perf_frames.max(1);
                    log::info!("zones: {}; per frame {} draws, {} pipelines, {} textures, {} buffers", crate::perf::zones::line(r.perf_frames), d / n, p / n, t / n, b / n);
                    r.perf_frames = 0;
                }
                slow_frame(r, now, Some(phases));
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let Some(r) = self.running.as_mut() else { return };
        // In a game the keyboard is up while a line is being typed on a touch screen (a
        // saved game's name, a chat message), and goes away with it.
        if let Some(s) = r.scene.as_ref() {
            let want = crate::touch::cursor_hidden() && s.wants_keyboard();
            if want != r.keyboard_shown {
                r.keyboard_shown = want;
                r.window.set_ime_allowed(want);
            }
        }
        crate::touch::set_keyboard_shown(r.keyboard_shown && r.scene.is_some());
        if let Some(s) = fit_window(&r.window, &mut r.fit) {
            r.gpu.resize(s.width, s.height);
        }
        // The camera fingers' moves of this round of events, as one.
        let acts = r.touch.frame();
        if !acts.is_empty() {
            self.touch_acts(el, acts);
        }
        let Some(r) = self.running.as_mut() else { return };
        // A finger held still: a long press, where it means something (a group button
        // takes the selection; a command button is right-clicked, its autocast toggled).
        if let Some(p) = r.touch.held() {
            let size = r.size();
            match r.scene.as_mut().filter(|_| r.ready.is_none()).and_then(|s| s.long_press(p.0, p.1, size)) {
                Some(true) => r.touch.take_long_press(),
                Some(false) => {
                    r.touch.take_long_press();
                    self.touch_acts(el, vec![crate::touch::Act::Right(p.0, p.1)]);
                }
                None => {}
            }
        }
        let Some(r) = self.running.as_mut() else { return };
        // No redraw for `IDLE_STEP`: the window is hidden, and the game steps undrawn.
        // Counted from the loop's first wait after a step, not from the step's start: a
        // shown window's frame that takes longer than `IDLE_STEP` is no idle time, and a
        // step after each such frame would double a slow game's work.
        if r.idle.0 != r.last {
            r.idle = (r.last, Instant::now());
        }
        // An Android app in the background: a game played alone waits (the system may
        // keep the process for hours, and a game going on unseen drains the battery); a
        // network game goes on, slowly, for the others.
        let network = r.scene.as_ref().is_some_and(|s| s.net.is_some());
        if r.suspended && !network {
            el.set_control_flow(ControlFlow::Wait);
            return;
        }
        el.set_control_flow(if r.suspended { ControlFlow::WaitUntil(Instant::now() + IDLE_STEP) } else { ControlFlow::Poll });
        if r.idle.1.elapsed() >= IDLE_STEP {
            r.update_only = true;
            let id = r.window.id();
            self.window_event(el, id, WindowEvent::RedrawRequested);
        }
        let Some(r) = self.running.as_mut() else { return };
        // A hidden window's redraws would come at once, unthrottled by its display.
        if !r.hidden() {
            r.window.request_redraw();
        }
    }
}
