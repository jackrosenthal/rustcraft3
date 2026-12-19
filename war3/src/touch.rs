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
//!
//! `Touch` only reads the fingers; `app` says what each gesture is to the game.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// The drawn cursor is hidden (a finger is the pointer), but for an armed order's aim.
static HIDE_CURSOR: AtomicBool = AtomicBool::new(false);

/// Taps that order the selection make it attack-move (the Attack-Move touch button).
static ATTACK_MOVE: AtomicBool = AtomicBool::new(false);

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
}

impl Button {
    pub fn icon(self) -> &'static str {
        match self {
            Button::AttackMove => "ReplaceableTextures\\CommandButtons\\BTNAttack.blp",
            Button::Deselect => "ReplaceableTextures\\CommandButtons\\BTNCancel.blp",
            Button::ResetCamera => "ReplaceableTextures\\CommandButtons\\BTNSpy.blp",
        }
    }
}

/// Where the touch buttons go in interface units, for an interface `width` wide whose 4:3
/// area is `root`: on the side panels when they are wide enough (Deselect and Reset Camera
/// left, Attack-Move right), else in a column at the right edge above the console.
pub fn button_rects(width: f32, root: w3_ui::Rect) -> Vec<(Button, w3_ui::Rect)> {
    const SIZE: f32 = 0.048;
    const GAP: f32 = 0.012;
    let side = root.x0;
    let sq = |cx: f32, cy: f32| w3_ui::Rect { x0: cx - SIZE / 2.0, x1: cx + SIZE / 2.0, y0: cy - SIZE / 2.0, y1: cy + SIZE / 2.0 };
    if side >= SIZE + 2.0 * GAP {
        let (lx, rx) = (side / 2.0, width - side / 2.0);
        vec![
            (Button::Deselect, sq(lx, 0.088 + (SIZE + GAP) / 2.0)),
            (Button::ResetCamera, sq(lx, 0.088 - (SIZE + GAP) / 2.0)),
            (Button::AttackMove, sq(rx, 0.088)),
        ]
    } else {
        let x = width - GAP - SIZE / 2.0;
        let y0 = 0.176 + GAP + SIZE / 2.0;
        vec![
            (Button::AttackMove, sq(x, y0)),
            (Button::Deselect, sq(x, y0 + SIZE + GAP)),
            (Button::ResetCamera, sq(x, y0 + 2.0 * (SIZE + GAP))),
        ]
    }
}

/// The upper button bar's buttons as a finger hits them: much taller (down into the
/// world) and a little wider than drawn.
pub fn upper_target(r: w3_ui::Rect) -> w3_ui::Rect {
    w3_ui::Rect { x0: r.x0 - 0.004, x1: r.x1 + 0.004, y0: r.y0 - 0.032, y1: r.y1 + 0.01 }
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
}

struct Finger {
    id: u64,
    start: (f32, f32),
    pos: (f32, f32),
}

pub struct Touch {
    /// Touch controls are on: the touch buttons show, and the cursor hides.
    pub enabled: bool,
    fingers: Vec<Finger>,
    mode: Mode,
    /// The second finger came down: when both lift without moving, a right click.
    two_tap: bool,
    camera_moved: bool,
    wheel_y: f32,
    pub last_touch: Option<Instant>,
}

impl Touch {
    pub fn new(enabled: bool) -> Touch {
        Touch { enabled, fingers: Vec::new(), mode: Mode::Idle, two_tap: false, camera_moved: false, wheel_y: 0.0, last_touch: None }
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
        self.fingers.retain(|f| f.id != id);
        self.fingers.push(Finger { id, start: p, pos: p });
        match self.fingers.len() {
            1 => {
                self.mode = Mode::Pending;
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
                    vec![Act::Drag(self.points())]
                } else {
                    Vec::new()
                }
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

    pub fn up(&mut self, id: u64, cancelled: bool) -> Vec<Act> {
        let Some(k) = self.fingers.iter().position(|f| f.id == id) else { return Vec::new() };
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
                } else if self.mode == Mode::Camera && self.fingers.len() == 1 {
                    // The finger left holds the ground on its own; it is no tap.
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
        out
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
        assert_eq!(t.moved(2, (400.0, 100.0), SIZE, false, false), vec![Act::Drag(vec![(100.0, 100.0), (400.0, 100.0)])]);
        assert_eq!(t.up(1, false), vec![Act::Grab(vec![(400.0, 100.0)])]);
        assert_eq!(t.moved(2, (420.0, 100.0), SIZE, false, false), vec![Act::Drag(vec![(420.0, 100.0)])]);
        assert_eq!(t.up(2, false), vec![Act::Release]);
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
