//! Touch controls.  Warcraft III has none, so the gestures are ours, and all but the
//! camera are said as the mouse:
//!
//! | Gesture | What it does |
//! |---|---|
//! | tap, a unit of the player's selected (not a structure), nothing aimed | orders it there, as a right click; with Attack-Move on, an attack-move; a tap a little off a unit takes the unit |
//! | tap, otherwise | a left click: selects, aims the armed order, presses a button |
//! | one finger dragged | a selection box; with an order armed the aim follows the finger and the lift clicks; on a menu, the left button held |
//! | two fingers | move and zoom the map, each finger holding its point of the ground |
//! | two fingers tapped | a right click at the first |
//! | a finger held still on a command button | a right click on it (autocast on or off) |
//! | a group button tapped | an empty one takes the selection; one with units selects them, and when they are the selection already the camera goes to them |
//! | a group button held | it takes the selection |
//!
//! `Touch` only reads the fingers; `app` says what each gesture is to the game.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// The drawn cursor is hidden (a finger is the pointer), but for an armed order's aim.
static HIDE_CURSOR: AtomicBool = AtomicBool::new(false);

/// Taps that order the selection make it attack-move (the Attack-Move touch button).
static ATTACK_MOVE: AtomicBool = AtomicBool::new(false);

/// The device's on-screen keyboard is up (in a game: the save name or the chat line).
static KEYBOARD: AtomicBool = AtomicBool::new(false);

pub fn keyboard_shown() -> bool {
    KEYBOARD.load(Ordering::Relaxed)
}

pub fn set_keyboard_shown(shown: bool) {
    KEYBOARD.store(shown, Ordering::Relaxed);
}

pub fn attack_move() -> bool {
    ATTACK_MOVE.load(Ordering::Relaxed)
}

pub fn toggle_attack_move() {
    ATTACK_MOVE.fetch_xor(true, Ordering::Relaxed);
}

/// The touch console's buttons, for what a keyboard and mouse do otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    AttackMove,
    Deselect,
    ResetCamera,
    /// A unit group (0 to 3: the control groups 1 to 4).
    Group(u8),
}

/// The touch unit groups.
pub const GROUPS: usize = 4;

impl Button {
    /// The button's icon (a group's is its units').
    pub fn icon(self) -> &'static str {
        match self {
            Button::AttackMove => "ReplaceableTextures\\CommandButtons\\BTNAttack.blp",
            Button::Deselect => "ReplaceableTextures\\CommandButtons\\BTNCancel.blp",
            Button::ResetCamera => "ReplaceableTextures\\CommandButtons\\BTNSpy.blp",
            Button::Group(_) => "",
        }
    }
}

/// Where the touch buttons go in interface units, for an interface `width` wide whose 4:3
/// area is `root`: Attack-Move, Deselect and Reset Camera in the lower right corner, the
/// unit groups in the lower left, in rows across the side panels as far as they are
/// wide (the groups two to a row); with no room beside the console, in columns at the
/// screen's edges above it.
pub fn button_rects(width: f32, root: w3_ui::Rect) -> Vec<(Button, w3_ui::Rect)> {
    const SIZE: f32 = 0.048;
    const GAP: f32 = 0.012;
    const STEP: f32 = SIZE + GAP;
    let side = root.x0;
    let fit = ((side - GAP) / STEP).floor().max(0.0) as usize;
    // Above the console when the panels are too narrow for a button.
    let bottom = if fit == 0 { 0.176 + GAP } else { 0.016 };
    // (On the left above the console, over the idle worker button: its top 0.209,
    // `Hud::idle_worker_rect`.)
    let bottom_left = if fit == 0 { 0.209 + GAP } else { bottom };
    // A button `col` cells in from the edge and `row` up from the bottom one.
    let cell = |col: usize, row: usize, right: bool| {
        let cx = if right { width - GAP - SIZE / 2.0 - col as f32 * STEP } else { GAP + SIZE / 2.0 + col as f32 * STEP };
        let cy = if right { bottom } else { bottom_left } + SIZE / 2.0 + row as f32 * STEP;
        w3_ui::Rect { x0: cx - SIZE / 2.0, x1: cx + SIZE / 2.0, y0: cy - SIZE / 2.0, y1: cy + SIZE / 2.0 }
    };
    let mut out = Vec::new();
    // Attack-Move, the one most used, in the corner itself, the others filling the
    // bottom row inwards, then the rows above.
    let right = [Button::AttackMove, Button::Deselect, Button::ResetCamera];
    let cols = fit.clamp(1, right.len());
    for (k, b) in right.into_iter().enumerate() {
        out.push((b, cell(k % cols, k / cols, true)));
    }
    // The groups read from the top left: 1 2 over 3 4.
    let cols = fit.clamp(1, 2);
    let rows = GROUPS.div_ceil(cols);
    for k in 0..GROUPS {
        out.push((Button::Group(k as u8), cell(k % cols, rows - 1 - k / cols, false)));
    }
    out
}

