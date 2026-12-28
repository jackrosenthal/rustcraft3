//! The Multiplayer screen's address popup (the port's own), made as the glue's
//! DialogWar3: the address of a computer hosting a game and, if it is not the game port,
//! its port.  Direct Connect asks that host for its game and joins it
//! (`lan::Lan::connect`); Add Favorite keeps it in the table of servers.

use w3_ui::{FrameDb, FramePoint as P, FrameTree, Rect};

use crate::editline::{EditKey, EditLine};

/// The popup: DialogWar3's frames, scoped, and the boxes and labels made for it.
pub const DIALOG: &str = "DialogWar3Direct";
const STATUS: &str = "DialogTextDirect";
const OK: &str = "DialogButtonYesDirect";
const CANCEL: &str = "DialogButtonNoDirect";
const TITLE: &str = "DirectTitle";
const HOST_LABEL: &str = "DirectHostLabel";
const HOST_BOX: &str = "DirectHostEditBox";
const PORT_LABEL: &str = "DirectPortLabel";
const PORT_BOX: &str = "DirectPortEditBox";

const HOST_LEN: usize = 63;
const PORT_LEN: usize = 5;

/// What the address typed is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Purpose {
    #[default]
    Connect,
    Add,
}

/// The box with the keyboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Focus {
    #[default]
    Host,
    Port,
}

#[derive(Default)]
pub struct DirectConnect {
    pub open: bool,
    purpose: Purpose,
    pub host: EditLine,
    pub port: EditLine,
    /// The host and port last connected to, there again the next time.
    last: (String, String),
    focus: Focus,
    /// The line under the boxes: what Connect is doing, or why it failed.
    status: String,
    /// Connect is under way: only Cancel is taken.
    busy: bool,
}

/// What the popup asks of the glue.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// Join the game at this host and port (the game port without one).
    Connect { host: String, port: Option<u16> },
    /// Keep this host and port as a favorite.
    Add { host: String, port: Option<u16> },
    Cancel,
}

impl DirectConnect {
    /// Builds the popup over the screen (once a tree) and opens it, `address` in its boxes
    /// (without one, Direct Connect has the last typed there).
    pub fn open(&mut self, purpose: Purpose, address: &str, tree: &mut FrameTree, db: &FrameDb) {
        if tree.get(DIALOG).is_none() && !Self::build(tree, db) {
            log::warn!("direct connect: DialogWar3 is not defined");
            return;
        }
        self.open = true;
        self.busy = false;
        self.purpose = purpose;
        let (host, port) = match address.rsplit_once(':') {
            _ if address.is_empty() && purpose == Purpose::Connect => self.last.clone(),
            Some((host, port)) => (host.to_string(), port.to_string()),
            None => (address.to_string(), String::new()),
        };
        self.host.set(host);
        self.port.set(port);
        self.focus = Focus::Host;
        self.status.clear();
        let (title, ok) = match purpose {
            Purpose::Connect => ("Direct Connect", "Connect"),
            Purpose::Add => ("Add Favorite", "Add"),
        };
        tree.set_text(TITLE, title);
        tree.set_text("DialogButtonYesTextDirect", ok);
        self.sync(tree);
    }

