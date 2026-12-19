//! The game menu's Save Game and Load Game panels (EscMenuSaveGamePanel): the saved
//! games listed newest first in FileListFrame, the name being typed in the edit box,
//! and the overwrite and delete confirmations.

use std::path::{Path, PathBuf};

use w3_ui::{Draw, FrameDb, FrameTree, Justify, Rect};

/// Extension of saved games.
pub const EXTENSION: &str = "w3z";

/// LoadGame treats only this suffix as a saved game (FUN_6f1e7630).
pub fn is_save(file: &Path) -> bool {
    file.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

/// Height of a list row and its text, as the map list's (the same list widget).
const ROW: f32 = 0.0195;
/// Measured from the original's list.
const ROW_FONT: f32 = 0.0135;

/// Why a saved game chosen in the game cannot load, as the game says it in red for
/// ten seconds (FUN_6f3b0120): the file does not read as a save, or its map is gone.
pub fn load_error(data: &crate::data::GameData, db: &FrameDb, file: &Path) -> Option<String> {
    wait_writes();
    let save = w3_game::save::read(file).ok();
    let Some(save) = save.filter(|s| !s.map.is_empty()) else { return Some(db.string("SAVE_ERROR_BAD_SAVE")) };
    if data.map_of_save(&save).is_file() || data.chain.contains(&save.map) {
        return None;
    }
    let name = save.map.rsplit(['\\', '/']).next().unwrap_or_default();
    Some(db.string("SAVE_ERROR_MISSING_MAP").replacen("%s", name, 1))
}

pub enum Confirm {
    Overwrite(PathBuf),
    Delete(PathBuf),
}

pub struct SavePanel {
    /// Loading rather than saving.
    pub load: bool,
    pub dir: PathBuf,
    /// Names and files, newest first.
    pub entries: Vec<(String, PathBuf)>,
    pub hover: Option<usize>,
    pub selected: Option<usize>,
    pub text: crate::editline::EditLine,
    pub confirm: Option<Confirm>,
    list: Option<Rect>,
}

/// Saved games are packed and written on a thread of their own, one after another, so
/// the game goes on at once; each goes to `<name>.part` first and takes its name when
/// whole.
struct Writer {
    jobs: std::sync::mpsc::Sender<(PathBuf, w3_formats::w3z::SaveGame, w3_formats::container::Header)>,
    pending: std::sync::Arc<(std::sync::Mutex<usize>, std::sync::Condvar)>,
}

fn writer() -> &'static Writer {
    static WRITER: std::sync::OnceLock<Writer> = std::sync::OnceLock::new();
    WRITER.get_or_init(|| {
        let (jobs, rx) = std::sync::mpsc::channel::<(PathBuf, w3_formats::w3z::SaveGame, w3_formats::container::Header)>();
        let pending = std::sync::Arc::new((std::sync::Mutex::new(0usize), std::sync::Condvar::new()));
        let p = pending.clone();
        let _ = std::thread::Builder::new().name("save writer".into()).spawn(move || {
            for (path, save, header) in rx {
                let t = std::time::Instant::now();
                let part = path.with_extension(format!("{EXTENSION}.part"));
                let res = (|| -> std::io::Result<()> {
                    if let Some(d) = path.parent() {
                        std::fs::create_dir_all(d)?;
                    }
                    std::fs::write(&part, save.to_file(&header))?;
                    std::fs::rename(&part, &path)
                })();
                match res {
                    Ok(()) => log::info!("saved {} in {:?}", path.display(), t.elapsed()),
                    Err(e) => log::error!("saving {}: {e}", path.display()),
                }
                let (n, done) = &*p;
                *n.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
                done.notify_all();
            }
        });
        Writer { jobs, pending }
    })
}

/// Packs and writes a saved game on the writer thread.
pub fn write_later(path: PathBuf, save: w3_formats::w3z::SaveGame, header: w3_formats::container::Header) {
    let w = writer();
    *w.pending.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    if let Err(std::sync::mpsc::SendError((path, save, header))) = w.jobs.send((path, save, header)) {
        // (No writer thread: written here.)
        *w.pending.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        let res = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, save.to_file(&header)));
        if let Err(e) = res {
            log::error!("saving {}: {e}", path.display());
        }
    }
}