/// The upper button bar's buttons as a finger hits them: much taller (down into the
/// world) and a little wider than drawn.
pub fn upper_target(r: w3_ui::Rect) -> w3_ui::Rect {
    w3_ui::Rect { x0: r.x0 - 0.004, x1: r.x1 + 0.004, y0: r.y0 - 0.032, y1: r.y1 + 0.01 }
}

/// The camera distance for two fingers `spread` apart that held the ground `spread0`
/// apart at `dist0`, within `range`, and whether the range's end stopped it.
pub fn pinch_distance(dist0: f32, spread0: f32, spread: f32, range: (f32, f32)) -> (f32, bool) {
    let d = dist0 * spread0.max(1.0) / spread.max(1.0);
    let held = d.clamp(range.0, range.1);
    if held.is_finite() { (held, held != d) } else { (range.1, true) }
}

/// The camera's coordinate on one axis going from `cur` to `want` where the bounds (with
/// the fingers' margin) put it at `bound`: as far as the bound, but never farther out than
/// it is (a camera already past the bound is not pulled back).
pub fn no_farther(cur: f32, want: f32, bound: f32) -> f32 {
    if want < bound {
        want.max(cur.min(bound))
    } else if want > bound {
        want.min(cur.max(bound))
    } else {
        want
    }
}

pub fn cursor_hidden() -> bool {
    HIDE_CURSOR.load(Ordering::Relaxed)
}

/// Touch controls on or off: the cursor hides with them (a mouse or key brings it back).
pub fn set_cursor_hidden(hide: bool) {
    HIDE_CURSOR.store(hide, Ordering::Relaxed);
}

/// What a finger gesture asks for, in screen pixels.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// The pointer goes there.
    Move(f32, f32),
    LeftDown,
    LeftUp,
    /// A tap: what it is depends on the game (`app`).
    Tap(f32, f32),
    /// A right click at the point.
    Right(f32, f32),
    /// Menus: the wheel, in notches.
    Wheel(f32),
    /// The camera takes hold of the ground under these fingers, follows them, lets go.
    Grab(Vec<(f32, f32)>),
    Drag(Vec<(f32, f32)>),
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    Idle,
    /// One finger down, not yet moved: a tap, or the start of a drag or of two fingers.
    Pending,
    /// One finger dragging with the left button held (a selection box, a menu's slider).
    Drag,
    /// One finger dragging an armed order's aim; the lift clicks.
    Aim,
    /// Two fingers on the camera (or the one left of them).
    Camera,
    /// Two fingers on a menu: the wheel.
    Wheel,
    /// One finger held still past `LONG_PRESS` on what takes a long press: its lift
    /// does nothing more.
    Held,
}

/// How long a finger stays still for a long press.
pub const LONG_PRESS: std::time::Duration = std::time::Duration::from_millis(450);

struct Finger {
    id: u64,
    start: (f32, f32),
    pos: (f32, f32),
    at: Instant,
}

