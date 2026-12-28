//! The main menu's Direct Connect (the port's own, in the original's Battle.net slot): a
//! popup, made as the glue's DialogWar3, asking for the name to play under, the address of
//! a computer hosting a game, and, if it is not the game port, its port.  Connect
//! asks that host for its game and joins it (`lan::Lan::connect`), as the Local Area
//! Network screen joins a game it found.

use w3_ui::{FrameDb, FramePoint as P, FrameTree, Rect};

use crate::editline::{EditKey, EditLine};
use crate::lan::NAME_LEN;

/// The popup: DialogWar3's frames, scoped, and the boxes and labels made for it.
const DIALOG: &str = "DialogWar3Direct";
const STATUS: &str = "DialogTextDirect";
const CONNECT: &str = "DialogButtonYesDirect";
const CANCEL: &str = "DialogButtonNoDirect";
const NAME_LABEL: &str = "DirectNameLabel";
const NAME_BOX: &str = "DirectNameEditBox";
const HOST_LABEL: &str = "DirectHostLabel";
const HOST_BOX: &str = "DirectHostEditBox";
const PORT_LABEL: &str = "DirectPortLabel";
const PORT_BOX: &str = "DirectPortEditBox";

const HOST_LEN: usize = 63;
const PORT_LEN: usize = 5;

/// The box with the keyboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Focus {
    Name,
    #[default]
    Host,
    Port,
}

#[derive(Default)]
pub struct DirectConnect {
    pub open: bool,
    /// The player's name, the Local Area Network screen's.
    pub name: EditLine,
    pub host: EditLine,
    pub port: EditLine,
    focus: Focus,
    /// The line under the boxes: what Connect is doing, or why it failed.
    status: String,
    /// Connect is under way: only Cancel is taken.
    busy: bool,
}

/// What the popup asks of the glue.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// Join the game under this name, at this host and port (the game port without one).
    Connect { name: String, host: String, port: Option<u16> },
    Cancel,
}

impl DirectConnect {
    /// Builds the popup over the main menu (once a tree) and opens it, `name` in the
    /// name's box.
    pub fn open(&mut self, name: &str, tree: &mut FrameTree, db: &FrameDb) {
        if tree.get(DIALOG).is_none() && !Self::build(tree, db) {
            log::warn!("direct connect: DialogWar3 is not defined");
            return;
        }
        self.open = true;
        self.busy = false;
        self.name.set(name.chars().take(NAME_LEN).collect::<String>());
        // The name is most often kept, so typing starts at the address.
        self.focus = if self.name.is_empty() { Focus::Name } else { Focus::Host };
        self.status.clear();
        self.sync(tree);
    }

    fn build(tree: &mut FrameTree, db: &FrameDb) -> bool {
        let Some(dialog) = tree.create_scoped(db, "DialogWar3", 0, "Direct") else { return false };
        tree.create_like(db, STATUS, dialog, NAME_LABEL, &["SetPoint", "Width"]);
        tree.create_like(db, STATUS, dialog, HOST_LABEL, &["SetPoint", "Width"]);
        tree.create_like(db, STATUS, dialog, PORT_LABEL, &["SetPoint", "Width"]);
        tree.create_like(db, "StandardEditBoxTemplate", dialog, NAME_BOX, &[]);
        tree.create_like(db, "StandardEditBoxTemplate", dialog, HOST_BOX, &[]);
        tree.create_like(db, "StandardEditBoxTemplate", dialog, PORT_BOX, &[]);
        tree.bind_points();
        // In the middle of the screen, as CDialogWar3, taller for the boxes: the labels
        // over the boxes, the name's first, then the host's wide and the port's narrow
        // beside it, and the dialog's text under them as the status.
        tree.set_point(DIALOG, P::Center, "", P::Center, 0.0, 0.0);
        tree.set_size(DIALOG, Some(0.35), Some(0.29));
        tree.set_visible("DialogIconDirect", false);
        tree.set_point(NAME_LABEL, P::TopLeft, DIALOG, P::TopLeft, 0.035, -0.035);
        tree.set_text(NAME_LABEL, "Player name");
        tree.set_point(NAME_BOX, P::TopLeft, NAME_LABEL, P::BottomLeft, 0.0, -0.002);
        tree.set_size(NAME_BOX, Some(0.19), None);
        tree.set_point(HOST_LABEL, P::TopLeft, NAME_BOX, P::BottomLeft, 0.0, -0.008);
        tree.set_text(HOST_LABEL, "Host address");
        tree.set_point(HOST_BOX, P::TopLeft, HOST_LABEL, P::BottomLeft, 0.0, -0.002);
        tree.set_size(HOST_BOX, Some(0.19), None);
        tree.set_point(PORT_BOX, P::Left, HOST_BOX, P::Right, 0.01, 0.0);
        tree.set_size(PORT_BOX, Some(0.09), None);
        tree.set_point(PORT_LABEL, P::BottomLeft, PORT_BOX, P::TopLeft, 0.0, 0.002);
        tree.set_text(PORT_LABEL, "Port (optional)");
        tree.set_point(STATUS, P::TopLeft, HOST_BOX, P::BottomLeft, 0.0, -0.008);
        tree.set_size(STATUS, Some(0.28), None);
        // Connect and Cancel are the dialog's Yes and No.
        tree.set_visible("DialogButtonOKBackdropDirect", false);
        tree.set_text("DialogButtonYesTextDirect", "Connect");
        tree.set_text("DialogButtonNoTextDirect", "Cancel");
        true
    }