    fn build(tree: &mut FrameTree, db: &FrameDb) -> bool {
        let Some(dialog) = tree.create_scoped(db, "DialogWar3", 0, "Direct") else { return false };
        tree.create_like(db, "StandardTitleTextTemplate", dialog, TITLE, &[]);
        tree.create_like(db, "StandardLabelTextTemplate", dialog, HOST_LABEL, &[]);
        tree.create_like(db, "StandardLabelTextTemplate", dialog, PORT_LABEL, &[]);
        tree.create_like(db, "StandardEditBoxTemplate", dialog, HOST_BOX, &[]);
        tree.create_like(db, "StandardEditBoxTemplate", dialog, PORT_BOX, &[]);
        tree.bind_points();
        // In the middle of the screen, as CDialogWar3, taller for the boxes: the title, the
        // labels over the boxes, the host's wide and the port's narrow beside it, and the
        // dialog's text under them as the status.
        tree.set_point(DIALOG, P::Center, "", P::Center, 0.0, 0.0);
        tree.set_size(DIALOG, Some(0.37), Some(0.24));
        tree.set_visible("DialogIconDirect", false);
        tree.set_point(TITLE, P::TopLeft, DIALOG, P::TopLeft, 0.035, -0.033);
        tree.set_point(HOST_LABEL, P::TopLeft, TITLE, P::BottomLeft, 0.0, -0.012);
        tree.set_text(HOST_LABEL, "Host address");
        tree.set_point(HOST_BOX, P::TopLeft, HOST_LABEL, P::BottomLeft, 0.0, -0.002);
        tree.set_size(HOST_BOX, Some(0.19), None);
        tree.set_point(PORT_BOX, P::Left, HOST_BOX, P::Right, 0.01, 0.0);
        tree.set_size(PORT_BOX, Some(0.1), None);
        tree.set_point(PORT_LABEL, P::BottomLeft, PORT_BOX, P::TopLeft, 0.0, 0.002);
        tree.set_text(PORT_LABEL, "Port (optional)");
        tree.set_point(STATUS, P::TopLeft, HOST_BOX, P::BottomLeft, 0.0, -0.006);
        tree.set_size(STATUS, Some(0.3), None);
        // The dialog's Yes and No do what is asked and Cancel.
        tree.set_visible("DialogButtonOKBackdropDirect", false);
        tree.set_text("DialogButtonNoTextDirect", "Cancel");
        true
    }

    fn sync(&self, tree: &mut FrameTree) {
        tree.set_visible(DIALOG, self.open);
        tree.set_text(HOST_BOX, &self.host);
        tree.set_text(PORT_BOX, &self.port);
        for (frame, focus, line) in [(HOST_BOX, Focus::Host, &self.host), (PORT_BOX, Focus::Port, &self.port)] {
            tree.set_caret(frame, (self.focus == focus && !self.busy).then(|| line.caret()));
        }
        tree.set_text(STATUS, &self.status);
        tree.set_enabled(OK, !self.busy);
        tree.layout();
    }

    /// Connect is under way, `status` saying so.
    pub fn wait(&mut self, tree: &mut FrameTree, status: String) {
        self.busy = true;
        self.status = status;
        self.sync(tree);
    }

    /// Connect failed, `status` saying why: what was typed can be changed and tried again.
    pub fn fail(&mut self, tree: &mut FrameTree, status: String) {
        self.busy = false;
        self.status = status;
        self.sync(tree);
    }

    pub fn close(&mut self, tree: &mut FrameTree) {
        self.open = false;
        self.busy = false;
        self.sync(tree);
    }

    /// Typing goes to the box with the focus (the port's takes digits only); Tab
    /// moves between them, Enter does as the dialog's button, Escape cancels.
    pub fn key(&mut self, c: char, tree: &mut FrameTree) -> Option<Event> {
        let event = match c {
            '\u{1b}' => Some(Event::Cancel),
            _ if self.busy => None,
            '\r' | '\n' => self.submit(tree),
            '\t' => {
                self.focus = match self.focus {
                    Focus::Host => Focus::Port,
                    Focus::Port => Focus::Host,
                };
                None
            }
            '\u{8}' => {
                self.focused().backspace();
                None
            }
            c => {
                let takes = match self.focus {
                    Focus::Host => !c.is_control() && !c.is_whitespace() && self.host.chars().count() < HOST_LEN,
                    Focus::Port => c.is_ascii_digit() && self.port.len() < PORT_LEN,
                };
                if takes {
                    self.focused().insert(c);
                }
                None
            }
        };
        self.sync(tree);
        event
    }

    fn focused(&mut self) -> &mut EditLine {
        match self.focus {
            Focus::Host => &mut self.host,
            Focus::Port => &mut self.port,
        }
    }

