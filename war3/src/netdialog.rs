//! A network game's waiting dialogs: the host's SuspendDialog (CSuspendDialog, centered
//! 0.05 above the middle, WAITING_FOR_PLAYERS over a SuspendPlayerSlot per player
//! waited on, 0.048 below its top and the slot's height plus 0.003125 apart, with Drop
//! Players), and a player's UnresponsiveDialog (WAITING_FOR_HOST, with Disconnect).

use w3_ui::{Blend, Draw, FrameDb, FramePoint as P, FrameTree, Justify, Rect};

/// What a click on the dialog asks.
pub enum Event {
    Drop,
    Disconnect,
    Resolve { pid: u8, ghost: bool },
}

#[derive(PartialEq, Eq)]
pub enum Kind {
    Lag(Vec<u8>),
    Silent,
    Decision(u8),
    CatchUp(u8),
}

pub struct NetDialog {
    pub tree: FrameTree,
    pub kind: Kind,
    pub progress: Option<(u32, u32)>,
}

impl NetDialog {
    /// The host's dialog for players it waits on: their names and colors.
    pub fn suspend(db: &FrameDb, aspect: f32, players: &[(u8, String, i32)]) -> Option<NetDialog> {
        let mut tree = FrameTree::new(aspect);
        tree.plain_button_text = true;
        let root = tree.create(db, "SuspendDialog", 0)?;
        tree.set_point("SuspendDialog", P::Center, "", P::Center, 0.0, 0.05);
        let mut shown = Vec::new();
        for (k, (p, name, color)) in players.iter().enumerate() {
            let scope = format!("#{k}");
            let Some(slot) = tree.create_scoped(db, "SuspendPlayerSlot", root, &scope) else { continue };
            let h = tree.frames[slot].height.unwrap_or(0.02);
            tree.set_point(&format!("SuspendPlayerSlot{scope}"), P::Top, "SuspendDialog", P::Top, 0.0, -((h + 0.003125) * k as f32 + 0.048));
            tree.set_text(&format!("SuspendPlayerSlotPlayerNameLabel{scope}"), name);
            // The color square shows the player's color under its border.
            if let Some(c) = tree.get(&format!("SuspendPlayerSlotColorBackdrop{scope}")) {
                tree.frames[c].texture = Some(format!("ReplaceableTextures\\TeamColor\\TeamColor{color:02}.blp"));
            }
            shown.push(*p);
        }
        tree.bind_points();
        tree.fit_text_widths();
        tree.layout();
        Some(NetDialog { tree, kind: Kind::Lag(shown), progress: None })
    }

    /// A player's dialog while the host is silent.
    pub fn unresponsive(db: &FrameDb, aspect: f32) -> Option<NetDialog> {
        let mut tree = FrameTree::new(aspect);
        tree.plain_button_text = true;
        tree.create(db, "UnresponsiveDialog", 0)?;
        tree.set_point("UnresponsiveDialog", P::Center, "", P::Center, 0.0, 0.05);
        tree.bind_points();
        tree.fit_text_widths();
        tree.layout();
        Some(NetDialog { tree, kind: Kind::Silent, progress: None })
    }

    pub fn reconnect(db: &FrameDb, aspect: f32, kind: Kind, player: (u8, String, i32), host: bool) -> Option<Self> {
        let mut dialog = Self::suspend(db, aspect, &[player])?;
        let tree = &mut dialog.tree;
        tree.set_size("SuspendDialog", Some(0.336), Some(0.164));
        let catching_up = matches!(kind, Kind::CatchUp(_));
        tree.set_text("SuspendTitleText", if catching_up { "Rejoining game" } else { "Player disconnected" });
        if !catching_up && host {
            let root = tree.get("SuspendDialog")?;
            tree.create_like(db, "SuspendDropPlayersButton", root, "GhostPlayerButton", &["SetPoint"])?;
            tree.set_text("SuspendDropPlayersButtonText", "Kick");
            tree.set_text("SuspendDropPlayersButtonTextGhostPlayerButton", "Ghost");
            for (button, x) in [("SuspendDropPlayersButton", -0.059), ("GhostPlayerButton", 0.059)] {
                tree.set_point(button, P::Bottom, "SuspendDialog", P::Bottom, x, 0.025);
                tree.set_size(button, Some(0.106), None);
            }
        } else {
            tree.set_visible("SuspendDropPlayersButton", false);
            if !catching_up {
                tree.set_point("SuspendTimerText", P::Bottom, "SuspendDialog", P::Bottom, 0.0, 0.034);
                tree.set_text("SuspendTimerText", "Waiting for the host to decide");
            }
        }
        tree.bind_points();
        tree.fit_text_widths();
        tree.layout();
        dialog.kind = kind;
        Some(dialog)
    }

    pub fn click(&mut self, x: f32, y: f32) -> Option<Event> {
        self.tree.pointer_down(x, y);
        let i = self.tree.pointer_up(x, y)?;
        match (&self.kind, self.tree.frames[i].name.as_str()) {
            (Kind::Decision(pid), "SuspendDropPlayersButton") => Some(Event::Resolve { pid: *pid, ghost: false }),
            (Kind::Decision(pid), "GhostPlayerButton") => Some(Event::Resolve { pid: *pid, ghost: true }),
            (Kind::Lag(_), "SuspendDropPlayersButton") => Some(Event::Drop),
            (Kind::Silent, "UnresponsiveDisconnectButton") => Some(Event::Disconnect),
            _ => None,
        }
    }

    pub fn draws(&self, db: &FrameDb, out: &mut Vec<Draw>) {
        out.extend(self.tree.draw(db));
        if let Some((played, target)) = self.progress
            && let Some(dialog) = self.tree.get("SuspendDialog").and_then(|i| self.tree.frames[i].rect)
        {
            let x = (dialog.x0 + dialog.x1) * 0.5;
            let bar = Rect { x0: x - 0.109, x1: x + 0.109, y0: dialog.y0 + 0.028, y1: dialog.y0 + 0.051 };
            let fraction = if target == 0 { 0.0 } else { (played as f32 / target as f32).min(1.0) };
            let fill = Rect { x1: bar.x0 + (bar.x1 - bar.x0) * fraction, ..bar };
            for (rect, color) in [(bar, [0.08, 0.07, 0.06, 1.0]), (fill, [0.44, 0.30, 0.10, 1.0])] {
                out.push(Draw::Image { texture: String::new(), rect, uv: [0.0, 0.0, 1.0, 1.0], color, blend: Blend::Alpha, rotated: false });
            }
            let text = if played == 0 { "Loading".to_string() } else { format!("{played} / {target} turns") };
            out.push(Draw::Text { font: db.decorate("EscMenuTextFont"), size: 0.011, rect: bar, text, color: [1.0; 4], justify_h: Justify::Middle, justify_v: Justify::Middle, shadow: None });
        }
    }
}
