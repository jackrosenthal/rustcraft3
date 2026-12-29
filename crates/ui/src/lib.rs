//! The interface: frame definitions, frame instances, layout, and draw lists.
//!
//! Interface coordinates follow the original: the screen is 0.8 wide and 0.6 tall with
//! the origin at the bottom left.  Wider displays extend the space horizontally, keeping
//! the 0.8 x 0.6 area centered.

pub mod fdf;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use fdf::{Arg, Def, Prop};
use w3_formats::profile::Profile;
use w3_mpq::Chain;

pub const UI_WIDTH: f32 = 0.8;

/// Interfaces made from now on keep the 4:3 shape they were drawn for on a wider screen,
/// centred, instead of being stretched to its width (as 1.29 and later draw the game's
/// console); the menus' screens ask for 4:3 themselves and still stretch.
static HOLD_ASPECT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_hold_aspect(hold: bool) {
    HOLD_ASPECT.store(hold, Ordering::Relaxed);
}
pub const UI_HEIGHT: f32 = 0.6;

/// The part of a screen the in-game interface spans, in pixels: its left edge and its
/// width.  It is stretched across a screen up to 16:9; a wider one keeps it at 16:9 in
/// the middle (the original stretches it there too).
pub fn ui_span(size: (u32, u32)) -> (u32, u32) {
    let (w, h) = size;
    let mut span = (h as u64 * 16).div_ceil(9).max(1).min(w as u64) as u32;
    // As many pixels on one side as on the other.
    span += (w - span) % 2;
    ((w - span) / 2, span)
}

/// The interface units of screen to each side of the interface (`ui_span`): none up to
/// 16:9.
pub fn ui_margin(size: (u32, u32)) -> f32 {
    let (x, span) = ui_span(size);
    x as f32 * UI_WIDTH / span.max(1) as f32
}

/// All frame templates and interface strings.
#[derive(Default)]
pub struct FrameDb {
    pub templates: HashMap<String, Rc<Def>>,
    pub strings: HashMap<String, String>,
    pub skins: Profile,
    /// UI\MiscUI.txt: font heights and other interface constants.
    pub misc_ui: Profile,
    /// war3skins.txt section consulted first when decorating file names.
    pub skin: String,
    /// Data version for `_V0`/`_V1` skin keys: 0 for Reign of Chaos, 1 for The Frozen
    /// Throne.
    pub version: u32,
    /// The skins' TrueType fonts by lowercase path, for measuring text.
    pub fonts: HashMap<String, Rc<fontdue::Font>>,
    /// The map's war3mapSkin.txt [CustomSkin] keys (lower case), which come first.
    pub custom_skin: HashMap<String, String>,
    /// Interface x units per unit of text: text keeps its shape while the interface is
    /// stretched across a wider screen, so on one its width in interface units shrinks
    /// by the stretch (`set_screen`; 0 until set, read as 1).
    pub text_scale: std::cell::Cell<f32>,
}

impl FrameDb {
    /// Loads every file named in UI\FrameDef\FrameDef.toc plus their includes.
    pub fn load(chain: &Chain) -> FrameDb {
        let mut db = FrameDb { skin: "Default".into(), version: 1, ..Default::default() };
        db.skins = Profile::parse(&chain.read_string("UI\\war3skins.txt").unwrap_or_default());
        db.misc_ui = Profile::parse(&chain.read_string("UI\\MiscUI.txt").unwrap_or_default());
        // Every font the skins name, so text can be measured.
        let paths: Vec<String> = db.skins.sections.values().flat_map(|s| s.values().cloned()).collect();
        for v in paths {
            {
                if v.to_ascii_lowercase().ends_with(".ttf") && !db.fonts.contains_key(&v.to_ascii_lowercase()) {
                    if let Some(f) = chain.read(&v).ok().and_then(|b| fontdue::Font::from_bytes(b, fontdue::FontSettings::default()).ok()) {
                        db.fonts.insert(v.to_ascii_lowercase(), Rc::new(f));
                    }
                }
            }
        }
        let toc = chain.read_string("UI\\FrameDef\\FrameDef.toc").unwrap_or_default();
        let mut queue: Vec<String> = toc.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        let mut seen = std::collections::HashSet::new();
        while let Some(path) = queue.pop() {
            if !seen.insert(path.to_ascii_lowercase()) {
                continue;
            }
            let Ok(src) = chain.read_string(&path) else {
                log::warn!("missing frame definition file {path}");
                continue;
            };
            let f = fdf::parse(&src);
            queue.extend(f.includes.iter().cloned());
            for (k, v) in f.strings {
                db.strings.insert(k, v);
            }
            for d in f.defs {
                if !d.name.is_empty() {
                    db.templates.insert(d.name.clone(), d);
                }
            }
        }
        db
    }

    /// Adds the frames and strings of a definition file of the port's own (for screens the
    /// original lacks), which may inherit the original's.
    pub fn define(&mut self, src: &str) {
        let f = fdf::parse(src);
        self.strings.extend(f.strings);
        self.templates.extend(f.defs.into_iter().filter(|d| !d.name.is_empty()).map(|d| (d.name.clone(), d)));
    }

    /// A text height from UI\MiscUI.txt [FontHeights], read as the game reads its numbers
    /// (FUN_6f047680): the value before its "// comment" (every in-game entry has one),
    /// else `default`.
    pub fn font_height(&self, key: &str, default: f32) -> f32 {
        self.misc_ui.get_str("FontHeights", key).and_then(|v| v.split("//").next().and_then(|v| v.trim().parse().ok())).unwrap_or(default)
    }

    /// The screen the interface is drawn on: `ui_width` interface units across its width
    /// and UI_HEIGHT up its height, text sized by the height (as the renderer draws it).
    /// Where the interface spans only part of the screen, `size` is that part's.
    pub fn set_screen(&self, ui_width: f32, size: (u32, u32)) {
        if size.0 > 0 && size.1 > 0 {
            self.text_scale.set(ui_width * size.1 as f32 / (UI_HEIGHT * size.0 as f32));
            // Text is set in whole pixels (pen_advance), so its width depends on the
            // screen's height.
            SCREEN_HEIGHT.store(size.1, Ordering::Relaxed);
        }
    }

    /// Width of a line in interface units, without color codes (as the renderer
    /// measures it, on the screen last set).
    pub fn text_width(&self, font: &str, size: f32, line: &str) -> f32 {
        let scale = match self.text_scale.get() {
            s if s > 0.0 => s,
            _ => 1.0,
        };
        let Some(f) = self.fonts.get(&font.to_ascii_lowercase()) else { return line.chars().count() as f32 * size * 0.5 * scale };
        line_width(f, size, line) * scale
    }

    /// The byte offset in `line` whose gap between characters is nearest `dx` from the
    /// text's left: where a click puts an edit box's cursor.
    pub fn caret_index(&self, font: &str, size: f32, line: &str, dx: f32) -> usize {
        let mut best = (0, dx.abs());
        for (k, c) in line.char_indices() {
            let end = k + c.len_utf8();
            let d = (self.text_width(font, size, &line[..end]) - dx).abs();
            if d < best.1 {
                best = (end, d);
            }
        }
        best.0
    }

    /// An edit box's cursor: a '|' of its own just past the text before byte `caret`,
    /// short of it by 0.0026 of text shrunk by the screen's stretch (from the original's
    /// lobby at 1272x686; provisional at other sizes), so the text does not move as the
    /// cursor does.
    pub fn caret_draw(&self, font: &str, size: f32, rect: Rect, text: &str, caret: usize, color: [f32; 4], shadow: Option<([f32; 4], f32, f32)>) -> Draw {
        let back = 0.0026 * if self.text_scale.get() > 0.0 { self.text_scale.get() } else { 1.0 };
        let before = text.get(..caret).unwrap_or(text);
        let x0 = (rect.x0 + self.text_width(font, size, before) - back).max(rect.x0);
        Draw::Text { font: font.to_string(), size, rect: Rect { x0, ..rect }, text: "|".to_string(), color, justify_h: Justify::Start, justify_v: Justify::Middle, shadow }
    }

    /// Breaks text at its line breaks, then words to `max_w` (as the renderer does).
    pub fn wrap(&self, font: &str, size: f32, text: &str, max_w: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for para in text_lines(text) {
            // A line's leading spaces stay (REQUIRESTOOLTIP's "\n - %s" lines show
            // indented in the original); a break drops the space it falls at.
            let mut cur = String::new();
            for (k, word) in para.split(' ').enumerate() {
                let cand = if k == 0 { word.to_string() } else { format!("{cur} {word}") };
                if !cur.trim().is_empty() && max_w > 0.0 && self.text_width(font, size, &cand) > max_w {
                    lines.push(std::mem::take(&mut cur));
                    cur = word.to_string();
                } else {
                    cur = cand;
                }
            }
            lines.push(cur);
        }
        lines
    }

    /// Resolves a string key from the interface string tables; unknown keys are returned
    /// unchanged.
    pub fn string(&self, key: &str) -> String {
        self.strings.get(key).cloned().unwrap_or_else(|| key.to_string())
    }

    /// Looks up a decorated file name in war3skins.txt (current skin, then Default),
    /// preferring the key for the data version (`Music_V1`).
    pub fn decorate(&self, name: &str) -> String {
        self.skin_value(name).unwrap_or_else(|| name.to_string())
    }

    pub fn skin_value(&self, name: &str) -> Option<String> {
        if let Some(v) = self.custom_skin.get(&name.to_ascii_lowercase()) {
            return Some(v.clone());
        }
        let versioned = format!("{name}_V{}", self.version);
        for sec in [self.skin.as_str(), "Default"] {
            if let Some(v) = self.skins.get_str(sec, &versioned).or_else(|| self.skins.get_str(sec, name)) {
                return Some(v);
            }
        }
        None
    }