pub struct Touch {
    /// Touch controls are on: the touch buttons show, and the cursor hides.
    pub enabled: bool,
    fingers: Vec<Finger>,
    mode: Mode,
    /// The second finger came down: when both lift without moving, a right click.
    two_tap: bool,
    camera_moved: bool,
    /// The camera fingers moved since the last `frame`: one `Drag` for all of them (a
    /// screen says each finger's move apart, and the camera held between one finger's
    /// and the other's saw a pinch where there was a pan).
    drag_due: bool,
    wheel_y: f32,
    pub last_touch: Option<Instant>,
    /// The pending finger's long press was offered (`held`).
    offered: bool,
}

impl Touch {
    pub fn new(enabled: bool) -> Touch {
        Touch { enabled, fingers: Vec::new(), mode: Mode::Idle, two_tap: false, camera_moved: false, drag_due: false, wheel_y: 0.0, last_touch: None, offered: false }
    }

    /// How far a finger moves before a tap is a drag: 2.5% of the screen's short side.
    fn slop(size: (u32, u32)) -> f32 {
        size.0.min(size.1) as f32 * 0.025
    }

    fn points(&self) -> Vec<(f32, f32)> {
        self.fingers.iter().take(2).map(|f| f.pos).collect()
    }

    /// A finger came down.  `menu`: a menu takes the fingers (no camera); `aiming`: an
    /// order is armed.
    pub fn down(&mut self, id: u64, p: (f32, f32), menu: bool) -> Vec<Act> {
        self.enabled = true;
        self.last_touch = Some(Instant::now());
        let mut out = self.frame();
        self.fingers.retain(|f| f.id != id);
        self.fingers.push(Finger { id, start: p, pos: p, at: Instant::now() });
        out.extend(self.down_acts(p, menu));
        out
    }

    fn down_acts(&mut self, p: (f32, f32), menu: bool) -> Vec<Act> {
        match self.fingers.len() {
            1 => {
                self.mode = Mode::Pending;
                self.offered = false;
                self.two_tap = false;
                vec![Act::Move(p.0, p.1)]
            }
            2 => {
                let mut out = Vec::new();
                match self.mode {
                    // A box or a slider held: it ends where it is.
                    Mode::Drag => out.push(Act::LeftUp),
                    Mode::Aim => {}
                    _ => {}
                }
                self.two_tap = self.mode == Mode::Pending;
                self.camera_moved = false;
                if menu {
                    self.mode = Mode::Wheel;
                    self.wheel_y = (self.fingers[0].pos.1 + p.1) / 2.0;
                } else {
                    self.mode = Mode::Camera;
                    out.push(Act::Grab(self.points()));
                }
                out
            }
            _ => Vec::new(),
        }
    }