    /// Left, Right, Home, End, or Delete in the box with the focus.
    pub fn edit_key(&mut self, key: EditKey, tree: &mut FrameTree) {
        if !self.busy {
            self.focused().key(key);
            self.sync(tree);
        }
    }

    /// A click in a box gives it the focus and puts its cursor there.
    pub fn click(&mut self, tree: &mut FrameTree, db: &FrameDb, x: f32, y: f32) {
        let inside = |name: &str| tree.get(name).and_then(|i| tree.frames[i].rect).is_some_and(|r: Rect| r.contains(x, y));
        let boxes = [(HOST_BOX, Focus::Host), (PORT_BOX, Focus::Port)];
        let Some((name, focus)) = boxes.into_iter().find(|b| inside(b.0)) else { return };
        self.focus = focus;
        if let Some(k) = tree.caret_at(db, name, x) {
            self.focused().set_caret(k);
        }
        self.sync(tree);
    }

    pub fn button(&mut self, name: &str, tree: &mut FrameTree) -> Option<Event> {
        let event = match name {
            OK if !self.busy => self.submit(tree),
            CANCEL => Some(Event::Cancel),
            _ => None,
        };
        self.sync(tree);
        event
    }

    /// What is typed, as Connect or Add takes it; None, the status saying why, when it is
    /// no address.
    pub fn submit(&mut self, tree: &mut FrameTree) -> Option<Event> {
        let event = self.typed();
        self.status = event.as_ref().err().cloned().unwrap_or_default();
        self.sync(tree);
        event.ok()
    }

    fn typed(&mut self) -> Result<Event, String> {
        // A port may be typed after the address as well.
        if let Some((host, port)) = self.host.clone().rsplit_once(':').filter(|_| self.port.is_empty()) {
            self.host.set(host);
            self.port.set(port);
        }
        let host = self.host.trim().to_string();
        if host.is_empty() || host.contains(':') {
            return Err("Type the address of the computer hosting the game.".into());
        }
        let port = match self.port.parse::<u16>() {
            _ if self.port.is_empty() => None,
            Ok(p) if p > 0 => Some(p),
            _ => return Err("The port is a number from 1 to 65535.".into()),
        };
        Ok(match self.purpose {
            Purpose::Connect => {
                self.last = (host.clone(), self.port.to_string());
                Event::Connect { host, port }
            }
            Purpose::Add => Event::Add { host, port },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(purpose: Purpose, text: &str) -> (DirectConnect, Option<Event>) {
        let (mut d, mut tree) = (DirectConnect { purpose, ..Default::default() }, FrameTree::new(4.0 / 3.0));
        let e = text.chars().filter_map(|c| d.key(c, &mut tree)).last();
        (d, e)
    }

    #[test]
    fn tab_moves_between_the_boxes_and_enter_takes_both() {
        // The port's box takes digits only, the host's no spaces.
        let (_, e) = typed(Purpose::Connect, "ho st\t6x112\t2\r");
        assert_eq!(e, Some(Event::Connect { host: "host2".into(), port: Some(6112) }));
        let (_, e) = typed(Purpose::Add, "10.0.0.2\r");
        assert_eq!(e, Some(Event::Add { host: "10.0.0.2".into(), port: None }));
    }

    #[test]
    fn a_port_may_follow_the_address() {
        let (d, e) = typed(Purpose::Connect, "example.org:6113\r");
        assert_eq!(e, Some(Event::Connect { host: "example.org".into(), port: Some(6113) }));
        assert_eq!((d.host.as_str(), d.port.as_str()), ("example.org", "6113"));
    }

    #[test]
    fn what_is_no_address_is_told_and_not_taken() {
        for text in ["\r", "host\t70000\r", "host:x\r", "::1\r"] {
            let (d, e) = typed(Purpose::Add, text);
            assert_eq!(e, None, "{text:?}");
            assert!(!d.status.is_empty(), "{text:?}");
        }
    }
}