    /// Flattens inheritance: the base template's properties come first, then the frame's own.
    pub fn resolve(&self, d: &Rc<Def>) -> Rc<Def> {
        let Some(base_name) = &d.inherits else { return d.clone() };
        let Some(base) = self.templates.get(base_name) else { return d.clone() };
        let base = self.resolve(base);
        let mut props: Vec<Prop> = base.props.clone();
        props.extend(d.props.iter().cloned());
        let mut children = if d.with_children { base.children.clone() } else { Vec::new() };
        children.extend(d.children.iter().cloned());
        Rc::new(Def {
            block: d.block.clone(),
            kind: if d.kind.is_empty() { base.kind.clone() } else { d.kind.clone() },
            name: d.name.clone(),
            inherits: None,
            with_children: false,
            props,
            children,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FramePoint {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl FramePoint {
    pub fn parse(s: &str) -> Option<FramePoint> {
        Some(match s {
            "TOPLEFT" => FramePoint::TopLeft,
            "TOP" => FramePoint::Top,
            "TOPRIGHT" => FramePoint::TopRight,
            "LEFT" => FramePoint::Left,
            "CENTER" => FramePoint::Center,
            "RIGHT" => FramePoint::Right,
            "BOTTOMLEFT" => FramePoint::BottomLeft,
            "BOTTOM" => FramePoint::Bottom,
            "BOTTOMRIGHT" => FramePoint::BottomRight,
            _ => return None,
        })
    }
    /// Fractions of width and height from the bottom-left corner.
    fn frac(self) -> (f32, f32) {
        match self {
            FramePoint::TopLeft => (0.0, 1.0),
            FramePoint::Top => (0.5, 1.0),
            FramePoint::TopRight => (1.0, 1.0),
            FramePoint::Left => (0.0, 0.5),
            FramePoint::Center => (0.5, 0.5),
            FramePoint::Right => (1.0, 0.5),
            FramePoint::BottomLeft => (0.0, 0.0),
            FramePoint::Bottom => (0.5, 0.0),
            FramePoint::BottomRight => (1.0, 0.0),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Point {
    pub point: FramePoint,
    /// Frame index; `None` means the parent.
    pub relative: Option<usize>,
    pub relative_point: FramePoint,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub fn w(&self) -> f32 {
        self.x1 - self.x0
    }
    pub fn h(&self) -> f32 {
        self.y1 - self.y0
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub def: Rc<Def>,
    pub name: String,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub points: Vec<Point>,
    pub all_points: bool,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub rect: Option<Rect>,
    pub visible: bool,
    pub text: Option<String>,
    pub pushed: bool,
    /// A button that stays drawn pressed in (the open one of a row of tabs).
    pub latched: bool,
    pub hovered: bool,
    pub enabled: bool,
    /// The model a SPRITE frame shows (BackgroundArt, or set by the screen).
    pub model: Option<String>,
    /// Checkbox state.
    pub checked: bool,
    /// A slider's value, between its SliderMinValue and SliderMaxValue.
    pub value: f32,
    /// A backdrop's background a screen sets in place of its BackdropBackground.
    pub texture: Option<String>,
    /// Appended to the names of frames made by one scoped instantiation, so a template
    /// can be created several times (player slots); names inside resolve within it.
    pub scope: String,
    /// Popup menu entries (MenuItem lines of its MENU, or set by the screen), the chosen
    /// one, and whether the list is open.
    pub items: Vec<String>,
    pub selected: usize,
    pub open: bool,
    /// Which part of the frame its anchors fixed (0 left or bottom, 0.5 center, 1 right
    /// or top); a text frame without a size grows from there to fit its text.
    pub anchor: (f32, f32),
    /// A text color a screen sets in place of the definition's (SetTextColor).
    pub color: Option<[f32; 4]>,
    /// A button whose list opens when pressed (a pulldown: CPlayerSlot's team and color
    /// buttons), drawn with this MENU frame's look.
    pub pulldown: Option<usize>,
    /// A list's rows drawn as these images (CTeamColorData's swatches) in place of text.
    pub item_images: Vec<String>,
    /// A popup menu pressed like a button: a click reports it in place of opening its
    /// list (a joined player's open lobby slot, taken with a click).
    pub press_only: bool,
    /// A text frame given its text's width (fit_text_widths), which its text fills.
    pub fitted: bool,
    /// A scroll bar's range and step as its list sets them (CMapList sets its maximum to
    /// the rows past the first page), in place of its definition's; a bar with one takes
    /// the pointer.
    pub range: Option<(f32, f32, f32)>,
    /// An edit box's cursor, as a byte offset into its text, drawn as a '|' of its own
    /// at that point (CEditBox's +0x258).
    pub caret: Option<usize>,
}

#[derive(Default)]
pub struct FrameTree {
    /// A popup menu whose choice changed with the last press, reported on release.
    pub popup_changed: Option<usize>,
    /// The last pointer position, for highlighting list items.
    pub pointer: (f32, f32),
    pub frames: Vec<Frame>,
    pub by_name: HashMap<String, usize>,
    /// Width of the interface space (0.8 at 4:3, wider on wide displays).
    pub width: f32,
    /// The skins' fonts (from the frame database), for sizing wrapped text.
    pub fonts: HashMap<String, Rc<fontdue::Font>>,
    /// Font skin keys (MasterFont) and the files they name.
    pub font_keys: HashMap<String, String>,
    /// Enabled buttons' text takes FontColor rather than FontHighlightColor (in-game
    /// menus, as the original draws them; glue screens use the highlight color).
    pub plain_button_text: bool,
    /// A scroll bar whose value the pointer changed, for its list to follow.
    pub scrolled: Option<usize>,
    /// A scroll bar whose thumb the pointer holds.
    pub dragging: Option<usize>,
    /// A scroll bar arrow the pointer holds: its bar, its step (1 up, -1 down), and the
    /// time since it last stepped.
    held: Option<(usize, f32, f32)>,
}

/// A held scroll bar arrow steps again each 0.125 seconds (CScrollBar's +0x208).
const SCROLL_REPEAT: f32 = 0.125;

impl FrameTree {
    pub fn new(aspect: f32) -> FrameTree {
        // The interface is laid out at 4:3 and stretched across a wider screen, as the
        // original's is (measured at 1272 by 686: its console, buttons, and minimap span
        // the window's width; text keeps its shape) -- unless it is held at 4:3
        // (`set_hold_aspect`): then the space is as wide as the screen, the 4:3 area
        // centred in it, nothing stretched.
        let width = if HOLD_ASPECT.load(Ordering::Relaxed) && aspect > UI_WIDTH / UI_HEIGHT { UI_HEIGHT * aspect } else { UI_WIDTH };
        let mut t = FrameTree { width, ..Default::default() };
        let root = Rc::new(Def {
            block: "Frame".into(),
            kind: "FRAME".into(),
            name: "ConsoleUI_Root".into(),
            inherits: None,
            with_children: false,
            props: vec![],
            children: vec![],
        });
        let x0 = (t.width - UI_WIDTH) / 2.0;
        t.frames.push(Frame {
            def: root,
            name: String::new(),
            parent: None,
            children: vec![],
            points: vec![],
            all_points: false,
            width: Some(UI_WIDTH),
            height: Some(UI_HEIGHT),
            rect: Some(Rect { x0, y0: 0.0, x1: x0 + UI_WIDTH, y1: UI_HEIGHT }),
            visible: true,
            text: None,
            pushed: false,
            latched: false,
            hovered: false,
            enabled: true,
            model: None,
            checked: false,
            value: 0.0,
            texture: None,
            scope: String::new(),
            items: Vec::new(),
            selected: 0,
            open: false,
            anchor: (0.0, 0.0),
            color: None,
            pulldown: None,
            item_images: Vec::new(),
            press_only: false,
            fitted: false,
            range: None,
            caret: None,
        });
        t
    }

    /// Lays the interface out across a screen of `aspect` without stretching it (the
    /// menus): the space is as wide as the screen, and with `spread` the root spans all
    /// of it, so frames set at the root's corners and edges go to the screen's, each at
    /// its 4:3 size, and those set at its centre stay centred; without, the root keeps
    /// its 4:3 shape in the middle (a screen drawn as one picture, the loading screen).
    /// Narrower than 4:3 it is squeezed as before.  The caller lays the frames out again.
    pub fn set_wide(&mut self, aspect: f32, spread: bool) {
        self.width = if aspect > UI_WIDTH / UI_HEIGHT { UI_HEIGHT * aspect } else { UI_WIDTH };
        let root = &mut self.frames[0];
        let (x0, w) = if spread { (0.0, self.width) } else { ((self.width - UI_WIDTH) / 2.0, UI_WIDTH) };
        root.width = Some(w);
        root.rect = Some(Rect { x0, y0: 0.0, x1: x0 + w, y1: UI_HEIGHT });
    }

    pub fn get(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    /// Instantiates a template (and its children) under `parent`.
    pub fn create(&mut self, db: &FrameDb, template: &str, parent: usize) -> Option<usize> {
        self.create_scoped(db, template, parent, "")
    }

    /// Instantiates a template with `scope` appended to every frame name.
    pub fn create_scoped(&mut self, db: &FrameDb, template: &str, parent: usize, scope: &str) -> Option<usize> {
        let d = db.templates.get(template)?.clone();
        if self.fonts.is_empty() {
            self.fonts = db.fonts.clone();
            // The skins profile keeps its section and key names in lowercase.
            for sec in [db.skin.as_str(), "Default"] {
                if let Some(entries) = db.skins.sections.get(&sec.to_ascii_lowercase()) {
                    for (k, v) in entries {
                        if v.to_ascii_lowercase().ends_with(".ttf") {
                            self.font_keys.entry(k.to_ascii_lowercase()).or_insert_with(|| v.clone());
                        }
                    }
                }
            }
        }
        Some(self.instantiate(db, &d, parent, scope))
    }

    /// Instantiates the frame `like`'s definition again (or, with no such frame, the
    /// template `like`), and its children, under `parent` as `name`, its children's names
    /// with `name` appended, and without the properties `without` (its points, a shortcut
    /// key): a frame the original's screens lack, made as one they have.
    pub fn create_like(&mut self, db: &FrameDb, like: &str, parent: usize, name: &str, without: &[&str]) -> Option<usize> {
        let def = match self.get(like) {
            Some(i) => self.frames[i].def.clone(),
            None => db.resolve(db.templates.get(like)?),
        };
        let mut d = (*def).clone();
        d.props.retain(|p| !without.iter().any(|w| p.key.eq_ignore_ascii_case(w)));
        let i = self.instantiate(db, &Rc::new(d), parent, name);
        self.by_name.remove(&self.frames[i].name);
        self.frames[i].name = name.to_string();
        self.by_name.insert(name.to_string(), i);
        Some(i)
    }

    fn instantiate(&mut self, db: &FrameDb, d: &Rc<Def>, parent: usize, scope: &str) -> usize {
        let d = db.resolve(d);
        let i = self.frames.len();
        let name = if d.name.is_empty() { String::new() } else { format!("{}{scope}", d.name) };
        self.frames.push(Frame {
            def: d.clone(),
            name: name.clone(),
            parent: Some(parent),
            children: vec![],
            points: vec![],
            all_points: false,
            width: d.num("Width"),
            height: d.num("Height"),
            rect: None,
            visible: true,
            text: d.str("Text").map(|s| db.string(s)),
            pushed: false,
            latched: false,
            hovered: false,
            enabled: true,
            model: d.str("BackgroundArt").map(|s| if d.has("DecorateFileNames") { db.decorate(s) } else { s.to_string() }),
            checked: false,
            // A scroll bar starts at its top (its highest value), as the original's lists
            // and text areas set it.
            value: d.num("SliderInitialValue").unwrap_or(if d.kind == "SCROLLBAR" { 1.0 } else { 0.0 }),
            texture: None,
            scope: scope.to_string(),
            items: Vec::new(),
            selected: 0,
            open: false,
            anchor: (0.0, 0.0),
            color: None,
            pulldown: None,
            item_images: Vec::new(),
            press_only: false,
            fitted: false,
            range: None,
            caret: None,
        });
        if !name.is_empty() {
            self.by_name.insert(name, i);
        }
        self.frames[parent].children.push(i);
        for c in d.children.clone() {
            self.instantiate(db, &c, i, scope);
        }
        // A popup menu takes its entries from its MENU's MenuItem lines.
        if d.kind == "POPUPMENU" || d.kind == "GLUEPOPUPMENU" {
            let menu = d.str("PopupMenuFrame").and_then(|m| self.frames[i].children.iter().copied().find(|&c| self.frames[c].def.name == m));
            if let Some(m) = menu {
                let items: Vec<String> = self.frames[m].def.props.iter().filter(|p| p.key == "MenuItem").filter_map(|p| p.args.first().map(|a| db.string(a.as_str()))).collect();
                self.frames[i].items = items;
            }
        }
        i
    }

    /// A frame's font file (decorated) and size, from its FrameFont or Font.
    pub fn text_font(&self, db: &FrameDb, name: &str) -> Option<(String, f32)> {
        let f = &self.frames[self.get(name)?];
        let p = f.def.prop("FrameFont").or_else(|| f.def.prop("Font"))?;
        Some((db.decorate(p.args.first().map(Arg::as_str).unwrap_or("MasterFont")), p.args.get(1).map_or(0.012, Arg::num)))
    }

    /// The file a font skin key names.
    fn skin_font(&self, name: &str) -> String {
        self.font_keys.get(&name.to_ascii_lowercase()).cloned().unwrap_or_else(|| name.to_string())
    }

    /// Looks up a name as written inside frame `i`'s definition: within its scope first.
    fn resolve_name(&self, i: usize, name: &str) -> Option<usize> {
        let scope = &self.frames[i].scope;
        if !scope.is_empty() {
            if let Some(&j) = self.by_name.get(&format!("{name}{scope}")) {
                return Some(j);
            }
        }
        self.by_name.get(name).copied()
    }

    /// Reads SetPoint, SetAllPoints, and Anchor properties into points.  Run after every
    /// frame of a screen is created so names resolve.
    pub fn bind_points(&mut self) {
        for i in 1..self.frames.len() {
            if !self.frames[i].points.is_empty() || self.frames[i].all_points {
                continue;
            }
            let d = self.frames[i].def.clone();
            for p in &d.props {
                match p.key.as_str() {
                    "SetAllPoints" => self.frames[i].all_points = true,
                    "SetPoint" => {
                        let a = &p.args;
                        let (Some(pt), Some(rp)) = (
                            a.first().and_then(|x| FramePoint::parse(x.as_str())),
                            a.get(2).and_then(|x| FramePoint::parse(x.as_str())),
                        ) else {
                            continue;
                        };
                        let rel = a.get(1).map(Arg::as_str).and_then(|n| self.resolve_name(i, n));
                        self.frames[i].points.push(Point {
                            point: pt,
                            relative: rel,
                            relative_point: rp,
                            x: a.get(3).map_or(0.0, Arg::num),
                            y: a.get(4).map_or(0.0, Arg::num),
                        });
                    }
                    "Anchor" => {
                        let a = &p.args;
                        let Some(pt) = a.first().and_then(|x| FramePoint::parse(x.as_str())) else { continue };
                        // An Anchor replaces the points before it: a frame's own Anchor
                        // overrides its template's (InfoPanelIconHeroIcon).
                        self.frames[i].points.clear();
                        self.frames[i].points.push(Point {
                            point: pt,
                            relative: None,
                            relative_point: pt,
                            x: a.get(1).map_or(0.0, Arg::num),
                            y: a.get(2).map_or(0.0, Arg::num),
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    /// Computes every frame's rectangle.
    pub fn layout(&mut self) {
        for f in self.frames.iter_mut().skip(1) {
            f.rect = None;
        }
        // Iterate until no frame resolves further; dependencies may be in any order.
        for _ in 0..32 {
            let mut progress = false;
            for i in 1..self.frames.len() {
                if self.frames[i].rect.is_some() {
                    continue;
                }
                if let Some(r) = self.solve(i) {
                    self.frames[i].rect = Some(r);
                    self.frames[i].anchor = self.anchor_of(i);
                    progress = true;
                }
            }
            if !progress {
                break;
            }
        }
        self.place_scroll_bar_parts();
    }

    /// A vertical scroll bar's parts: its ScrollBarIncButtonFrame (the up arrow) at its
    /// top, its ScrollBarDecButtonFrame at its bottom, both centered, and its
    /// SliderThumbButtonFrame between them, at the top for its highest value.  Each part's
    /// own children (its backdrops) take the part's place.
    fn place_scroll_bar_parts(&mut self) {
        for i in 0..self.frames.len() {
            if self.frames[i].def.kind != "SCROLLBAR" {
                continue;
            }
            let Some(r) = self.frames[i].rect else { continue };
            let part = |key: &str| self.frames[i].def.str(key).and_then(|n| self.frames[i].children.iter().copied().find(|&c| self.frames[c].def.name == n));
            let sizes: Vec<(f32, f32)> = self.frames.iter().map(|f| (f.def.num("Width").unwrap_or(0.015), f.def.num("Height").unwrap_or(0.015))).collect();
            let size = |c: usize| sizes[c];
            let (inc, dec, thumb) = (part("ScrollBarIncButtonFrame"), part("ScrollBarDecButtonFrame"), part("SliderThumbButtonFrame"));
            let cx = (r.x0 + r.x1) / 2.0;
            let mut top = r.y1;
            let mut bottom = r.y0;
            let set = |tree: &mut Self, c: usize, rect: Rect| {
                tree.frames[c].rect = Some(rect);
                let mut stack: Vec<usize> = tree.frames[c].children.clone();
                while let Some(k) = stack.pop() {
                    if tree.frames[k].points.is_empty() {
                        tree.frames[k].rect = Some(rect);
                        stack.extend(tree.frames[k].children.clone());
                    }
                }
            };
            if let Some(c) = inc {
                let (w, h) = size(c);
                set(self, c, Rect { x0: cx - w / 2.0, x1: cx + w / 2.0, y0: r.y1 - h, y1: r.y1 });
                top -= h;
            }
            if let Some(c) = dec {
                let (w, h) = size(c);
                set(self, c, Rect { x0: cx - w / 2.0, x1: cx + w / 2.0, y0: r.y0, y1: r.y0 + h });
                bottom += h;
            }
            if let Some(c) = thumb {
                let (w, h) = (self.frames[c].def.num("Width").unwrap_or(0.01), self.frames[c].def.num("Height").unwrap_or(0.01));
                let (min, max, _) = self.slider_range(i);
                let k = if max > min { ((self.frames[i].value - min) / (max - min)).clamp(0.0, 1.0) } else { 1.0 };
                let y1 = bottom + h + k * ((top - bottom) - h).max(0.0);
                set(self, c, Rect { x0: cx - w / 2.0, x1: cx + w / 2.0, y0: y1 - h, y1 });
            }
        }
    }

    /// Gives text frames without a width, which other frames are placed against, the
    /// width of their text (a text frame sizes itself to its text).
    pub fn fit_text_widths(&mut self) {
        let targets: std::collections::HashSet<usize> = self.frames.iter().flat_map(|f| f.points.iter().filter_map(|p| p.relative)).collect();
        for i in targets {
            let f = &self.frames[i];
            if (f.def.kind != "TEXT" && f.def.block != "String") || f.width.is_some() {
                continue;
            }
            let Some(text) = f.text.as_ref() else { continue };
            let Some(p) = f.def.prop("FrameFont").or_else(|| f.def.prop("Font")) else { continue };
            let size = p.args.get(1).map_or(0.012, Arg::num);
            let path = self.skin_font(p.args.first().map(Arg::as_str).unwrap_or("MasterFont"));
            let Some(font) = self.fonts.get(&path.to_ascii_lowercase()) else { continue };
            let w = line_width(font, size, text);
            // As wide as the text, and a line tall.
            self.frames[i].width = Some(w + 1e-4);
            self.frames[i].fitted = true;
            if self.frames[i].height.is_none() {
                self.frames[i].height = Some(size);
            }
        }
    }

    /// The fraction of the frame its anchor points fix, per axis.
    fn anchor_of(&self, i: usize) -> (f32, f32) {
        let f = &self.frames[i];
        let (mut ax, mut ay) = (None, None);
        for p in &f.points {
            let (px, py) = p.point.frac();
            ax = Some(match ax { Some(a) if a != px => 0.0, _ => px });
            ay = Some(match ay { Some(a) if a != py => 0.0, _ => py });
        }
        (ax.unwrap_or(0.0), ay.unwrap_or(1.0))
    }

    fn solve(&self, i: usize) -> Option<Rect> {
        let f = &self.frames[i];
        let parent = f.parent?;
        let pr = self.frames[parent].rect?;
        if f.all_points {
            return Some(pr);
        }
        let (mut x0, mut x1, mut y0, mut y1) = (None, None, None, None);
        let mut cx = None;
        let mut cy = None;
        for p in &f.points {
            let rr = match p.relative {
                Some(r) => self.frames[r].rect?,
                None => pr,
            };
            let (fx, fy) = p.relative_point.frac();
            let ax = rr.x0 + rr.w() * fx + p.x;
            let ay = rr.y0 + rr.h() * fy + p.y;
            let (px, py) = p.point.frac();
            match px {
                x if x == 0.0 => x0 = Some(ax),
                x if x == 1.0 => x1 = Some(ax),
                _ => cx = Some(ax),
            }
            match py {
                y if y == 0.0 => y0 = Some(ay),
                y if y == 1.0 => y1 = Some(ay),
                _ => cy = Some(ay),
            }
        }
        let w = f.width.unwrap_or(0.0);
        // A text frame without a height is as tall as its text wrapped to its width:
        // one font height per line.
        let h = f.height.unwrap_or_else(|| {
            let Some(text) = f.text.as_deref().filter(|t| !t.is_empty() && (f.def.kind == "TEXT" || f.def.block == "String")) else { return 0.0 };
            let font = f.def.prop("FrameFont").or_else(|| f.def.prop("Font"));
            let size = font.and_then(|p| p.args.get(1).map(Arg::num)).unwrap_or(0.0);
            let lines = match (font.and_then(|p| p.args.first()), f.width) {
                (Some(name), Some(width)) => {
                    let path = self.skin_font(name.as_str());
                    wrap_lines(self.fonts.get(&path.to_ascii_lowercase()).map(|f| &**f), size, text, width)
                }
                _ => text_lines(text).len(),
            };
            lines.max(1) as f32 * size
        });
        let (x0, x1) = match (x0, x1, cx) {
            (Some(a), Some(b), _) => (a, b),
            (Some(a), None, _) => (a, a + w),
            (None, Some(b), _) => (b - w, b),
            (None, None, Some(c)) => (c - w / 2.0, c + w / 2.0),
            (None, None, None) => {
                if f.points.is_empty() && f.width.is_none() {
                    (pr.x0, pr.x1)
                } else {
                    (pr.x0, pr.x0 + w)
                }
            }
        };
        let (y0, y1) = match (y0, y1, cy) {
            (Some(a), Some(b), _) => (a, b),
            (Some(a), None, _) => (a, a + h),
            (None, Some(b), _) => (b - h, b),
            (None, None, Some(c)) => (c - h / 2.0, c + h / 2.0),
            (None, None, None) => {
                if f.points.is_empty() && f.height.is_none() {
                    (pr.y0, pr.y1)
                } else {
                    (pr.y1 - h, pr.y1)
                }
            }
        };
        Some(Rect { x0, y0, x1, y1 })
    }

    /// Frames that take mouse input.
    pub fn is_control(&self, i: usize) -> bool {
        let kind = self.frames[i].def.kind.as_str();
        // A popup menu's own title and arrow belong to it.
        if let Some(p) = self.frames[i].parent {
            if self.is_popup(p) {
                return false;
            }
        }
        // A scroll bar takes the pointer once its list has given it a range.
        if kind == "SCROLLBAR" {
            return self.frames[i].range.is_some();
        }
        matches!(
            kind,
            "GLUETEXTBUTTON" | "GLUEBUTTON" | "TEXTBUTTON" | "BUTTON" | "SIMPLEBUTTON" | "SIMPLECHECKBOX" | "GLUECHECKBOX" | "CHECKBOX" | "POPUPMENU" | "GLUEPOPUPMENU" | "EDITBOX" | "GLUEEDITBOX" | "SLIDER" | "LISTBOX"
        )
    }

    /// The scroll bar with a range that a frame is a part of (its arrows or thumb), and
    /// which part.
    fn scroll_bar_part(&self, i: usize) -> Option<(usize, &'static str)> {
        let bar = self.frames[i].parent.filter(|&p| self.frames[p].def.kind == "SCROLLBAR" && self.frames[p].range.is_some())?;
        let name = self.frames[i].def.name.as_str();
        ["ScrollBarIncButtonFrame", "ScrollBarDecButtonFrame", "SliderThumbButtonFrame"].into_iter().find(|k| self.frames[bar].def.str(k) == Some(name)).map(|k| (bar, k))
    }

    /// Steps a scroll bar's value by `steps` of its step, within its range.
    pub fn scroll_by(&mut self, bar: usize, steps: f32) {
        let (min, max, step) = self.slider_range(bar);
        let step = if step > 0.0 { step } else { (max - min) / 10.0 };
        self.frames[bar].value = (self.frames[bar].value + steps * step).clamp(min.min(max), max.max(min));
        self.place_scroll_bar_parts();
        self.follow_text_area_bar(bar);
    }

    /// The text area whose TextAreaScrollBar a scroll bar is.
    fn text_area_of_bar(&self, bar: usize) -> Option<usize> {
        self.frames[bar].parent.filter(|&p| self.frames[p].def.kind == "TEXTAREA" && self.frames[p].def.str("TextAreaScrollBar") == Some(self.frames[bar].def.name.as_str()))
    }

    /// A text area's first line follows its scroll bar's value: the value runs from the
    /// lines past the first page at its top to 0 at its end (CTextArea's FUN_6f1099b0).
    fn follow_text_area_bar(&mut self, bar: usize) {
        let (Some(area), Some((_, past, _))) = (self.text_area_of_bar(bar), self.frames[bar].range) else { return };
        self.frames[area].selected = (past - self.frames[bar].value).round().max(0.0) as usize;
    }

    /// Gives each text area's scroll bar its range and value from the area's lines and
    /// first line (CTextArea's FUN_6f109ee0): from 0 to the lines past the first page, a
    /// line a step, the value that past less the first line; a bar whose area's lines
    /// fit has none, and takes no pointer.
    pub fn sync_text_area_bars(&mut self, db: &FrameDb) {
        for area in 0..self.frames.len() {
            if self.frames[area].def.kind != "TEXTAREA" {
                continue;
            }
            let Some(bar) = self.frames[area].def.str("TextAreaScrollBar").and_then(|n| self.frames[area].children.iter().copied().find(|&c| self.frames[c].def.name == n)) else { continue };
            let Some(past) = self.text_area_past_at(db, area) else { continue };
            let first = self.frames[area].selected.min(past);
            self.frames[area].selected = first;
            self.frames[bar].range = (past > 0).then_some((0.0, past as f32, 1.0));
            self.frames[bar].value = (past - first) as f32;
        }
        self.place_scroll_bar_parts();
    }

    /// The lines past a text area's first page (the first line that shows its last), as
    /// its text wraps.
    pub fn text_area_past(&self, db: &FrameDb, name: &str) -> usize {
        self.get(name).and_then(|i| self.text_area_past_at(db, i)).unwrap_or(0)
    }

    fn text_area_past_at(&self, db: &FrameDb, i: usize) -> Option<usize> {
        let r = self.frames[i].rect?;
        let (_, line_h, gap, inset, lines) = self.text_area_lines(db, i, r);
        let rows = (((r.h() - 2.0 * inset) / (line_h + gap)).floor() as usize).max(1);
        Some(lines.len().saturating_sub(rows))
    }

    /// The mouse wheel over a text area with more lines than it shows moves it a line a
    /// notch (CTextArea's FUN_6f109d60), up for a positive count; whether one took it.
    pub fn wheel_text_area(&mut self, x: f32, y: f32, notches: i32) -> bool {
        let Some(bar) = (1..self.frames.len()).rev().find_map(|i| {
            let f = &self.frames[i];
            if f.def.kind != "TEXTAREA" || !f.rect.is_some_and(|r| r.contains(x, y)) || !self.is_visible(i) {
                return None;
            }
            f.children.iter().copied().find(|&c| self.text_area_of_bar(c) == Some(i) && self.frames[c].range.is_some())
        }) else {
            return false;
        };
        self.scroll_by(bar, notches as f32);
        true
    }

    /// Moves a vertical scroll bar's thumb to `y`, in its steps: its top is its highest
    /// value.
    fn scroll_to(&mut self, bar: usize, y: f32) {
        let Some(r) = self.frames[bar].rect else { return };
        let part = |key: &str| self.frames[bar].def.str(key).and_then(|n| self.frames[bar].children.iter().copied().find(|&c| self.frames[c].def.name == n));
        let h = |c: Option<usize>, d: f32| c.map_or(0.0, |c| self.frames[c].def.num("Height").unwrap_or(d));
        let (inc, dec, thumb) = (h(part("ScrollBarIncButtonFrame"), 0.015), h(part("ScrollBarDecButtonFrame"), 0.015), h(part("SliderThumbButtonFrame"), 0.01));
        let (top, bottom) = (r.y1 - inc, r.y0 + dec);
        let k = ((y - bottom - thumb / 2.0) / (top - bottom - thumb).max(1e-4)).clamp(0.0, 1.0);
        let (min, max, step) = self.slider_range(bar);
        let mut v = min + k * (max - min);
        if step > 0.0 {
            v = min + ((v - min) / step).round() * step;
        }
        self.frames[bar].value = v.clamp(min.min(max), max.max(min));
        self.place_scroll_bar_parts();
        self.follow_text_area_bar(bar);
    }

    pub fn is_popup(&self, i: usize) -> bool {
        matches!(self.frames[i].def.kind.as_str(), "POPUPMENU" | "GLUEPOPUPMENU")
    }

    /// The open list of a popup menu: its rectangle, item height, and border
    /// (MenuItemHeight and MenuBorder of its MENU).
    pub fn popup_list(&self, i: usize) -> Option<(Rect, f32, f32)> {
        let f = &self.frames[i];
        let r = f.rect?;
        let menu = f.pulldown.or_else(|| f.def.str("PopupMenuFrame").and_then(|m| f.children.iter().copied().find(|&c| self.frames[c].def.name == m)));
        let md = menu.map(|m| self.frames[m].def.clone());
        let item_h = md.as_ref().and_then(|d| d.num("MenuItemHeight")).unwrap_or(0.014);
        let border = md.as_ref().and_then(|d| d.num("MenuBorder")).unwrap_or(0.009);
        let h = f.items.len() as f32 * item_h + 2.0 * border;
        Some((Rect { x0: r.x0, x1: r.x1, y1: r.y0, y0: r.y0 - h }, item_h, border))
    }

    /// The open popup menu, if any.
    pub fn open_popup(&self) -> Option<usize> {
        (1..self.frames.len()).find(|&i| self.frames[i].open)
    }

    /// Makes a button a pulldown: pressed, it opens `items`, drawn as the MENU frame
    /// `menu` draws its list.
    pub fn set_pulldown(&mut self, name: &str, menu: &str, items: Vec<String>, selected: usize) {
        let (Some(i), Some(m)) = (self.get(name), self.get(menu)) else { return };
        self.frames[i].pulldown = Some(m);
        self.frames[i].items = items;
        self.frames[i].selected = selected;
    }

    /// A pulldown whose rows are images (color swatches).
    pub fn set_pulldown_images(&mut self, name: &str, menu: &str, images: Vec<String>, selected: usize) {
        self.set_pulldown(name, menu, vec![String::new(); images.len()], selected);
        if let Some(i) = self.get(name) {
            self.frames[i].item_images = images;
        }
    }

    pub fn set_items(&mut self, name: &str, items: Vec<String>, selected: usize) {
        if let Some(i) = self.get(name) {
            self.frames[i].items = items;
            self.frames[i].selected = selected;
        }
    }

    pub fn set_press_only(&mut self, name: &str, v: bool) {
        if let Some(i) = self.get(name) {
            self.frames[i].press_only = v;
        }
    }

    pub fn set_selected(&mut self, name: &str, selected: usize) {
        if let Some(i) = self.get(name) {
            self.frames[i].selected = selected;
        }
    }

    /// The topmost visible, enabled control under a point.
    pub fn control_at(&self, x: f32, y: f32) -> Option<usize> {
        (1..self.frames.len())
            .rev()
            .find(|&i| self.is_control(i) && self.frames[i].enabled && self.frames[i].rect.is_some_and(|r| r.contains(x, y)) && self.is_visible(i))
    }

    /// Moves the pointer: updates which control is under it.
    pub fn pointer_move(&mut self, x: f32, y: f32) {
        self.pointer = (x, y);
        // A pressed slider follows the pointer.
        if let Some(i) = self.frames.iter().position(|f| f.pushed && f.def.kind == "SLIDER") {
            self.slide_to(i, x);
        }
        // So does a held scroll bar thumb.
        if let Some(bar) = self.dragging {
            self.scroll_to(bar, y);
            self.scrolled = Some(bar);
        }
        let hit = self.control_at(x, y);
        for (i, f) in self.frames.iter_mut().enumerate() {
            f.hovered = Some(i) == hit;
        }
    }

    /// Presses the pointer; returns the control pressed.
    pub fn pointer_down(&mut self, x: f32, y: f32) -> Option<usize> {
        // An open list takes the click: an item chooses it, anywhere else closes it.
        if let Some(p) = self.open_popup() {
            self.frames[p].open = false;
            if let Some((r, item_h, border)) = self.popup_list(p) {
                if r.contains(x, y) {
                    let k = ((r.y1 - border - y) / item_h).floor();
                    if k >= 0.0 && (k as usize) < self.frames[p].items.len() {
                        self.frames[p].selected = k as usize;
                        self.popup_changed = Some(p);
                    }
                    return Some(p);
                }
            }
        }
        let hit = self.control_at(x, y)?;
        self.frames[hit].pushed = true;
        if self.frames[hit].def.kind == "SLIDER" {
            self.slide_to(hit, x);
        }
        // A scroll bar's arrows step it, and go on stepping while held (CScrollBar's vf3
        // and FUN_6f0ffa60); its thumb is held; a press on its track moves the thumb there
        // and holds it.
        match self.scroll_bar_part(hit) {
            Some((bar, "ScrollBarIncButtonFrame")) => {
                self.scroll_by(bar, 1.0);
                self.held = Some((bar, 1.0, 0.0));
            }
            Some((bar, "ScrollBarDecButtonFrame")) => {
                self.scroll_by(bar, -1.0);
                self.held = Some((bar, -1.0, 0.0));
            }
            Some((bar, _)) => self.dragging = Some(bar),
            None if self.frames[hit].def.kind == "SCROLLBAR" => {
                self.scroll_to(hit, y);
                self.dragging = Some(hit);
            }
            None => {}
        }
        if let Some((bar, _)) = self.scroll_bar_part(hit) {
            self.scrolled = Some(bar);
        } else if self.frames[hit].def.kind == "SCROLLBAR" {
            self.scrolled = Some(hit);
        }
        Some(hit)
    }

    /// Time passes: a held scroll bar arrow steps again once it has been held another
    /// SCROLL_REPEAT, at most once a frame (FUN_6f0ffa80).
    pub fn tick(&mut self, dt: f32) {
        let Some((bar, step, t)) = self.held else { return };
        let t = t + dt;
        if t > SCROLL_REPEAT {
            self.scroll_by(bar, step);
            self.scrolled = Some(bar);
            self.held = Some((bar, step, t - SCROLL_REPEAT));
        } else {
            self.held = Some((bar, step, t));
        }
    }

    /// A slider's SliderMinValue, SliderMaxValue, and SliderStepSize.
    pub fn slider_range(&self, i: usize) -> (f32, f32, f32) {
        if let Some(r) = self.frames[i].range {
            return r;
        }
        let d = &self.frames[i].def;
        (d.num("SliderMinValue").unwrap_or(0.0), d.num("SliderMaxValue").unwrap_or(1.0), d.num("SliderStepSize").unwrap_or(0.0))
    }

    /// A slider's thumb (its SliderThumbButtonFrame child).
    fn slider_thumb(&self, i: usize) -> Option<usize> {
        let name = self.frames[i].def.str("SliderThumbButtonFrame")?;
        self.frames[i].children.iter().copied().find(|&c| self.frames[c].def.name == name)
    }

    /// Where a slider's thumb sits: its center travels the slider's width less its own.
    fn thumb_rect(&self, i: usize) -> Option<Rect> {
        let r = self.frames[i].rect?;
        let t = self.slider_thumb(i)?;
        let (tw, th) = (self.frames[t].def.num("Width").unwrap_or(0.016), self.frames[t].def.num("Height").unwrap_or(0.016));
        let (min, max, _) = self.slider_range(i);
        let k = if max > min { ((self.frames[i].value - min) / (max - min)).clamp(0.0, 1.0) } else { 0.0 };
        let cx = r.x0 + tw / 2.0 + k * (r.w() - tw);
        let cy = (r.y0 + r.y1) / 2.0;
        Some(Rect { x0: cx - tw / 2.0, x1: cx + tw / 2.0, y0: cy - th / 2.0, y1: cy + th / 2.0 })
    }

    /// Moves a slider's thumb under `x`, in its steps.
    fn slide_to(&mut self, i: usize, x: f32) {
        let Some(r) = self.frames[i].rect else { return };
        let tw = self.slider_thumb(i).and_then(|t| self.frames[t].def.num("Width")).unwrap_or(0.016);
        let (min, max, step) = self.slider_range(i);
        let k = ((x - r.x0 - tw / 2.0) / (r.w() - tw).max(1e-4)).clamp(0.0, 1.0);
        let mut v = min + k * (max - min);
        if step > 0.0 {
            v = min + ((v - min) / step).round() * step;
        }
        self.frames[i].value = v.clamp(min.min(max), max.max(min));
    }

    pub fn set_value(&mut self, name: &str, v: f32) {
        if let Some(i) = self.get(name) {
            self.frames[i].value = v;
        }
    }

    pub fn value(&self, name: &str) -> f32 {
        self.get(name).map_or(0.0, |i| self.frames[i].value)
    }

    pub fn set_checked(&mut self, name: &str, v: bool) {
        if let Some(i) = self.get(name) {
            self.frames[i].checked = v;
        }
    }

    pub fn checked(&self, name: &str) -> bool {
        self.get(name).is_some_and(|i| self.frames[i].checked)
    }

    /// Releases the pointer; returns the control clicked (pressed and released over it).
    pub fn pointer_up(&mut self, x: f32, y: f32) -> Option<usize> {
        let hit = self.control_at(x, y);
        let pressed = self.frames.iter().position(|f| f.pushed);
        for f in &mut self.frames {
            f.pushed = false;
        }
        self.dragging = None;
        self.held = None;
        if let Some(p) = self.popup_changed.take() {
            return Some(p);
        }
        // A slider reports its change wherever the pointer is let go.
        if let Some(p) = pressed.filter(|&p| self.frames[p].def.kind == "SLIDER") {
            return Some(p);
        }
        let i = pressed.filter(|p| Some(*p) == hit)?;
        if matches!(self.frames[i].def.kind.as_str(), "GLUECHECKBOX" | "CHECKBOX" | "SIMPLECHECKBOX") {
            self.frames[i].checked = !self.frames[i].checked;
        }
        if (self.is_popup(i) || self.frames[i].pulldown.is_some()) && !self.frames[i].items.is_empty() && !self.frames[i].press_only {
            self.frames[i].open = true;
            return None;
        }
        Some(i)
    }

    /// The control whose ControlShortcutKey is `key`.
    pub fn shortcut(&self, key: char) -> Option<usize> {
        (1..self.frames.len()).find(|&i| {
            self.frames[i].enabled
                && self.is_visible(i)
                && self.frames[i].def.str("ControlShortcutKey").and_then(|k| k.chars().next()).is_some_and(|k| k.eq_ignore_ascii_case(&key))
        })
    }

    /// Gives a control another shortcut key.
    pub fn set_shortcut(&mut self, name: &str, key: &str) {
        if let Some(i) = self.get(name) {
            let mut d = (*self.frames[i].def).clone();
            d.props.retain(|p| !p.key.eq_ignore_ascii_case("ControlShortcutKey"));
            d.props.push(Prop { key: "ControlShortcutKey".into(), args: vec![Arg::Str(key.into())] });
            self.frames[i].def = Rc::new(d);
        }
    }

    pub fn set_visible(&mut self, name: &str, v: bool) {
        if let Some(i) = self.get(name) {
            self.frames[i].visible = v;
        }
    }

    pub fn set_enabled(&mut self, name: &str, v: bool) {
        if let Some(i) = self.get(name) {
            self.frames[i].enabled = v;
        }
    }

    pub fn set_text(&mut self, name: &str, text: &str) {
        if let Some(i) = self.get(name) {
            self.frames[i].text = Some(text.to_string());
        }
    }

    /// Shows (at a byte offset into its text) or hides an edit box's cursor.
    pub fn set_caret(&mut self, name: &str, caret: Option<usize>) {
        if let Some(i) = self.get(name) {
            self.frames[i].caret = caret;
        }
    }

    /// Where in its text a click at `x` puts an edit box's cursor, if the frame shows
    /// text: an edit box's text frame (its font, from its left past any
    /// FontJustificationOffset) or an edit box without one (MasterFont 0.015, past
    /// EditBorderSize), as they draw.
    pub fn caret_at(&self, db: &FrameDb, name: &str, x: f32) -> Option<usize> {
        let i = self.get(name)?;
        let f = &self.frames[i];
        let (r, text, d) = (f.rect?, f.text.as_deref().unwrap_or(""), &f.def);
        let (font, size, x0) = if matches!(d.kind.as_str(), "EDITBOX" | "GLUEEDITBOX" | "SLASHCHATBOX") {
            let border = d.prop("EditBorderSize").and_then(|p| p.args.first()).map_or(0.0, Arg::num);
            (db.decorate("MasterFont"), 0.015, r.x0 + border)
        } else {
            let (font, size) = text_font(db, d);
            let dx = d.prop("FontJustificationOffset").and_then(|p| p.args.first()).map_or(0.0, Arg::num);
            (font, size, r.x0 + dx)
        };
        Some(db.caret_index(&font, size, text, x - x0))
    }

    /// Replaces a frame's anchors with one point (FUN_6f111600 after clearing).
    pub fn set_point(&mut self, name: &str, point: FramePoint, relative: &str, relative_point: FramePoint, x: f32, y: f32) {
        let rel = self.get(relative);
        if let Some(i) = self.get(name) {
            self.frames[i].all_points = false;
            self.frames[i].points.retain(|p| p.point != point);
            self.frames[i].points.push(Point { point, relative: rel, relative_point, x, y });
        }
    }

    /// Places each text area's TextAreaScrollBar along its right edge.
    pub fn place_text_area_scroll_bars(&mut self) {
        for i in 0..self.frames.len() {
            if self.frames[i].def.kind != "TEXTAREA" {
                continue;
            }
            let Some(bar) = self.frames[i].def.str("TextAreaScrollBar").map(str::to_string) else { continue };
            let Some(c) = self.frames[i].children.iter().copied().find(|&c| self.frames[c].def.name == bar) else { continue };
            // A bar placed by its own definition (the quest log's) stays there.
            if self.frames[c].def.prop("SetPoint").is_some() {
                continue;
            }
            // Its top right at the area's, in by TextAreaInset each way, and as tall as the
            // area less the inset at its top and bottom (CTextArea's FUN_6f1099f0).
            let inset = self.frames[i].def.prop("TextAreaInset").and_then(|p| p.args.first()).map_or(0.0, Arg::num);
            let f = &mut self.frames[c];
            f.all_points = false;
            f.points = vec![
                Point { point: FramePoint::TopRight, relative: Some(i), relative_point: FramePoint::TopRight, x: -inset, y: -inset },
                Point { point: FramePoint::BottomRight, relative: Some(i), relative_point: FramePoint::BottomRight, x: -inset, y: inset },
            ];
        }
    }

    pub fn clear_points(&mut self, name: &str) {
        if let Some(i) = self.get(name) {
            self.frames[i].points.clear();
            self.frames[i].all_points = false;
        }
    }

    pub fn set_size(&mut self, name: &str, w: Option<f32>, h: Option<f32>) {
        if let Some(i) = self.get(name) {
            if w.is_some() {
                self.frames[i].width = w;
            }
            if h.is_some() {
                self.frames[i].height = h;
            }
        }
    }

    pub fn set_model(&mut self, name: &str, model: &str) {
        if let Some(i) = self.get(name) {
            self.frames[i].model = Some(model.to_string());
        }
    }

    /// Visible SPRITE frames with models, in drawing order, with the point their model
    /// origin sits on (the frame's lower left; model units are interface units).
    pub fn sprites(&self) -> Vec<(usize, String, f32, f32)> {
        (1..self.frames.len())
            .filter(|&i| matches!(self.frames[i].def.kind.as_str(), "SPRITE" | "MODEL") && self.is_visible(i))
            .filter_map(|i| {
                let f = &self.frames[i];
                let r = f.rect?;
                Some((i, f.model.clone()?, r.x0, r.y0))
            })
            .collect()
    }

    pub fn is_visible(&self, mut i: usize) -> bool {
        loop {
            if !self.frames[i].visible {
                return false;
            }
            match self.frames[i].parent {
                Some(p) => i = p,
                None => return true,
            }
        }
    }
}

/// A draw command in interface coordinates.
#[derive(Clone, Debug)]
pub enum Draw {
    Image {
        texture: String,
        rect: Rect,
        /// Left, top, right, bottom texture coordinates.
        uv: [f32; 4],
        color: [f32; 4],
        blend: Blend,
        /// The image is stored rotated a quarter turn: screen x follows texture v.
        rotated: bool,
    },
    Text {
        font: String,
        size: f32,
        rect: Rect,
        text: String,
        color: [f32; 4],
        justify_h: Justify,
        justify_v: Justify,
        /// Shadow color and offset.
        shadow: Option<([f32; 4], f32, f32)>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Alpha,
    AlphaKey,
    Add,
    /// The texture's alpha ignored: a backdrop's background without BackdropBlendAll.
    Opaque,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
    Start,
    Middle,
    End,
}

fn texcoord(d: &Def) -> [f32; 4] {
    let tc = d.prop("TexCoord").map(|p| p.args.iter().map(Arg::num).collect::<Vec<_>>());
    match tc.as_deref() {
        Some([l, r, t, b]) => [*l, *t, *r, *b],
        _ => [0.0, 0.0, 1.0, 1.0],
    }
}

fn color_prop(p: Option<&Prop>, default: [f32; 4]) -> [f32; 4] {
    match p {
        Some(p) if p.args.len() >= 3 => {
            let a: Vec<f32> = p.args.iter().map(Arg::num).collect();
            [a[0], a[1], a[2], a.get(3).copied().unwrap_or(1.0)]
        }
        _ => default,
    }
}

impl FrameTree {
    /// Builds draw commands for visible frames in tree order.
    pub fn draw(&self, db: &FrameDb) -> Vec<Draw> {
        let mut out = Vec::new();
        self.draw_frame(db, 0, &mut out);
        // An open popup list covers everything else.
        if let Some(p) = self.open_popup() {
            self.draw_popup_list(db, p, &mut out);
        }
        out
    }

    /// One frame and those in it: a dialog, over what a screen draws on its frames.
    pub fn draw_one(&self, db: &FrameDb, name: &str) -> Vec<Draw> {
        let mut out = Vec::new();
        if let Some(i) = self.get(name).filter(|&i| self.is_visible(i)) {
            self.draw_frame(db, i, &mut out);
        }
        out
    }

    /// The parts of a popup menu: its MENU frame, title text frame, and arrow frame.
    fn popup_parts(&self, i: usize) -> (Option<usize>, Option<usize>, Option<usize>) {
        let f = &self.frames[i];
        let child = |key: &str| f.def.str(key).and_then(|n| f.children.iter().copied().find(|&c| self.frames[c].def.name == n));
        (f.pulldown.or_else(|| child("PopupMenuFrame")), child("PopupTitleFrame"), child("PopupArrowFrame"))
    }

    fn popup_font(&self, db: &FrameDb, d: &Def) -> (String, f32) {
        match d.prop("FrameFont") {
            Some(p) => (db.decorate(p.args.first().map(Arg::as_str).unwrap_or("MasterFont")), p.args.get(1).map_or(0.011, Arg::num)),
            None => (db.decorate("MasterFont"), 0.011),
        }
    }

    /// A closed popup menu: its backdrop, the chosen entry as its title, and its arrow
    /// at the right inside PopupButtonInset.
    fn draw_popup(&self, db: &FrameDb, i: usize, out: &mut Vec<Draw>) {
        let f = &self.frames[i];
        let Some(r) = f.rect else { return };
        let d = f.def.clone();
        let file = |n: &str| if d.has("DecorateFileNames") { db.decorate(n) } else { n.to_string() };
        let key = if !f.enabled { "ControlDisabledBackdrop" } else if f.pushed || f.open { "ControlPushedBackdrop" } else { "ControlBackdrop" };
        let name = d.str(key).or_else(|| d.str("ControlBackdrop"));
        if let Some(bd) = name.and_then(|n| f.children.iter().map(|&c| &self.frames[c]).find(|c| c.def.name == n)) {
            self.draw_backdrop_with(db, &bd.def, bd.texture.as_deref(), r, &file, out);
        }
        let (_, title, arrow) = self.popup_parts(i);
        let text = f.items.get(f.selected).cloned().or_else(|| f.text.clone()).unwrap_or_default();
        if let Some(t) = title {
            let td = self.frames[t].def.clone();
            let (font, size) = self.popup_font(db, &td);
            // The title's text frame offsets it by FontJustificationOffset.
            let text_def = td.str("ButtonText").and_then(|n| self.frames[t].children.iter().map(|&c| &self.frames[c]).find(|c| c.def.name == n)).map(|c| c.def.clone());
            let off = text_def.as_ref().and_then(|d| d.prop("FontJustificationOffset")).and_then(|p| p.args.first().map(Arg::num)).unwrap_or(0.01);
            // A disabled popup's title takes its FontDisabledColor, which the standard
            // templates leave unset: white, as in the original.
            let color = match (f.enabled, text_def.as_ref()) {
                (false, Some(d)) => color_prop(d.prop("FontDisabledColor").or_else(|| d.prop("FontColor")), [1.0; 4]),
                (_, Some(d)) => color_prop(d.prop("FontColor"), [1.0; 4]),
                _ => [1.0; 4],
            };
            out.push(Draw::Text { font, size, rect: Rect { x0: r.x0 + off, ..r }, text, color, justify_h: Justify::Start, justify_v: Justify::Middle, shadow: None });
        }
        if let Some(a) = arrow {
            let ad = self.frames[a].def.clone();
            let inset = d.num("PopupButtonInset").unwrap_or(0.01);
            let (w, h) = (ad.num("Width").unwrap_or(0.011), ad.num("Height").unwrap_or(0.011));
            let cy = (r.y0 + r.y1) / 2.0;
            let ar = Rect { x0: r.x1 - inset - w, x1: r.x1 - inset, y0: cy - h / 2.0, y1: cy + h / 2.0 };
            // A disabled popup's arrow shows its ControlDisabledBackdrop, which the
            // standard arrow has none of.
            let key = if f.enabled { "ControlBackdrop" } else { "ControlDisabledBackdrop" };
            if let Some(bd) = ad.str(key).and_then(|n| self.frames[a].children.iter().map(|&c| &self.frames[c]).find(|c| c.def.name == n)) {
                let afile = |n: &str| if bd.def.has("DecorateFileNames") { db.decorate(n) } else { n.to_string() };
                self.draw_backdrop_with(db, &bd.def, bd.texture.as_deref(), ar, &afile, out);
            }
        }
    }

    fn draw_popup_list(&self, db: &FrameDb, p: usize, out: &mut Vec<Draw>) {
        let Some((r, item_h, border)) = self.popup_list(p) else { return };
        let (menu, _, _) = self.popup_parts(p);
        let Some(m) = menu else { return };
        let md = self.frames[m].def.clone();
        let file = |n: &str| if md.has("DecorateFileNames") { db.decorate(n) } else { n.to_string() };
        if let Some(bd) = md.str("ControlBackdrop").and_then(|n| self.frames[m].children.iter().map(|&c| &self.frames[c]).find(|c| c.def.name == n)) {
            self.draw_backdrop_with(db, &bd.def, bd.texture.as_deref(), r, &file, out);
        }
        let (font, size) = self.popup_font(db, &md);
        let highlight = color_prop(md.prop("MenuTextHighlightColor"), [1.0, 0.8, 0.0, 1.0]);
        for (k, item) in self.frames[p].items.iter().enumerate() {
            let y1 = r.y1 - border - k as f32 * item_h;
            let row = Rect { x0: r.x0 + border, x1: r.x1 - border, y0: y1 - item_h, y1 };
            if let Some(img) = self.frames[p].item_images.get(k) {
                let inset = item_h * 0.15;
                let sw = Rect { x0: row.x0 + inset, x1: row.x1 - inset, y0: row.y0 + inset, y1: row.y1 - inset };
                out.push(Draw::Image { texture: img.clone(), rect: sw, uv: [0.0, 0.0, 1.0, 1.0], color: [1.0; 4], blend: Blend::Alpha, rotated: false });
                if self.pointer_in(row) {
                    out.push(Draw::Image { texture: String::new(), rect: row, uv: [0.0, 0.0, 1.0, 1.0], color: [1.0, 1.0, 1.0, 0.25], blend: Blend::Alpha, rotated: false });
                }
                continue;
            }
            let color = if self.pointer_in(row) { highlight } else { [1.0; 4] };
            out.push(Draw::Text { font: font.clone(), size, rect: row, text: item.clone(), color, justify_h: Justify::Start, justify_v: Justify::Middle, shadow: None });
        }
    }

    fn pointer_in(&self, r: Rect) -> bool {
        r.contains(self.pointer.0, self.pointer.1)
    }

    fn draw_frame(&self, db: &FrameDb, i: usize, out: &mut Vec<Draw>) {
        let f = &self.frames[i];
        if !f.visible {
            return;
        }
        if let Some(r) = f.rect {
            self.draw_self(db, i, r, out);
        }
        if self.is_popup(i) {
            self.draw_popup(db, i, out);
            return;
        }
        for &c in &f.children {
            // Control state backdrops are drawn by their owning control; a scroll bar's
            // thumb is a part of its own, placed by place_scroll_bar_parts.
            let thumb = f.def.kind == "SCROLLBAR" && f.def.str("SliderThumbButtonFrame") == Some(self.frames[c].def.name.as_str());
            if self.is_state_backdrop(i, c) && !thumb {
                continue;
            }
            // A text area's scroll bar shows only when its lines outgrow it.
            if f.def.kind == "TEXTAREA" && f.def.str("TextAreaScrollBar") == Some(self.frames[c].def.name.as_str()) && !self.text_area_overflows(db, i) {
                continue;
            }
            self.draw_frame(db, c, out);
        }
    }

    fn is_state_backdrop(&self, owner: usize, child: usize) -> bool {
        let name = &self.frames[child].def.name;
        let d = &self.frames[owner].def;
        [
            "ControlBackdrop",
            "ControlPushedBackdrop",
            "ControlDisabledBackdrop",
            "ControlDisabledPushedBackdrop",
            "ControlMouseOverHighlight",
            "ControlFocusHighlight",
            "SliderThumbButtonFrame",
            "CheckBoxCheckHighlight",
            "CheckBoxDisabledCheckHighlight",
        ]
        .iter()
            .any(|k| d.str(k).is_some_and(|n| n == name))
    }

    /// A text area's font, line height and gap, and inset, and its text wrapped to it.
    fn text_area_lines(&self, db: &FrameDb, i: usize, r: Rect) -> ((String, f32), f32, f32, f32, Vec<String>) {
        let f = &self.frames[i];
        let d = &f.def;
        let inset = d.prop("TextAreaInset").and_then(|p| p.args.first()).map_or(0.0, Arg::num);
        let line_h = d.prop("TextAreaLineHeight").and_then(|p| p.args.first()).map_or(0.015, Arg::num);
        let gap = d.prop("TextAreaLineGap").and_then(|p| p.args.first()).map_or(0.0, Arg::num);
        // Without a FrameFont, MasterFont at the size measured from the original.
        let (font, size) = match d.prop("FrameFont") {
            Some(p) => (db.decorate(p.args.first().map(Arg::as_str).unwrap_or("MasterFont")), p.args.get(1).map_or(0.012, Arg::num)),
            None => (db.decorate("MasterFont"), 0.012),
        };
        let text = f.text.clone().unwrap_or_default();
        // Lines wrap short of the scroll bar, shown or not, and 0.0165 more (FUN_6f10a280);
        // an area without a TextAreaScrollBar has CTextArea's own, 0.03 wide.
        let bar = d.str("TextAreaScrollBar").and_then(|n| f.children.iter().map(|&c| &self.frames[c]).find(|c| c.def.name == n));
        let bar_w = bar.map_or(0.03, |b| b.width.or_else(|| b.def.num("Width")).unwrap_or(0.0));
        let w = (r.w() - 2.0 * inset - bar_w - 0.0165).max(0.0);
        let lines: Vec<String> = text_lines(&text).into_iter().flat_map(|l| if l.trim().is_empty() { vec![String::new()] } else { db.wrap(&font, size, l, w) }).collect();
        ((font, size), line_h, gap, inset, lines)
    }

    fn text_area_overflows(&self, db: &FrameDb, i: usize) -> bool {
        let Some(r) = self.frames[i].rect else { return false };
        let (_, line_h, gap, inset, lines) = self.text_area_lines(db, i, r);
        let rows = (((r.h() - 2.0 * inset) / (line_h + gap)).floor() as usize).max(1);
        lines.len() > rows
    }

    fn draw_self(&self, db: &FrameDb, i: usize, r: Rect, out: &mut Vec<Draw>) {
        let f = &self.frames[i];
        let d = &f.def;
        let decorate = d.has("DecorateFileNames");
        let file = |name: &str| if decorate { db.decorate(name) } else { name.to_string() };
        match (d.block.as_str(), d.kind.as_str()) {
            ("Texture", _) => {
                // A screen may replace the file (set_model), as the info panel's icons do.
                let Some(name) = f.model.as_deref().or(d.str("File")) else { return };
                let uv = texcoord(d);
                let blend = match d.str("AlphaMode") {
                    Some("ALPHAKEY") => Blend::AlphaKey,
                    Some("ADD") => Blend::Add,
                    _ => Blend::Alpha,
                };
                let parent_decorates = f.parent.is_some_and(|p| self.frames[p].def.has("DecorateFileNames"));
                let path = if decorate || parent_decorates { db.decorate(name) } else { name.to_string() };
                out.push(Draw::Image { texture: path, rect: r, uv, color: [1.0; 4], blend, rotated: false });
            }
            (_, "BACKDROP") => self.draw_backdrop_with(db, d, f.texture.as_deref(), r, &file, out),
            // A text area: its ControlBackdrop, then its text wrapped inside
            // TextAreaInset, TextAreaLineHeight apart, from its scroll line down.
            (_, "TEXTAREA") => {
                if let Some(bd) = d.str("ControlBackdrop").and_then(|n| f.children.iter().map(|&c| &self.frames[c]).find(|c| c.def.name == n)) {
                    self.draw_backdrop_with(db, &bd.def, bd.texture.as_deref(), r, &file, out);
                }
                let ((font, size), line_h, gap, inset, lines) = self.text_area_lines(db, i, r);
                let rows = (((r.h() - 2.0 * inset) / (line_h + gap)).floor() as usize).max(1);
                let start = f.selected.min(lines.len().saturating_sub(1));
                for (k, line) in lines.iter().skip(start).take(rows).enumerate() {
                    let y1 = r.y1 - inset - k as f32 * (line_h + gap);
                    let rect = Rect { x0: r.x0 + inset, x1: r.x1 - inset, y0: y1 - line_h, y1 };
                    out.push(Draw::Text { font: font.clone(), size, rect, text: line.clone(), color: [1.0; 4], justify_h: Justify::Start, justify_v: Justify::Middle, shadow: None });
                }
            }
            // A simple check box: its normal or pushed texture, and its checked texture over
            // it while checked (each a Texture template or a decorated file name).
            (_, "SIMPLECHECKBOX") => {
                let key = if f.pushed { "PushedTexture" } else { "NormalTexture" };
                for k in [key, if f.checked { "CheckedTexture" } else { "" }] {
                    let Some(n) = d.str(k) else { continue };
                    let (name, uv) = match db.templates.get(n).map(|t| db.resolve(t)) {
                        Some(t) => (t.str("File").map(|s| s.to_string()).unwrap_or_default(), texcoord(&t)),
                        None => (n.to_string(), [0.0, 0.0, 1.0, 1.0]),
                    };
                    out.push(Draw::Image { texture: db.decorate(&name), rect: r, uv, color: [1.0; 4], blend: Blend::Alpha, rotated: false });
                }
            }
            // A simple status bar: its BarTexture filled to its value (0 to 1) from the left.
            (_, "SIMPLESTATUSBAR") => {
                if let Some(n) = d.str("BarTexture") {
                    let v = f.value.clamp(0.0, 1.0);
                    let rect = Rect { x1: r.x0 + r.w() * v, ..r };
                    out.push(Draw::Image { texture: file(n), rect, uv: [0.0, 0.0, v, 1.0], color: [1.0; 4], blend: Blend::Alpha, rotated: false });
                }
            }
            (_, "SIMPLEBUTTON") => {
                let key = if !f.enabled { "DisabledTexture" } else if f.pushed { "PushedTexture" } else { "NormalTexture" };
                for k in [key, if f.hovered && f.enabled { "UseHighlight" } else { "" }] {
                    let Some(t) = d.str(k).and_then(|n| db.templates.get(n)) else { continue };
                    let t = db.resolve(t);
                    let Some(name) = t.str("File") else { continue };
                    let uv = texcoord(&t);
                    let blend = if t.str("AlphaMode") == Some("ADD") { Blend::Add } else { Blend::Alpha };
                    out.push(Draw::Image { texture: db.decorate(name), rect: r, uv, color: [1.0; 4], blend, rotated: false });
                }
                let tkey = if !f.enabled { "DisabledText" } else if f.hovered { "HighlightText" } else { "NormalText" };
                if let Some(p) = d.prop(tkey) {
                    let tmpl = p.args.first().map(Arg::as_str).and_then(|n| db.templates.get(n)).map(|t| db.resolve(t));
                    let text = f.text.clone().or_else(|| p.args.get(1).map(|a| db.string(a.as_str()))).unwrap_or_default();
                    let (font, size) = tmpl.as_ref().and_then(|t| t.prop("Font")).map_or((db.decorate("MasterFont"), 0.01), |p| {
                        (db.decorate(p.args.first().map(Arg::as_str).unwrap_or("MasterFont")), p.args.get(1).map_or(0.01, Arg::num))
                    });
                    let color = color_prop(tmpl.as_ref().and_then(|t| t.prop("FontColor")), [1.0; 4]);
                    out.push(Draw::Text { font, size, rect: r, text, color, justify_h: Justify::Middle, justify_v: Justify::Middle, shadow: None });
                }
            }
            (_, "TEXT") | ("String", _) => {
                let Some(text) = &f.text else { return };
                let (font, size) = text_font(db, d);
                let justify = |k: &str, def: Justify| match d.str(k) {
                    Some("JUSTIFYLEFT") | Some("JUSTIFYTOP") => Justify::Start,
                    Some("JUSTIFYRIGHT") | Some("JUSTIFYBOTTOM") => Justify::End,
                    Some(_) => Justify::Middle,
                    None => def,
                };
                // Text owned by a button takes the button's state color: disabled, under
                // the pointer (highlighted), or its own (as captured from the original's
                // glue buttons).
                let owner = f.parent.map(|p| &self.frames[p]).filter(|p| p.def.str("ButtonText") == Some(f.def.name.as_str()));
                let color_key = match owner {
                    Some(o) if !o.enabled => "FontDisabledColor",
                    Some(o) if o.hovered && !self.plain_button_text => "FontHighlightColor",
                    _ => "FontColor",
                };
                // CTextFrame starts white (0xffffffff) until FontColor sets it.
                let color = f.color.unwrap_or_else(|| color_prop(d.prop(color_key).or_else(|| d.prop("FontColor")), [1.0; 4]));
                // Without a size, the text sizes itself around the anchored point.  An edit
                // box's text runs from its left.
                let edit_text = f.parent.is_some_and(|p| self.frames[p].def.str("EditTextFrame") == Some(f.def.name.as_str()));
                let (mut jh, mut jv) = (justify("FontJustificationH", if edit_text { Justify::Start } else { Justify::Middle }), justify("FontJustificationV", Justify::Middle));
                // Sized to its text, it starts at its left edge whatever its justification.
                if f.fitted {
                    jh = Justify::Start;
                }
                let mut r = r;
                if r.w() < 1e-6 {
                    let (ax, x) = (f.anchor.0, r.x0);
                    r.x0 = x - 2.0 * ax;
                    r.x1 = x + 2.0 * (1.0 - ax);
                    jh = if ax < 0.25 { Justify::Start } else if ax > 0.75 { Justify::End } else { Justify::Middle };
                }
                if r.h() < 1e-6 {
                    let (ay, y) = (f.anchor.1, r.y0);
                    r.y0 = y - 2.0 * ay;
                    r.y1 = y + 2.0 * (1.0 - ay);
                    jv = if ay > 0.75 { Justify::Start } else if ay < 0.25 { Justify::End } else { Justify::Middle };
                }
                // FontJustificationOffset moves the text from where it is justified.
                let r = match d.prop("FontJustificationOffset") {
                    Some(p) => {
                        let (dx, dy) = (p.args.first().map_or(0.0, Arg::num), p.args.get(1).map_or(0.0, Arg::num));
                        Rect { x0: r.x0 + dx, x1: r.x1 + dx, y0: r.y0 + dy, y1: r.y1 + dy }
                    }
                    None => r,
                };
                // A pressed button moves its text by ButtonPushedTextOffset.
                let r = match owner.filter(|o| o.pushed).and_then(|o| o.def.prop("ButtonPushedTextOffset")) {
                    Some(p) => {
                        let (dx, dy) = (p.args.first().map_or(0.0, Arg::num), p.args.get(1).map_or(0.0, Arg::num));
                        Rect { x0: r.x0 + dx, x1: r.x1 + dx, y0: r.y0 + dy, y1: r.y1 + dy }
                    }
                    None => r,
                };
                let shadow = d.prop("FontShadowOffset").map(|p| {
                    let c = color_prop(d.prop("FontShadowColor"), [0.0, 0.0, 0.0, 1.0]);
                    (c, p.args.first().map_or(0.0, Arg::num), p.args.get(1).map_or(0.0, Arg::num))
                });
                if let Some(k) = f.caret {
                    out.push(db.caret_draw(&font, size, r, text, k, color, shadow));
                }
                out.push(Draw::Text {
                    font,
                    size,
                    rect: r,
                    text: text.clone(),
                    color,
                    justify_h: jh,
                    justify_v: jv,
                    shadow,
                });
            }
            // A slider: its backdrop, then its thumb at its value.
            (_, "SLIDER") => {
                let key = if f.enabled { "ControlBackdrop" } else { "ControlDisabledBackdrop" };
                if let Some(bd) = d.str(key).or_else(|| d.str("ControlBackdrop")).and_then(|n| f.children.iter().map(|&c| &self.frames[c]).find(|c| c.def.name == n)) {
                    self.draw_backdrop_with(db, &bd.def, bd.texture.as_deref(), r, &file, out);
                }
                if let (Some(t), Some(tr)) = (self.slider_thumb(i), self.thumb_rect(i)) {
                    let th = &self.frames[t];
                    let key = if f.enabled { "ControlBackdrop" } else { "ControlDisabledBackdrop" };
                    if let Some(bd) = th.def.str(key).or_else(|| th.def.str("ControlBackdrop")).and_then(|n| th.children.iter().map(|&c| &self.frames[c]).find(|c| c.def.name == n)) {
                        self.draw_backdrop_with(db, &bd.def, bd.texture.as_deref(), tr, &file, out);
                    }
                }
            }
            // A SLASHCHATBOX (The Frozen Throne's lobby chat line) is a CEditBox
            // (CSlashChatBox's constructor, FUN_6f2a6bb0, builds one first) and shows its
            // backdrop as one does.
            (_, "GLUETEXTBUTTON") | (_, "GLUEBUTTON") | (_, "TEXTBUTTON") | (_, "BUTTON") | (_, "GLUECHECKBOX") | (_, "CHECKBOX") | (_, "CONTROL") | (_, "EDITBOX") | (_, "GLUEEDITBOX") | (_, "SLASHCHATBOX") | (_, "SCROLLBAR") => {
                let key = match (f.enabled, f.pushed || f.latched) {
                    (false, true) if d.str("ControlDisabledPushedBackdrop").is_some() => "ControlDisabledPushedBackdrop",
                    (false, _) => "ControlDisabledBackdrop",
                    (true, true) => "ControlPushedBackdrop",
                    (true, false) => "ControlBackdrop",
                };
                let name = d.str(key).or_else(|| d.str("ControlBackdrop"));
                if let Some(bd) = name.and_then(|n| f.children.iter().map(|&c| &self.frames[c]).find(|c| c.def.name == n)) {
                    self.draw_backdrop_with(db, &bd.def, bd.texture.as_deref(), r, &file, out);
                }
                // A checked box shows its CheckBoxCheckHighlight (its disabled one when
                // disabled).
                if f.checked {
                    let key = if f.enabled { "CheckBoxCheckHighlight" } else { "CheckBoxDisabledCheckHighlight" };
                    if let Some(h) = d.str(key).and_then(|n| f.children.iter().map(|&c| &self.frames[c]).find(|c| c.def.name == n)) {
                        if let Some(tex) = h.def.str("HighlightAlphaFile") {
                            let texture = if h.def.has("DecorateFileNames") { db.decorate(tex) } else { file(tex) };
                            let blend = if h.def.str("HighlightAlphaMode") == Some("ADD") { Blend::Add } else { Blend::Alpha };
                            out.push(Draw::Image { texture, rect: r, uv: [0.0, 0.0, 1.0, 1.0], color: [1.0; 4], blend, rotated: false });
                        }
                    }
                }
                if f.hovered && f.enabled {
                    if let Some(h) = d.str("ControlMouseOverHighlight").and_then(|n| f.children.iter().map(|&c| &self.frames[c]).find(|c| c.def.name == n)) {
                        if let Some(tex) = h.def.str("HighlightAlphaFile") {
                            // A skin name under DecorateFileNames (the menus' and script
                            // dialogs' EscMenuButtonMouseOverHighlight).
                            let texture = if h.def.has("DecorateFileNames") { db.decorate(tex) } else { tex.to_string() };
                            out.push(Draw::Image { texture, rect: r, uv: [0.0, 0.0, 1.0, 1.0], color: [1.0; 4], blend: Blend::Add, rotated: false });
                        }
                    }
                }
                // An edit box without an EditTextFrame shows its text in its own text frame
                // (CEditBox's +0x254): MasterFont, white, from its left past EditBorderSize,
                // 0.015 high as measured from the original's Game Port box.
                if matches!(d.kind.as_str(), "EDITBOX" | "GLUEEDITBOX" | "SLASHCHATBOX") && d.str("EditTextFrame").is_none() {
                    let border = d.prop("EditBorderSize").and_then(|p| p.args.first()).map_or(0.0, Arg::num);
                    let rect = Rect { x0: r.x0 + border, x1: r.x1 - border, y0: r.y0, y1: r.y1 };
                    let (font, text) = (db.decorate("MasterFont"), f.text.as_deref().unwrap_or(""));
                    if let Some(k) = f.caret {
                        out.push(db.caret_draw(&font, 0.015, rect, text, k, [1.0; 4], None));
                    }
                    if !text.is_empty() {
                        out.push(Draw::Text { font, size: 0.015, rect, text: text.to_string(), color: [1.0; 4], justify_h: Justify::Start, justify_v: Justify::Middle, shadow: None });
                    }
                }
            }
            _ => {}
        }
    }

    /// Draws a backdrop definition built by a screen (CToolTipWar3's box) over `r`.
    pub fn backdrop(&self, db: &FrameDb, d: &Def, r: Rect, out: &mut Vec<Draw>) {
        let file = |n: &str| db.decorate(n);
        self.draw_backdrop(db, d, r, &file, out);
    }

    fn draw_backdrop(&self, db: &FrameDb, d: &Def, r: Rect, owner_file: &dyn Fn(&str) -> String, out: &mut Vec<Draw>) {
        self.draw_backdrop_with(db, d, None, r, owner_file, out);
    }

    /// Sets a backdrop's background texture (a file name, decorated by the skin).
    pub fn set_texture(&mut self, name: &str, texture: &str) {
        if let Some(i) = self.get(name) {
            self.frames[i].texture = Some(texture.to_string());
        }
    }

    /// A backdrop, with `background` in place of its BackdropBackground.
    fn draw_backdrop_with(&self, db: &FrameDb, d: &Def, background: Option<&str>, r: Rect, owner_file: &dyn Fn(&str) -> String, out: &mut Vec<Draw>) {
        let color = [1.0; 4];
        // A backdrop decorates its file names when it or its owner says so.
        let own = |n: &str| db.decorate(n);
        let file: &dyn Fn(&str) -> String = if d.has("DecorateFileNames") { &own } else { owner_file };
        let insets: Vec<f32> = d.prop("BackdropBackgroundInsets").map(|p| p.args.iter().map(Arg::num).collect()).unwrap_or_default();
        let ins = |i: usize| insets.get(i).copied().unwrap_or(0.0);
        // The edge goes over the background, but under a texture a screen set (the score
        // screen's ally color button, whose corners would cover it).
        if background.is_none() {
            self.draw_backdrop_edges_after(d, r, file, out);
            return;
        }
        self.draw_backdrop_edges(d, r, file, out);
        if let Some(bg) = background {
            let inner = Rect { x0: r.x0 + ins(0), x1: r.x1 - ins(1), y1: r.y1 - ins(2), y0: r.y0 + ins(3) };
            let mut uv = [0.0, 0.0, 1.0, 1.0];
            // A texture set by a screen covers the backdrop rather than tiling.
            if d.has("BackdropTileBackground") && background.is_none() {
                let s = d.num("BackdropBackgroundSize").unwrap_or(inner.w()).max(1e-4);
                uv = [0.0, 0.0, inner.w() / s, inner.h() / s];
            }
            if d.has("BackdropMirrored") {
                uv = [uv[2], uv[1], uv[0], uv[3]];
            }
            out.push(Draw::Image { texture: file(bg), rect: inner, uv, color, blend: Blend::Alpha, rotated: false });
        }
    }

    /// A backdrop's background, then its edge.
    fn draw_backdrop_edges_after(&self, d: &Def, r: Rect, file: &dyn Fn(&str) -> String, out: &mut Vec<Draw>) {
        let insets: Vec<f32> = d.prop("BackdropBackgroundInsets").map(|p| p.args.iter().map(Arg::num).collect()).unwrap_or_default();
        let ins = |i: usize| insets.get(i).copied().unwrap_or(0.0);
        if let Some(bg) = d.str("BackdropBackground") {
            let inner = Rect { x0: r.x0 + ins(0), x1: r.x1 - ins(1), y1: r.y1 - ins(2), y0: r.y0 + ins(3) };
            let mut uv = [0.0, 0.0, 1.0, 1.0];
            if d.has("BackdropTileBackground") {
                let s = d.num("BackdropBackgroundSize").unwrap_or(inner.w()).max(1e-4);
                uv = [0.0, 0.0, inner.w() / s, inner.h() / s];
            }
            if d.has("BackdropMirrored") {
                uv = [uv[2], uv[1], uv[0], uv[3]];
            }
            // Only BackdropBlendAll blends the background; the edges always blend.
            let blend = if d.has("BackdropBlendAll") { Blend::Alpha } else { Blend::Opaque };
            out.push(Draw::Image { texture: file(bg), rect: inner, uv, color: [1.0; 4], blend, rotated: false });
        }
        self.draw_backdrop_edges(d, r, file, out);
    }

    /// A backdrop's edge: its corners and sides from BackdropEdgeFile.
    fn draw_backdrop_edges(&self, d: &Def, r: Rect, file: &dyn Fn(&str) -> String, out: &mut Vec<Draw>) {
        let color = [1.0; 4];
        let Some(edge) = d.str("BackdropEdgeFile") else { return };
        let edge = file(edge);
        let c = d.num("BackdropCornerSize").unwrap_or(0.0);
        if c <= 0.0 {
            return;
        }
        let flags = d.str("BackdropCornerFlags").unwrap_or("UL|UR|BL|BR|T|L|B|R");
        let has = |f: &str| flags.split('|').any(|x| x == f);
        // The edge texture holds eight square pieces side by side: left, right, top,
        // bottom, upper-left, upper-right, lower-left, lower-right.
        let piece = |i: f32| [i / 8.0, 0.0, (i + 1.0) / 8.0, 1.0];
        let mut push = |rect: Rect, uv: [f32; 4], rotated: bool| out.push(Draw::Image { texture: edge.clone(), rect, uv, color, blend: Blend::Alpha, rotated });
        // As CBackdropFrame::OnUpdateModels (FUN_6f0f8a30) builds them: the corners, then
        // the sides over them.  A side repeats its piece once a corner size, the count
        // never below 0; the left and right sides reach 0.95 of a corner size into the
        // corners, their pieces running down from the top, and the top and bottom
        // sides run between the corners, their pieces running leftward from the right.
        if has("UL") {
            push(Rect { x0: r.x0, x1: r.x0 + c, y0: r.y1 - c, y1: r.y1 }, piece(4.0), false);
        }
        if has("UR") {
            push(Rect { x0: r.x1 - c, x1: r.x1, y0: r.y1 - c, y1: r.y1 }, piece(5.0), false);
        }
        if has("BL") {
            push(Rect { x0: r.x0, x1: r.x0 + c, y0: r.y0, y1: r.y0 + c }, piece(6.0), false);
        }
        if has("BR") {
            push(Rect { x0: r.x1 - c, x1: r.x1, y0: r.y0, y1: r.y0 + c }, piece(7.0), false);
        }
        let (vx, vy) = ((r.h() / c - 2.0).max(0.0), (r.w() / c - 2.0).max(0.0));
        let side = 0.95 * c;
        if has("L") {
            let u = piece(0.0);
            push(Rect { x0: r.x0, x1: r.x0 + c, y0: r.y0 + side, y1: r.y1 - side }, [u[0], 0.0, u[2], vx], false);
        }
        if has("R") {
            let u = piece(1.0);
            push(Rect { x0: r.x1 - c, x1: r.x1, y0: r.y0 + side, y1: r.y1 - side }, [u[0], 0.0, u[2], vx], false);
        }
        // Top and bottom pieces are stored rotated a quarter turn, their outer side at the
        // piece's left for the top edge and its right for the bottom edge.
        if has("T") {
            let u = piece(2.0);
            push(Rect { x0: r.x0 + c, x1: r.x1 - c, y0: r.y1 - c, y1: r.y1 }, [u[2], vy, u[0], 0.0], true);
        }
        if has("B") {
            let u = piece(3.0);
            push(Rect { x0: r.x0 + c, x1: r.x1 - c, y0: r.y0, y1: r.y0 + c }, [u[2], vy, u[0], 0.0], true);
        }
    }
}

/// How many lines text takes when broken at its line breaks and then wrapped to `max_w`
/// (as the renderer and FrameDb::wrap break it).
fn wrap_lines(font: Option<&fontdue::Font>, size: f32, text: &str, max_w: f32) -> usize {
    let width = |s: &str| match font {
        Some(f) => line_width(f, size, s),
        None => s.chars().count() as f32 * size * 0.5,
    };
    let mut n = 0;
    for para in text_lines(text) {
        let mut cur = String::new();
        n += 1;
        for word in para.split(' ') {
            let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
            if !cur.is_empty() && width(&cand) > max_w {
                n += 1;
                cur = word.to_string();
            } else {
                cur = cand;
            }
        }
    }
    n
}

/// The height in pixels of the screen text is measured for (FrameDb::set_screen), 0
/// until one is set.
static SCREEN_HEIGHT: AtomicU32 = AtomicU32::new(0);

/// Pixels per interface unit on the screen text is measured for (768 high until one is
/// set).
pub fn text_px_per_unit() -> f32 {
    match SCREEN_HEIGHT.load(Ordering::Relaxed) {
        0 => 768.0 / UI_HEIGHT,
        h => h as f32 / UI_HEIGHT,
    }
}

/// The size in pixels text `size` high is drawn at (as the renderer rounds it).
pub fn text_px(size: f32) -> f32 {
    (size * text_px_per_unit()).round().max(1.0)
}

/// How far the pen moves past `c`, toward `next`, at `px`, as the original sets text
/// (FUN_6f12b0f0, from its layout FUN_6f12e260 and its measures FUN_6f12efb0 and
/// FUN_6f12f310, under a western locale): the glyph's advance or its bitmap's width,
/// whichever is less, plus the pair's kerning from the font (only when negative), rounded
/// up to a whole pixel; "11", "1l", and "l1" take a pixel more.  A glyph without a bitmap
/// (a space) is a quarter of the size wide (FUN_6f1362e0).  Each glyph's bitmap is drawn
/// at the pen, its bearing dropped, so FRIZQT__.TTF's digits, set as wide as each other
/// with broad bearings, sit close ("1.27.1.7085" on the main menu), and letters a little
/// closer than their advances.  A character the font lacks neither shows nor moves the
/// pen: the glyph lookup (FUN_6f130ae0) finds none when FT_Get_Char_Index gives 0
/// (FUN_6f136290), and the layout and measures pass over it; so FRIZQT__.TTF, without
/// CJK, shows Mafarazzo TD's Chinese Town Hall tooltip as only the "2" in it.
pub fn pen_advance(font: &fontdue::Font, px: f32, c: char, next: Option<char>) -> f32 {
    if !font.has_glyph(c) {
        return 0.0;
    }
    let m = font.metrics(c, px);
    let bitmap = if m.width > 0 && m.height > 0 { m.width as f32 } else { ((px as u32 + 3) / 4) as f32 };
    let kern = next.and_then(|n| font.horizontal_kern(c, n, px)).map_or(0.0, |k| k.min(0.0));
    let pair = matches!((c, next), ('1', Some('1')) | ('1', Some('l')) | ('l', Some('1')));
    (m.advance_width.min(bitmap) + kern).ceil() + if pair { 1.0 } else { 0.0 }
}

/// A line's width in pixels at `px`, without its color codes: its characters' pen
/// advances.
pub fn line_width_px(font: &fontdue::Font, px: f32, line: &str) -> f32 {
    let chars: Vec<char> = strip_color_codes(line).chars().filter(|&c| font.has_glyph(c)).collect();
    chars.iter().enumerate().map(|(i, &c)| pen_advance(font, px, c, chars.get(i + 1).copied())).sum()
}

/// A line's width in interface units, in text `size` high, on the screen text is
/// measured for (unstretched: see FrameDb::text_width).
/// A text frame's font and height (its FrameFont or Font, else MasterFont 0.012).
fn text_font(db: &FrameDb, d: &Def) -> (String, f32) {
    match d.prop("FrameFont").or_else(|| d.prop("Font")) {
        Some(p) => (db.decorate(p.args.first().map(Arg::as_str).unwrap_or("MasterFont")), p.args.get(1).map_or(0.012, Arg::num)),
        None => (db.decorate("MasterFont"), 0.012),
    }
}

pub fn line_width(font: &fontdue::Font, size: f32, line: &str) -> f32 {
    line_width_px(font, text_px(size), line) / text_px_per_unit()
}

/// A piece of interface text, as the original's text parser (FUN_6f12c170) reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextToken {
    /// A character to draw; a '|' that starts no code stands for itself.
    Char(char),
    /// "||": one '|' (its code 3).
    Pipe,
    /// |cAARRGGBB, as 0xAARRGGBB.
    Color(u32),
    /// |r: back to the text's own color.
    Reset,
    /// A line break: \n, \r (with a \n after it, one break), or |n.
    Break,
}

impl TextToken {
    /// The character it draws, if any.
    pub fn char(self) -> Option<char> {
        match self {
            TextToken::Char(c) => Some(c),
            TextToken::Pipe => Some('|'),
            _ => None,
        }
    }
}

/// The first token of `s` and its length in bytes (FUN_6f12c170).  A |c takes the eight
/// hex digits after it, else it is no code: its '|' stands for itself, and the 'c' and
/// the rest draw.
pub fn text_token(s: &str) -> Option<(TextToken, usize)> {
    let c = s.chars().next()?;
    Some(match c {
        '\n' => (TextToken::Break, 1),
        '\r' => (TextToken::Break, if s[1..].starts_with('\n') { 2 } else { 1 }),
        '|' => match s[1..].chars().next() {
            Some('c' | 'C') => match s.get(2..10).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit())) {
                Some(h) => (TextToken::Color(u32::from_str_radix(h, 16).unwrap_or(0)), 10),
                None => (TextToken::Char('|'), 1),
            },
            Some('r' | 'R') => (TextToken::Reset, 2),
            Some('n' | 'N') => (TextToken::Break, 2),
            Some('|') => (TextToken::Pipe, 2),
            _ => (TextToken::Char('|'), 1),
        },
        c => (TextToken::Char(c), c.len_utf8()),
    })
}

/// Text cut at its line breaks, each line keeping its codes.
pub fn text_lines(s: &str) -> Vec<&str> {
    let (mut out, mut start, mut i) = (Vec::new(), 0, 0);
    while let Some((t, n)) = text_token(&s[i..]) {
        if t == TextToken::Break {
            out.push(&s[start..i]);
            start = i + n;
        }
        i += n;
    }
    out.push(&s[start..]);
    out
}

/// Text with its colors ended (|r), to go before more text in one draw; a '|' it ends
/// with stays a '|' ("||") rather than taking the |r's.
pub fn end_colors(s: &str) -> String {
    let (mut last, mut i) = (None, 0);
    while let Some((t, n)) = text_token(&s[i..]) {
        last = Some((t, i, n));
        i += n;
    }
    match last {
        Some((TextToken::Char('|'), at, 1)) => format!("{}|||r", &s[..at]),
        _ => format!("{s}|r"),
    }
}

/// The characters text draws: without its color codes, "||" as one '|', and its line
/// breaks as '\n'.
pub fn strip_color_codes(s: &str) -> String {
    let (mut out, mut i) = (String::new(), 0);
    while let Some((t, n)) = text_token(&s[i..]) {
        match t {
            TextToken::Break => out.push('\n'),
            t => out.extend(t.char()),
        }
        i += n;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interface_spans_at_most_16_by_9() {
        // Up to 16:9, and at sizes a pixel off it, the whole screen.
        for size in [(1920, 1080), (1366, 768), (1920, 1200), (1024, 768), (1280, 1024), (1080, 1920), (1, 1)] {
            assert_eq!(ui_span(size), (0, size.0));
            assert_eq!(ui_margin(size), 0.0);
        }
        // Wider, the middle.
        assert_eq!(ui_span((3440, 1440)), (440, 2560));
        assert_eq!(ui_span((5120, 1440)), (1280, 2560));
        assert!((ui_margin((5120, 1440)) - 0.4).abs() < 1e-6);
        for w in 1921..2000 {
            let (x, span) = ui_span((w, 1080));
            assert_eq!(x * 2 + span, w);
        }
        // A window with no area yet does not panic.
        assert_eq!(ui_span((0, 0)), (0, 0));
        assert_eq!(ui_margin((0, 0)), 0.0);
    }

    #[test]
    fn text_codes_read_as_the_original_reads_them() {
        assert_eq!(text_lines("a\r\nb\rc\nd|ne|Nf"), ["a", "b", "c", "d", "e", "f"]);
        assert_eq!(text_lines("a||nb"), ["a||nb"]);
        assert_eq!(strip_color_codes("a||b|cffff0000c|Rd|cxyz|"), "a|bcd|cxyz|");
        assert_eq!(text_token("|cff00ff00x"), Some((TextToken::Color(0xff00ff00), 10)));
        assert_eq!(end_colors("a|"), "a|||r");
        assert_eq!(end_colors("a||"), "a|||r");
        assert_eq!(end_colors("|cffff0000a"), "|cffff0000a|r");
    }

    /// A text area as the chat dialog's history is, its scroll bar's parts without
    /// backdrops.
    const AREA: &str = r#"
Frame "TEXTAREA" "TestArea" {
    Width 0.4,
    Height 0.1,
    FrameFont "MasterFont", 0.011, "",
    TextAreaLineHeight 0.01,
    TextAreaLineGap 0.0015,
    TextAreaInset 0.002,
    TextAreaScrollBar "TestBar",
    Frame "SCROLLBAR" "TestBar" {
        Width 0.0165,
        SliderLayoutVertical,
        ScrollBarIncButtonFrame "TestUp",
        Frame "BUTTON" "TestUp" {
            Width 0.015,
            Height 0.015,
        }
        ScrollBarDecButtonFrame "TestDown",
        Frame "BUTTON" "TestDown" {
            Width 0.015,
            Height 0.015,
        }
        SliderThumbButtonFrame "TestThumb",
        Frame "BUTTON" "TestThumb" {
            Width 0.01,
            Height 0.01,
        }
    }
}
"#;

    fn area(text: &str) -> (FrameDb, FrameTree) {
        let mut db = FrameDb::default();
        for d in fdf::parse(AREA).defs {
            db.templates.insert(d.name.clone(), d);
        }
        let mut tree = FrameTree::new(4.0 / 3.0);
        tree.create(&db, "TestArea", 0).unwrap();
        tree.set_point("TestArea", FramePoint::TopLeft, "", FramePoint::TopLeft, 0.1, -0.1);
        tree.place_text_area_scroll_bars();
        tree.bind_points();
        tree.layout();
        tree.set_text("TestArea", text);
        (db, tree)
    }

    fn center(tree: &FrameTree, name: &str) -> (f32, f32) {
        let r = tree.frames[tree.get(name).unwrap()].rect.unwrap();
        ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0)
    }

    #[test]
    fn a_text_area_scrolls_by_its_bar_and_the_wheel() {
        // 20 lines in 8 rows: 12 past the first page.
        let text: Vec<String> = (0..20).map(|k| format!("line {k}")).collect();
        let (db, mut tree) = area(&text.join("\n"));
        let (a, bar) = (tree.get("TestArea").unwrap(), tree.get("TestBar").unwrap());
        assert_eq!(tree.text_area_past(&db, "TestArea"), 12);
        // The bar: in by the inset at the area's top right, as tall as the area less it.
        let (ar, br) = (tree.frames[a].rect.unwrap(), tree.frames[bar].rect.unwrap());
        assert!((br.x1 - (ar.x1 - 0.002)).abs() < 1e-6 && (br.y1 - (ar.y1 - 0.002)).abs() < 1e-6 && (br.y0 - (ar.y0 + 0.002)).abs() < 1e-6);
        // At the newest lines its thumb is at its bottom, over the down arrow.
        tree.set_selected("TestArea", 12);
        tree.sync_text_area_bars(&db);
        assert_eq!(tree.frames[bar].range, Some((0.0, 12.0, 1.0)));
        let thumb = tree.frames[tree.get("TestThumb").unwrap()].rect.unwrap();
        assert!((thumb.y0 - (br.y0 + 0.015)).abs() < 1e-6);
        // The up arrow shows a line before.
        let (x, y) = center(&tree, "TestUp");
        tree.pointer_down(x, y);
        tree.pointer_up(x, y);
        assert_eq!(tree.frames[a].selected, 11);
        // The wheel over the area: a line down, then three up.
        let (x, y) = center(&tree, "TestArea");
        assert!(tree.wheel_text_area(x, y, -1));
        assert_eq!(tree.frames[a].selected, 12);
        assert!(tree.wheel_text_area(x, y, 3));
        assert_eq!(tree.frames[a].selected, 9);
        // The thumb dragged to the top shows the first lines.
        let (x, y) = center(&tree, "TestThumb");
        tree.pointer_down(x, y);
        tree.pointer_move(x, br.y1);
        tree.pointer_up(x, br.y1);
        assert_eq!(tree.frames[a].selected, 0);
    }

    #[test]
    fn a_text_area_whose_lines_fit_has_no_bar_to_scroll() {
        let (db, mut tree) = area("one\ntwo");
        tree.sync_text_area_bars(&db);
        assert_eq!(tree.frames[tree.get("TestBar").unwrap()].range, None);
        let (x, y) = center(&tree, "TestArea");
        assert!(!tree.wheel_text_area(x, y, 1));
    }

    #[test]
    fn a_text_area_wraps_short_of_its_scroll_bar() {
        // Without fonts a character is half the size wide: 0.0055.  The area's 0.4 less
        // the insets, the bar, and 0.0165 leaves 0.363: 64 characters fit, 69 do not.
        let fits = ["aaaa"; 13].join(" ");
        let wraps = ["aaaa"; 14].join(" ");
        let (db, tree) = area(&format!("{fits}\n{wraps}"));
        let a = tree.get("TestArea").unwrap();
        let (_, _, _, _, lines) = tree.text_area_lines(&db, a, tree.frames[a].rect.unwrap());
        assert_eq!(lines.len(), 3);
    }
}