/// Waits until the saved games being written are on disk (before they are listed or
/// read, and before the program ends).
pub fn wait_writes() {
    let w = writer();
    let (n, done) = &*w.pending;
    let mut n = n.lock().unwrap_or_else(|e| e.into_inner());
    while *n > 0 {
        n = done.wait(n).unwrap_or_else(|e| e.into_inner());
    }
}

/// The saved games in `dir`, newest first.
pub fn saved_games(dir: &Path) -> Vec<(String, PathBuf)> {
    wait_writes();
    let mut v: Vec<(std::time::SystemTime, String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case(EXTENSION)))
        .filter_map(|p| {
            let t = p.metadata().and_then(|m| m.modified()).ok()?;
            Some((t, p.file_stem()?.to_string_lossy().to_string(), p))
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().map(|(_, n, p)| (n, p)).collect()
}

/// The name a new saved game is offered under: the map's name and the local date and
/// time ("Mini-RPG 2026-12-19 15.42"), without what a file name may not hold.
pub fn suggested_name(map: &str) -> String {
    let (y, mo, d, h, mi) = local_now();
    let map: String = w3_ui::strip_color_codes(map).chars().filter(|c| !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') && !c.is_control()).collect();
    format!("{} {y:04}-{mo:02}-{d:02} {h:02}.{mi:02}", map.trim()).trim().to_string()
}

/// The local date and time now: year, month, day, hour, and minute.
#[cfg(unix)]
pub fn local_now() -> (i64, u32, u32, u32, u32) {
    // SAFETY: time and localtime_r write only the values handed to them.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return utc_now();
        }
        (tm.tm_year as i64 + 1900, tm.tm_mon as u32 + 1, tm.tm_mday as u32, tm.tm_hour as u32, tm.tm_min as u32)
    }
}

#[cfg(windows)]
pub fn local_now() -> (i64, u32, u32, u32, u32) {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(t: *mut SystemTime);
    }
    let mut t = SystemTime::default();
    // SAFETY: GetLocalTime fills the structure handed to it.
    unsafe { GetLocalTime(&mut t) };
    (t.year as i64, t.month as u32, t.day as u32, t.hour as u32, t.minute as u32)
}

#[cfg(not(any(unix, windows)))]
pub fn local_now() -> (i64, u32, u32, u32, u32) {
    utc_now()
}

#[allow(dead_code)]
fn utc_now() -> (i64, u32, u32, u32, u32) {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (t.div_euclid(86400), t.rem_euclid(86400));
    let (y, m, d) = crate::replays::civil_from_days(days);
    (y, m, d, (rem / 3600) as u32, (rem % 3600 / 60) as u32)
}

impl SavePanel {
    pub fn new(load: bool, dir: PathBuf) -> SavePanel {
        let entries = saved_games(&dir);
        SavePanel { load, dir, entries, hover: None, selected: None, text: Default::default(), confirm: None, list: None }
    }

    pub fn refresh(&mut self) {
        self.entries = saved_games(&self.dir);
        self.selected = None;
        self.hover = None;
    }

    /// The file the typed name saves to.
    pub fn target(&self) -> Option<PathBuf> {
        let name = self.text.trim();
        (!name.is_empty()).then(|| self.dir.join(format!("{name}.{EXTENSION}")))
    }