    pub fn moved(&mut self, id: u64, p: (f32, f32), size: (u32, u32), menu: bool, aiming: bool) -> Vec<Act> {
        let Some(k) = self.fingers.iter().position(|f| f.id == id) else { return Vec::new() };
        self.fingers[k].pos = p;
        let slop = Self::slop(size);
        match self.mode {
            Mode::Pending => {
                let s = self.fingers[k].start;
                if (p.0 - s.0).hypot(p.1 - s.1) < slop {
                    return Vec::new();
                }
                if aiming && !menu {
                    self.mode = Mode::Aim;
                    vec![Act::Move(p.0, p.1)]
                } else {
                    self.mode = Mode::Drag;
                    vec![Act::Move(s.0, s.1), Act::LeftDown, Act::Move(p.0, p.1)]
                }
            }
            Mode::Drag | Mode::Aim => vec![Act::Move(p.0, p.1)],
            Mode::Camera if k < 2 => {
                let f = &self.fingers[k];
                if (p.0 - f.start.0).hypot(p.1 - f.start.1) >= slop {
                    self.camera_moved = true;
                }
                if self.camera_moved || self.fingers.len() == 1 {
                    self.two_tap = false;
                    self.drag_due = true;
                }
                Vec::new()
            }
            Mode::Wheel if k < 2 => {
                let y = self.fingers.iter().take(2).map(|f| f.pos.1).sum::<f32>() / 2.0;
                let step = slop * 2.0;
                let notches = ((y - self.wheel_y) / step).trunc();
                if notches != 0.0 {
                    self.two_tap = false;
                    self.wheel_y += notches * step;
                    // Fingers moving down bring the list's top into view (the wheel up).
                    vec![Act::Wheel(notches)]
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    }

    /// A finger held still on one spot for `LONG_PRESS`, once per press: where it is.  The
    /// caller says whether a long press means something there (`take_long_press`).
    pub fn held(&mut self) -> Option<(f32, f32)> {
        let f = self.fingers.first().filter(|f| self.mode == Mode::Pending && self.fingers.len() == 1 && !self.offered && f.at.elapsed() >= LONG_PRESS)?;
        self.offered = true;
        Some(f.pos)
    }

    /// The long press offered was taken: the finger's lift is no tap.
    pub fn take_long_press(&mut self) {
        self.mode = Mode::Held;
    }

    /// The fingers' moves since the last frame, said once: the camera's `Drag`.
    pub fn frame(&mut self) -> Vec<Act> {
        if std::mem::take(&mut self.drag_due) && self.mode == Mode::Camera && !self.fingers.is_empty() {
            vec![Act::Drag(self.points())]
        } else {
            Vec::new()
        }
    }

    pub fn up(&mut self, id: u64, cancelled: bool) -> Vec<Act> {
        let Some(k) = self.fingers.iter().position(|f| f.id == id) else { return Vec::new() };
        // The moves not yet said go first, with the finger still down.
        let mut pending = self.frame();
        let f = self.fingers.remove(k);
        let first = if k == 0 { f.start } else { self.fingers.first().map_or(f.start, |g| g.start) };
        let p = f.pos;
        let out = match self.mode {
            Mode::Pending if !cancelled => vec![Act::Tap(p.0, p.1)],
            Mode::Drag => vec![Act::Move(p.0, p.1), Act::LeftUp],
            Mode::Aim if !cancelled => vec![Act::Move(p.0, p.1), Act::LeftDown, Act::LeftUp],
            Mode::Camera | Mode::Wheel => {
                if self.fingers.is_empty() {
                    let mut out = vec![Act::Release];
                    if self.two_tap && !cancelled {
                        out.push(Act::Right(first.0, first.1));
                    }
                    out
                } else if self.mode == Mode::Camera && k < 2 {
                    // The finger left holds the ground on its own (it is no tap), or with
                    // a third that was down, which takes the lifted one's place.
                    vec![Act::Grab(self.points())]
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        };
        if self.fingers.is_empty() {
            self.mode = Mode::Idle;
        }
        pending.extend(out);
        pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (1600, 900);

    #[test]
    fn tap() {
        let mut t = Touch::new(true);
        t.down(1, (100.0, 100.0), false);
        assert!(t.moved(1, (103.0, 101.0), SIZE, false, false).is_empty());
        assert_eq!(t.up(1, false), vec![Act::Tap(103.0, 101.0)]);
    }

    #[test]
    fn drag_is_a_box() {
        let mut t = Touch::new(true);
        t.down(1, (100.0, 100.0), false);
        assert_eq!(t.moved(1, (200.0, 200.0), SIZE, false, false), vec![Act::Move(100.0, 100.0), Act::LeftDown, Act::Move(200.0, 200.0)]);
        assert_eq!(t.up(1, false), vec![Act::Move(200.0, 200.0), Act::LeftUp]);
    }

    #[test]
    fn two_fingers_camera_then_one() {
        let mut t = Touch::new(true);
        t.down(1, (100.0, 100.0), false);
        assert_eq!(t.down(2, (300.0, 100.0), false), vec![Act::Grab(vec![(100.0, 100.0), (300.0, 100.0)])]);
        assert!(t.moved(2, (400.0, 100.0), SIZE, false, false).is_empty());
        assert_eq!(t.frame(), vec![Act::Drag(vec![(100.0, 100.0), (400.0, 100.0)])]);
        assert_eq!(t.frame(), vec![]);
        assert_eq!(t.up(1, false), vec![Act::Grab(vec![(400.0, 100.0)])]);
        t.moved(2, (420.0, 100.0), SIZE, false, false);
        assert_eq!(t.frame(), vec![Act::Drag(vec![(420.0, 100.0)])]);
        // A move not yet said when the finger lifts is said first.
        t.moved(2, (430.0, 100.0), SIZE, false, false);
        assert_eq!(t.up(2, false), vec![Act::Drag(vec![(430.0, 100.0)]), Act::Release]);
    }

    #[test]
    fn both_fingers_moves_are_one_drag() {
        let mut t = Touch::new(true);
        t.down(1, (100.0, 100.0), false);
        t.down(2, (300.0, 100.0), false);
        t.moved(1, (100.0, 200.0), SIZE, false, false);
        t.moved(2, (300.0, 200.0), SIZE, false, false);
        assert_eq!(t.frame(), vec![Act::Drag(vec![(100.0, 200.0), (300.0, 200.0)])]);
    }

    #[test]
    fn a_third_finger_takes_a_lifted_ones_place() {
        let mut t = Touch::new(true);
        t.down(1, (100.0, 100.0), false);
        t.down(2, (300.0, 100.0), false);
        assert!(t.down(3, (500.0, 100.0), false).is_empty());
        assert!(t.up(3, false).is_empty());
        t.down(3, (500.0, 100.0), false);
        assert_eq!(t.up(1, false), vec![Act::Grab(vec![(300.0, 100.0), (500.0, 100.0)])]);
        t.moved(3, (560.0, 100.0), SIZE, false, false);
        assert_eq!(t.frame(), vec![Act::Drag(vec![(300.0, 100.0), (560.0, 100.0)])]);
    }

    #[test]
    fn pinch_turns_back_at_once_from_the_zoom_ends() {
        let range = (700.0, 4000.0);
        // Far past the farthest zoom: held there, and the end said.
        assert_eq!(pinch_distance(2000.0, 600.0, 30.0, range), (4000.0, true));
        assert_eq!(pinch_distance(2000.0, 600.0, 300.0, range), (4000.0, false));
        assert_eq!(pinch_distance(2000.0, 100.0, 1000.0, range), (700.0, true));
        // A distance that is no number comes back as one.
        assert_eq!(pinch_distance(f32::NAN, 100.0, 50.0, range), (4000.0, true));
    }

    #[test]
    fn bounds_stop_the_camera_going_out_but_never_pull_it_in() {
        // Inside, going out past the bound: up to the bound.
        assert_eq!(no_farther(90.0, 120.0, 100.0), 100.0);
        assert_eq!(no_farther(-90.0, -120.0, -100.0), -100.0);
        // Already past it (a farther zoom's margin): no farther out, and not pulled in.
        assert_eq!(no_farther(130.0, 140.0, 100.0), 130.0);
        assert_eq!(no_farther(130.0, 120.0, 100.0), 120.0);
        assert_eq!(no_farther(-130.0, -125.0, -100.0), -125.0);
        // Within the bounds: free.
        assert_eq!(no_farther(50.0, 60.0, 60.0), 60.0);
    }

    #[test]
    fn two_finger_tap_is_a_right_click() {
        let mut t = Touch::new(true);
        t.down(1, (100.0, 100.0), false);
        t.down(2, (300.0, 100.0), false);
        t.up(2, false);
        assert_eq!(t.up(1, false), vec![Act::Release, Act::Right(100.0, 100.0)]);
    }

    #[test]
    fn aim_follows_and_clicks_on_lift() {
        let mut t = Touch::new(true);
        t.down(1, (100.0, 100.0), false);
        assert_eq!(t.moved(1, (200.0, 100.0), SIZE, false, true), vec![Act::Move(200.0, 100.0)]);
        assert_eq!(t.up(1, false), vec![Act::Move(200.0, 100.0), Act::LeftDown, Act::LeftUp]);
    }
}