    fn sync(&self, tree: &mut FrameTree) {
        tree.set_visible(DIALOG, self.open);
        tree.set_text(NAME_BOX, &self.name);
        tree.set_text(HOST_BOX, &self.host);
        tree.set_text(PORT_BOX, &self.port);
        for (frame, focus, line) in [(NAME_BOX, Focus::Name, &self.name), (HOST_BOX, Focus::Host, &self.host), (PORT_BOX, Focus::Port, &self.port)] {
            tree.set_caret(frame, (self.focus == focus && !self.busy).then(|| line.caret()));
        }
        tree.set_text(STATUS, &self.status);
        tree.set_enabled(CONNECT, !self.busy);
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

    /// Typing goes to the box with the focus (the port's takes digits only, the
    /// name's spaces too, as the Local Area Network screen's); Tab moves through them,
    /// Enter connects, Escape cancels.
    pub fn key(&mut self, c: char, tree: &mut FrameTree) -> Option<Event> {
        let event = match c {
            '\u{1b}' => Some(Event::Cancel),
            _ if self.busy => None,
            '\r' | '\n' => self.connect(),
            '\t' => {
                self.focus = match self.focus {
                    Focus::Name => Focus::Host,
                    Focus::Host => Focus::Port,
                    Focus::Port => Focus::Name,
                };
                None
            }
            '\u{8}' => {
                self.focused().backspace();
                None
            }
            c => {
                let takes = match self.focus {
                    Focus::Name => !c.is_control() && self.name.chars().count() < NAME_LEN,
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
            Focus::Name => &mut self.name,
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
        let boxes = [(NAME_BOX, Focus::Name), (HOST_BOX, Focus::Host), (PORT_BOX, Focus::Port)];
        let Some((name, focus)) = boxes.into_iter().find(|b| inside(b.0)) else { return };
        self.focus = focus;
        if let Some(k) = tree.caret_at(db, name, x) {
            self.focused().set_caret(k);
        }
        self.sync(tree);
    }

    pub fn button(&mut self, name: &str, tree: &mut FrameTree) -> Option<Event> {
        let event = match name {
            CONNECT if !self.busy => self.connect(),
            CANCEL => Some(Event::Cancel),
            _ => None,
        };
        self.sync(tree);
        event
    }

    fn connect(&mut self) -> Option<Event> {
        let port = match self.port.parse::<u16>() {
            _ if self.port.is_empty() => None,
            Ok(p) if p > 0 => Some(p),
            _ => {
                self.status = "The port is a number from 1 to 65535.".into();
                return None;
            }
        };
        Some(Event::Connect { name: self.name.trim().to_string(), host: self.host.trim().to_string(), port })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(d: &mut DirectConnect, tree: &mut FrameTree, text: &str) -> Option<Event> {
        text.chars().filter_map(|c| d.key(c, tree)).last()
    }

    #[test]
    fn tab_moves_through_the_boxes_and_connect_takes_all_three() {
        let (mut d, mut tree) = (DirectConnect::default(), FrameTree::new(4.0 / 3.0));
        // The host's box first; the port's takes digits only, the name's spaces too.
        let e = typed(&mut d, &mut tree, "ho st\t6x112\tNew Name\r");
        assert_eq!(e, Some(Event::Connect { name: "New Name".into(), host: "host".into(), port: Some(6112) }));
    }

    #[test]
    fn a_name_is_held_to_its_length_and_trimmed() {
        let (mut d, mut tree) = (DirectConnect { focus: Focus::Name, ..Default::default() }, FrameTree::new(4.0 / 3.0));
        typed(&mut d, &mut tree, " abcdefghijklmnopqrstuvwxyz");
        assert_eq!(d.name.chars().count(), NAME_LEN);
        let e = typed(&mut d, &mut tree, "\r");
        assert_eq!(e, Some(Event::Connect { name: "abcdefghijklmn".into(), host: String::new(), port: None }));
    }
}