    pub fn selected_path(&self) -> Option<PathBuf> {
        self.selected.and_then(|i| self.entries.get(i)).map(|e| e.1.clone())
    }

    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        let r = self.list?;
        if !r.contains(x, y) {
            return None;
        }
        let i = ((r.y1 - y) / ROW) as usize;
        (i < self.entries.len()).then_some(i)
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) {
        self.hover = self.row_at(x, y);
    }

    /// A click on a row selects it; saving takes its name.
    pub fn click(&mut self, x: f32, y: f32) -> bool {
        let Some(i) = self.row_at(x, y) else { return false };
        self.selected = Some(i);
        if !self.load {
            self.text.set(self.entries[i].0.clone());
        }
        true
    }

    /// A press in the name's box (saving) puts its cursor there; whether it was in it.
    pub fn edit_click(&mut self, tree: &FrameTree, db: &FrameDb, x: f32, y: f32) -> bool {
        let inside = tree.get("SaveGameFileEditBox").filter(|&i| tree.is_visible(i)).and_then(|i| tree.frames[i].rect).is_some_and(|r| r.contains(x, y));
        if self.load || self.confirm.is_some() || !inside {
            return false;
        }
        if let Some(k) = tree.caret_at(db, "SaveGameFileEditBoxText", x) {
            self.text.set_caret(k);
        }
        true
    }

    /// Shows the panel's state in the menu's frames.
    pub fn sync(&mut self, tree: &mut FrameTree, db: &FrameDb) {
        let confirm = self.confirm.is_some();
        tree.set_visible("EscMenuSaveLoadContainer", !confirm);
        tree.set_visible("LoadOnly", self.load && !confirm);
        tree.set_visible("SaveOnly", !self.load && !confirm);
        tree.set_visible("EscMenuOverwriteContainer", matches!(self.confirm, Some(Confirm::Overwrite(_))));
        tree.set_visible("EscMenuDeleteContainer", matches!(self.confirm, Some(Confirm::Delete(_))));
        // The menu's backdrop takes the shown container's size.
        let (w, h) = if confirm { (0.336, 0.192) } else { (0.432, 0.288) };
        tree.set_size("EscMenuBackdrop", Some(w), Some(h));
        let name = |p: &PathBuf| p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        match &self.confirm {
            Some(Confirm::Overwrite(p)) => tree.set_text("OverwriteMessageText", &db.string("OVERWRITE_MESSAGE").replace("%s", &name(p))),
            Some(Confirm::Delete(p)) => tree.set_text("DeleteMessageText", &db.string("DELETE_MESSAGE").replace("%s", &name(p))),
            None => {}
        }
        tree.set_text("SaveGameFileEditBoxText", &self.text);
        tree.set_caret("SaveGameFileEditBoxText", Some(self.text.caret()));
        tree.set_enabled("SaveGameSaveButton", !self.text.trim().is_empty());
        tree.set_enabled("SaveGameDeleteButton", self.selected.is_some());
        tree.set_enabled("LoadGameLoadButton", self.selected.is_some());
        tree.bind_points();
        tree.layout();
        // Rows sit inside the list's border, left of its scroll bar.
        self.list = tree
            .get("FileListFrame")
            .and_then(|i| tree.frames[i].rect)
            .filter(|_| !confirm)
            .map(|r| Rect { x0: r.x0 + 0.012, x1: r.x1 - 0.0125, y0: r.y0 + 0.008, y1: r.y1 - 0.01 });
    }

    /// The list's rows.
    pub fn draws(&self, db: &FrameDb, out: &mut Vec<Draw>) {
        let Some(inner) = self.list else { return };
        let rows = (inner.h() / ROW) as usize;
        let font = db.decorate("MasterFont");
        for (k, (name, _)) in self.entries.iter().enumerate().take(rows) {
            let y1 = inner.y1 - k as f32 * ROW;
            let row = Rect { x0: inner.x0, x1: inner.x1, y0: y1 - ROW, y1 };
            if self.selected == Some(k) || self.hover == Some(k) {
                // Measured from the original: a dim blue band.
                out.push(Draw::Image { texture: String::new(), rect: row, uv: [0.0, 0.0, 1.0, 1.0], color: [0.075, 0.086, 0.153, 1.0], blend: w3_ui::Blend::Add, rotated: false });
            }
            let ir = Rect { x0: row.x0 + 0.004, x1: row.x0 + 0.004 + ROW, y0: row.y0, y1: row.y1 };
            out.push(Draw::Image { texture: "UI\\Widgets\\Glues\\icon-file.blp".into(), rect: ir, uv: [0.0, 0.0, 1.0, 1.0], color: [1.0; 4], blend: w3_ui::Blend::Alpha, rotated: false });
            let tr = Rect { x0: ir.x1 + 0.006, x1: row.x1, y0: row.y0, y1: row.y1 };
            out.push(Draw::Text { font: font.clone(), size: ROW_FONT, rect: tr, text: name.clone(), color: [1.0; 4], justify_h: Justify::Start, justify_v: Justify::Middle, shadow: None });
        }
    }
}
