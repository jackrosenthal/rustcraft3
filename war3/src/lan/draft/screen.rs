//! The map and controls share hit rectangles in the glue's 0.8 x 0.6 space,
//! styled with the standard Warcraft III glue panels, riveted borders, and buttons.
use super::*;
use crate::skirmish::{MAP_PREVIEW, MapSummary};

type Color = [f32; 4];
const GOLD: Color = [0.99, 0.827, 0.0705, 1.];
const MUTED: Color = [0.72, 0.76, 0.80, 1.];
const WHITE: Color = [1., 1., 1., 1.];
const GREEN: Color = [0.45, 0.94, 0.56, 1.];
const SHADOW: Option<(Color, f32, f32)> = Some(([0., 0., 0., 0.9], 0.001, -0.001));
const DARK_PLATE: Color = [0.03, 0.035, 0.055, 0.88];
const COLORS: [u32; 12] = [0xff0303, 0x0042ff, 0x1ce6b9, 0x9300bb, 0xfffc01, 0xfe8a0e, 0x20c000, 0xe55bb0, 0x959697, 0x7ebff1, 0x106246, 0x4e2a04];

// Standard Warcraft III glue widget textures (present in both RoC and TFT).
const DIALOG_BG: &str = "UI\\Widgets\\BattleNet\\bnet-dialoguebox-background.blp";
const DIALOG_EDGE: &str = "UI\\Widgets\\BattleNet\\bnet-dialoguebox-border.blp";
const BTN_BG: &str = "UI\\Widgets\\Glues\\GlueScreen-Button1-BackdropBackground.blp";
const BTN_EDGE: &str = "UI\\Widgets\\Glues\\GlueScreen-Button1-BackdropBorder.blp";
const BTN_EDGE_DOWN: &str = "UI\\Widgets\\Glues\\GlueScreen-Button1-BackdropBorder-Down.blp";
const BTN_BORDERED_EDGE: &str = "UI\\Widgets\\Glues\\GlueScreen-Button1-BorderedBackdropBorder.blp";
const BTN_HOVER: &str = "UI\\Widgets\\BattleNet\\bnet-button01-highlight-mouse.blp";
const INPUT_BG: &str = "UI\\Widgets\\BattleNet\\bnet-inputbox-back.blp";
const INPUT_EDGE: &str = "UI\\Widgets\\BattleNet\\bnet-inputbox-border.blp";
const TIP_BG: &str = "UI\\Widgets\\BattleNet\\bnet-tooltip-background.blp";
const TIP_EDGE: &str = "UI\\Widgets\\BattleNet\\bnet-tooltip-border.blp";
const CHECK_BG: &str = "UI\\Widgets\\Glues\\GlueScreen-Checkbox-Background.blp";
const CHECK_BG_OFF: &str = "UI\\Widgets\\Glues\\GlueScreen-Checkbox-BackgroundDisabled.blp";
const CHECK_MARK: &str = "UI\\Widgets\\Glues\\GlueScreen-Checkbox-Check.blp";
const CHECK_MARK_OFF: &str = "UI\\Widgets\\Glues\\GlueScreen-Checkbox-CheckDisabled.blp";
const ARROW_DOWN: &str = "UI\\Widgets\\Glues\\GlueScreen-Pulldown-Arrow.blp";

const fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
    Rect { x0, y0, x1, y1 }
}

// Left column sits inside TopLeftPanel's real 3D chain-hung upper (y=0.178..0.568)
// and lower (y=0.016..0.145) riveted boxes. Right panel aligns flush with the 3D
// chain shackles along the top (y=0.583) and outer edges (x=0.793, y=0.006).
const MAP_PANEL: Rect = rect(0.261, 0.004, 0.796, 0.585);
const MAP: Rect = rect(0.278, 0.044, 0.778, 0.544);
const MODE: Rect = rect(0.022, 0.492, 0.252, 0.516);
const CHECKBOX: Rect = rect(0.022, 0.494, 0.042, 0.514);
const LEAVE: Rect = rect(0.194, 0.542, 0.253, 0.565);
const CHAT: Rect = rect(0.021, 0.181, 0.253, 0.268);
const INPUT_BOX: Rect = rect(0.020, 0.098, 0.254, 0.136);
const INPUT: Rect = rect(0.028, 0.102, 0.246, 0.132);
const SECONDARY: Rect = rect(0.021, 0.036, 0.132, 0.080);
const PRIMARY: Rect = rect(0.142, 0.036, 0.253, 0.080);
const SIZE: f32 = 0.012;
const ROW_TOP: f32 = 0.483;
const ROW_STEP: f32 = 0.0165;

fn handicap_button(row: usize) -> Rect {
    let top = ROW_TOP - row as f32 * ROW_STEP;
    rect(0.141, top - ROW_STEP + 0.0005, 0.189, top - 0.0005)
}

fn handicap_options(button: Rect) -> impl Iterator<Item = (u8, Rect)> {
    (0..=5).map(move |k| {
        let top = button.y0 - 0.005 - k as f32 * 0.020;
        (100 - k * 10, rect(button.x0 + 0.003, top - 0.020, button.x1 - 0.003, top))
    })
}

fn handicap_menu_rect(button: Rect) -> Rect {
    rect(button.x0 - 0.002, button.y0 - 0.131, button.x1 + 0.002, button.y0)
}

fn tint(slot: &NetSlot, alpha: f32) -> Color {
    let c = COLORS[slot.color.clamp(0, 11) as usize];
    [((c >> 16) & 255) as f32 / 255., ((c >> 8) & 255) as f32 / 255., (c & 255) as f32 / 255., alpha]
}

fn inset(r: Rect, d: f32) -> Rect {
    rect(r.x0 + d, r.y0 + d, r.x1 - d, r.y1 - d)
}

fn panel(out: &mut Vec<Draw>, rect: Rect, color: Color) {
    out.push(Draw::Image { texture: String::new(), rect, uv: [0., 0., 1., 1.], color, blend: w3_ui::Blend::Alpha, rotated: false });
}

fn image(out: &mut Vec<Draw>, texture: &str, rect: Rect, uv: [f32; 4], color: Color, blend: w3_ui::Blend) {
    out.push(Draw::Image { texture: texture.into(), rect, uv, color, blend, rotated: false });
}

fn label(out: &mut Vec<Draw>, font: &str, rect: Rect, text: impl Into<String>, size: f32, color: Color, justify_h: Justify) {
    out.push(Draw::Text { font: font.into(), size, rect, text: text.into(), color, justify_h, justify_v: Justify::Middle, shadow: SHADOW });
}

// Draws a Warcraft III 8-piece BackdropEdgeFile border (matching FrameTree::draw_backdrop_edges)
// over an optional tiled background texture. Uses Blend::Alpha so screen fades work cleanly.
fn frame_box(out: &mut Vec<Draw>, r: Rect, bg: Option<(&str, f32, Color)>, edge: &str, corner: f32, pad: f32) {
    if let Some((tex, tile, color)) = bg {
        let inner = inset(r, pad);
        let uv = if tile > 0. { [0., 0., inner.w() / tile, inner.h() / tile] } else { [0., 0., 1., 1.] };
        image(out, tex, inner, uv, color, w3_ui::Blend::Alpha);
    }
    let c = corner.min(r.w() * 0.5).min(r.h() * 0.5);
    if c <= 0. {
        return;
    }
    let piece = |i: f32| [i / 8., 0., (i + 1.) / 8., 1.];
    let mut push = |rect: Rect, uv: [f32; 4], rotated: bool| {
        out.push(Draw::Image { texture: edge.into(), rect, uv, color: WHITE, blend: w3_ui::Blend::Alpha, rotated });
    };
    push(rect(r.x0, r.y1 - c, r.x0 + c, r.y1), piece(4.), false);
    push(rect(r.x1 - c, r.y1 - c, r.x1, r.y1), piece(5.), false);
    push(rect(r.x0, r.y0, r.x0 + c, r.y0 + c), piece(6.), false);
    push(rect(r.x1 - c, r.y0, r.x1, r.y0 + c), piece(7.), false);
    let (vx, vy) = ((r.h() / c - 2.).max(0.), (r.w() / c - 2.).max(0.));
    let side = 0.95 * c;
    let u = piece(0.);
    push(rect(r.x0, r.y0 + side, r.x0 + c, r.y1 - side), [u[0], 0., u[2], vx], false);
    let u = piece(1.);
    push(rect(r.x1 - c, r.y0 + side, r.x1, r.y1 - side), [u[0], 0., u[2], vx], false);
    let u = piece(2.);
    push(rect(r.x0 + c, r.y1 - c, r.x1 - c, r.y1), [u[2], vy, u[0], 0.], true);
    let u = piece(3.);
    push(rect(r.x0 + c, r.y0, r.x1 - c, r.y0 + c), [u[2], vy, u[0], 0.], true);
}

fn wc3_button(out: &mut Vec<Draw>, font: &str, r: Rect, title: &str, size: f32, hovered: bool, edge: &str) {
    let pressed = edge == BTN_EDGE_DOWN;
    let corner = (r.h() * 0.42).clamp(0.008, 0.016);
    frame_box(out, r, Some((BTN_BG, 0.032, WHITE)), edge, corner, 0.003);
    if hovered {
        image(out, BTN_HOVER, inset(r, 0.002), [0., 0., 1., 1.], WHITE, w3_ui::Blend::Add);
    }
    let text_rect = if pressed { rect(r.x0 - 0.001, r.y0 - 0.0015, r.x1 - 0.001, r.y1 - 0.0015) } else { r };
    label(out, font, text_rect, title, size, if hovered { WHITE } else { GOLD }, Justify::Middle);
}

fn tooltip_box(out: &mut Vec<Draw>, r: Rect) {
    frame_box(out, r, Some((TIP_BG, 0., WHITE)), TIP_EDGE, 0.008, 0.002);
}

// Two rows of six fit between the position number and the rank label.
fn bidder_dots(out: &mut Vec<Draw>, area: Rect, bidders: u16, me: u8) {
    let count = bidders.count_ones() as usize;
    if count == 0 {
        return;
    }
    let cx = (area.x0 + area.x1) / 2.;
    let cy = area.y0 + 0.047;
    let half_w = 0.004 * count.min(6) as f32 + 0.002;
    let half_h = if count > 6 { 0.011 } else { 0.006 };
    let pill = rect(cx - half_w, cy - half_h, cx + half_w, cy + half_h);
    panel(out, pill, DARK_PLATE);
    for (k, pid) in (1..=12).filter(|p| bidders & (1 << p) != 0).enumerate() {
        let row_len = (count - k / 6 * 6).min(6);
        let x = cx + ((k % 6) as f32 - (row_len - 1) as f32 / 2.) * 0.008;
        let y = if count <= 6 {
            cy
        } else if k < 6 {
            cy + 0.005
        } else {
            cy - 0.005
        };
        let color = if pid == me { GOLD } else { WHITE };
        // Overlapping quads give the dot rounded corners without relying on font glyphs.
        panel(out, rect(x - 0.0025, y - 0.002, x + 0.0025, y + 0.002), color);
        panel(out, rect(x - 0.0016, y - 0.0034, x + 0.0016, y + 0.0034), color);
    }
}

fn bidder_tip(out: &mut Vec<Draw>, db: &FrameDb, area: Rect, bidders: u16, people: &[(u8, String)], me: u8) {
    let font = &db.decorate("MasterFont");
    let names: Vec<_> = people
        .iter()
        .filter(|(pid, _)| (1..=12).contains(pid) && bidders & (1 << pid) != 0)
        .map(|(pid, name)| if *pid == me { format!("{name} (you)") } else { name.clone() })
        .collect();
    let width = names.iter().map(|name| db.text_width(font, SIZE, name) + 0.018).fold(0.095, f32::max).min(0.19);
    let height = 0.03 + names.len() as f32 * 0.018;
    let x = if area.x1 + width + 0.01 < MAP.x1 { area.x1 + 0.008 } else { area.x0 - width - 0.008 };
    let y = area.y1.max(MAP.y0 + height + 0.005);
    let tip = rect(x, y - height, x + width, y);
    tooltip_box(out, tip);
    let row = |top| rect(x + 0.008, top - 0.018, x + width - 0.008, top);
    let title = match names.len() {
        0 => "No bids yet".into(),
        1 => "1 bidder".into(),
        n => format!("{n} bidders"),
    };
    label(out, font, row(y - 0.006), title, SIZE, GOLD, Justify::Start);
    for (k, text) in names.into_iter().enumerate() {
        label(out, font, row(y - 0.025 - k as f32 * 0.018), text, SIZE, WHITE, Justify::Start);
    }
}

// WorldEdit centers the playable rectangle on the square minimap, padding
// the shorter dimension. Extend each start's hit area up over its lane.
fn areas<'a>(setup: &'a Setup, map: &'a MapSummary) -> impl Iterator<Item = (usize, Rect)> + 'a {
    let info = &map.info;
    let side = info.playable_width.max(info.playable_height).max(1) as f32 * 128.;
    let [left, bottom, right, top, ..] = info.camera_bounds;
    positions(setup).into_iter().filter_map(move |i| {
        let p = info.players.iter().find(|p| p.id == setup.slots[i].player as u32)?;
        let x = MAP.x0 + MAP.w() * (0.5 + (p.start[0] - (left + right) * 0.5) / side);
        let y = MAP.y0 + MAP.h() * (0.5 + (p.start[1] - (bottom + top) * 0.5) / side);
        Some((i, rect(x - 0.027, y - 0.021, x + 0.027, y + 0.062)))
    })
}

impl Lan {
    pub(in crate::lan) fn scroll_draft(&mut self, x: f32, y: f32, steps: i32) {
        if x < MAP_PANEL.x0 && y > CHAT.y0 && y < 0.46 && steps != 0 {
            let end = self.draft_chat_end;
            let first = self.chat_first.unwrap_or(end).saturating_add_signed(-(steps as isize));
            self.chat_first = (first < end).then_some(first);
        }
    }

    pub fn draft_click(&mut self, db: &FrameDb, map: Option<&MapSummary>, x: f32, y: f32) -> bool {
        if LEAVE.contains(x, y) {
            return true;
        }
        if INPUT_BOX.contains(x, y) {
            let font = db.decorate("MasterFont");
            let start = self.input_start(db, &font);
            self.line.set_caret(start + db.caret_index(&font, SIZE, &self.line[start..], (x - INPUT.x0).max(0.)));
            self.cursor_clock = Instant::now();
        }
        let Some(map) = map.filter(|_| !self.setup.slots.is_empty()) else { return false };
        if self.counting_down() {
            return false;
        }
        if let Some(row) = self.people().iter().position(|p| p.0 == self.me) {
            let button = handicap_button(row);
            if button.contains(x, y) {
                self.handicap_open = !self.handicap_open;
                return false;
            }
            if std::mem::take(&mut self.handicap_open) {
                if let Some((percent, _)) = handicap_options(button).find(|(_, r)| r.contains(x, y)) {
                    self.draft_handicap(self.me, percent);
                }
                return false;
            }
        }
        let hit = areas(&self.setup, map).find(|(_, r)| r.contains(x, y));
        let Some(d) = &self.draft else {
            // Use the same request as the standard lobby. The host decides
            // whether to move us and broadcasts the updated slot table.
            if let Some((i, _)) = hit
                && self.setup.slots[i].holder == Holder::Open
                && let Some(client) = &mut self.client
            {
                client.chat(Chat::Slot(i as u8));
            }
            return false;
        };
        let review = d.review;
        if MODE.contains(x, y) {
            self.request(Action::Communism(!self.communism()));
        } else if let Some((i, _)) = hit {
            self.request(if review { Action::Move(i) } else { Action::Toggle(i) });
        } else if PRIMARY.contains(x, y) {
            self.request(if review { Action::Continue } else { Action::Ready });
        } else if SECONDARY.contains(x, y) {
            self.request(if review { Action::Veto } else { Action::Bid(Vec::new()) });
        }
        false
    }

    fn input_start(&self, db: &FrameDb, font: &str) -> usize {
        let mut start = 0;
        while db.text_width(font, SIZE, &self.line[start..self.line.caret()]) > INPUT.w() - 0.006 {
            start += self.line[start..].chars().next().unwrap().len_utf8();
        }
        start
    }

    pub fn draw_draft(&mut self, db: &FrameDb, map: Option<&MapSummary>, pointer: (f32, f32), out: &mut Vec<Draw>) {
        let standard = self.draft.is_none();
        let seats = Draft { review: true, ..Default::default() };
        let d = self.draft.as_ref().unwrap_or(&seats);
        let font = &db.decorate("MasterFont");
        let hover = |r: Rect| r.contains(pointer.0, pointer.1);
        let ballot = d.ballot(self.me);
        let voted = d.votes.contains(&self.me);
        let people = self.people();

        // Right riveted iron panel sits flush with the 3D chain panels, covering their
        // middle seam while letting the top chain shackles and 3D background remain visible.
        frame_box(out, MAP_PANEL, Some((DIALOG_BG, 0.128, WHITE)), DIALOG_EDGE, 0.044, 0.008);

        // Header inside TopLeftPanel's upper riveted chain box.
        label(out, font, rect(0.022, 0.541, 0.190, 0.566), "Mafarazzo TD", 0.0185, GOLD, Justify::Start);
        wc3_button(out, font, LEAVE, "Leave", 0.011, hover(LEAVE), BTN_EDGE);

        let phase = if self.counting_down() {
            "Starting"
        } else if d.review {
            "Review"
        } else {
            "Bid"
        };
        label(
            out,
            font,
            rect(0.022, 0.519, 0.253, 0.539),
            if standard {
                format!("{} players   /   Standard host", people.len())
            } else {
                format!("{phase}   /   {} of {} {}", d.votes.len(), people.len(), if d.review { "confirmed" } else { "ready" })
            },
            0.0135,
            WHITE,
            Justify::Start,
        );

        // Communism mode toggle styled as a standard WC3 checkbox.
        if !standard && hover(MODE) {
            panel(out, MODE, [0.18, 0.22, 0.30, 0.35]);
        }
        image(out, if standard { CHECK_BG_OFF } else { CHECK_BG }, CHECKBOX, [0., 0., 1., 1.], WHITE, w3_ui::Blend::Alpha);
        if self.communism() {
            image(out, if standard { CHECK_MARK_OFF } else { CHECK_MARK }, CHECKBOX, [0., 0., 1., 1.], WHITE, w3_ui::Blend::Alpha);
        }
        let mode =
            if standard { if self.communism() { "Communism on (host)" } else { "Communism off (host)" } } else { "Communism (shared resources)" };
        let mode_color = if standard {
            MUTED
        } else if self.communism() || hover(MODE) {
            GOLD
        } else {
            WHITE
        };
        label(out, font, rect(0.046, MODE.y0, MODE.x1, MODE.y1), mode, 0.0115, mode_color, Justify::Start);
        panel(out, rect(0.021, 0.487, 0.253, 0.4885), [0.55, 0.47, 0.26, 0.55]);

        // Human player roster with team color swatch, WC3 handicap pulldown, and status.
        let mut own_handicap = None;
        for (k, (pid, name)) in people.iter().enumerate() {
            let top = ROW_TOP - k as f32 * ROW_STEP;
            let bot = top - ROW_STEP;
            let slot = self.setup.slot_of(*pid);
            let name_x0 = if let Some(s) = slot.filter(|_| d.review) {
                let swatch = rect(0.022, bot + 0.004, 0.031, top - 0.004);
                panel(out, inset(swatch, -0.001), [0., 0., 0., 0.9]);
                panel(out, swatch, tint(s, 1.));
                0.035
            } else {
                0.022
            };
            let name = if *pid == self.me { format!("{name} (you)") } else { name.clone() };
            let button = handicap_button(k);
            let max_w = (button.x0 - name_x0 - 0.004).max(0.04);
            let name_size = SIZE * (max_w / db.text_width(font, SIZE, &name)).min(1.);
            label(out, font, rect(name_x0, bot, button.x0 - 0.003, top), name, name_size, WHITE, Justify::Start);
            if let Some(s) = slot {
                let percent = 100 - 10 * s.handicap.min(5) as u8;
                let editable = *pid == self.me && !self.counting_down();
                if editable {
                    own_handicap = Some((button, percent));
                    let edge = if self.handicap_open { BTN_EDGE_DOWN } else { BTN_BORDERED_EDGE };
                    frame_box(out, button, Some((BTN_BG, 0.032, WHITE)), edge, 0.007, 0.002);
                    if hover(button) && !self.handicap_open {
                        image(out, BTN_HOVER, inset(button, 0.0015), [0., 0., 1., 1.], WHITE, w3_ui::Blend::Add);
                    }
                    label(
                        out,
                        font,
                        rect(button.x0 + 0.004, button.y0, button.x1 - 0.012, button.y1),
                        format!("{percent}%"),
                        0.010,
                        WHITE,
                        Justify::Start,
                    );
                    let cy = (button.y0 + button.y1) * 0.5;
                    image(
                        out,
                        ARROW_DOWN,
                        rect(button.x1 - 0.012, cy - 0.0045, button.x1 - 0.003, cy + 0.0045),
                        [0., 0., 1., 1.],
                        WHITE,
                        w3_ui::Blend::Alpha,
                    );
                } else {
                    label(out, font, button, format!("{percent}%"), 0.0105, MUTED, Justify::Middle);
                }
            }
            let yes = d.votes.contains(pid);
            let download =
                self.host.as_ref().map(|h| &h.slots).or(self.table.as_ref()).and_then(|t| t.slots.iter().find(|s| s.pid == *pid)).map(|s| s.download);
            let status = if download.is_some_and(|v| v != 100) {
                "Downloading"
            } else if standard {
                "Joined"
            } else {
                match (d.review, yes) {
                    (true, true) => "Confirmed",
                    (true, false) => "Reviewing",
                    (false, true) => "Ready",
                    _ => "Bidding",
                }
            };
            label(out, font, rect(0.191, bot, 0.253, top), status, 0.011, if yes { GREEN } else { MUTED }, Justify::End);
        }

        // Lobby chat log inside a subtle recessed dark frame.
        let top = (ROW_TOP - people.len() as f32 * ROW_STEP - 0.020).max(CHAT.y1);
        label(out, font, rect(0.022, top, 0.253, top + 0.018), "Lobby chat", 0.0125, GOLD, Justify::Start);
        let chat_box = rect(CHAT.x0, CHAT.y0, CHAT.x1, top - 0.002);
        frame_box(out, chat_box, Some((INPUT_BG, 0., [1., 1., 1., 0.72])), INPUT_EDGE, 0.010, 0.002);
        let chat = inset(chat_box, 0.005);
        let lines: Vec<_> = self.chat.iter().flat_map(|line| db.wrap(font, SIZE, line, chat.w())).collect();
        let count = (chat.h() / 0.0155) as usize;
        let last = lines.len().saturating_sub(count);
        self.draft_chat_end = last;
        let first = self.chat_first.unwrap_or(last).min(last);
        for (k, line) in lines.iter().skip(first).take(count).enumerate() {
            let y = chat.y1 - k as f32 * 0.0155;
            label(out, font, Rect { y1: y, y0: y - 0.0155, ..chat }, line, SIZE, WHITE, Justify::Start);
        }

        // Lower left riveted box: WC3 chat edit box + Ready/Continue & Clear/Veto buttons.
        frame_box(out, INPUT_BOX, Some((INPUT_BG, 0., WHITE)), INPUT_EDGE, 0.014, 0.003);
        let start = self.input_start(db, font);
        let mut input = &self.line[start..];
        while db.text_width(font, SIZE, input) > INPUT.w() {
            input = &input[..input.char_indices().next_back().unwrap().0];
        }
        if input.is_empty() {
            label(out, font, INPUT, "Type a message and press Enter", 0.011, MUTED, Justify::Start);
        } else {
            label(out, font, INPUT, input, SIZE, WHITE, Justify::Start);
        }
        if self.cursor_clock.elapsed().as_secs_f32() % 1. < 0.5 {
            out.push(db.caret_draw(font, SIZE, INPUT, input, self.line.caret() - start, WHITE, SHADOW));
        }

        if !self.counting_down() {
            if standard {
                label(
                    out,
                    font,
                    rect(SECONDARY.x0, SECONDARY.y0, PRIMARY.x1, PRIMARY.y1),
                    "Waiting for the host to start",
                    SIZE,
                    MUTED,
                    Justify::Middle,
                );
            } else {
                let primary = match (d.review, voted) {
                    (true, true) => "Withdraw",
                    (true, false) => "Continue",
                    (false, true) => "Unready",
                    _ => "Ready",
                };
                wc3_button(out, font, SECONDARY, if d.review { "Veto" } else { "Clear ranks" }, 0.0135, hover(SECONDARY), BTN_EDGE);
                wc3_button(out, font, PRIMARY, primary, 0.014, hover(PRIMARY), if voted { BTN_EDGE_DOWN } else { BTN_BORDERED_EDGE });
            }
        }

        // Right map panel contents.
        if let Some(map) = map.filter(|_| !self.setup.slots.is_empty()) {
            let hint = if self.counting_down() {
                "Positions confirmed. Starting game..."
            } else if standard {
                "Click an open position to request a move."
            } else if d.review {
                "Click an open position to move, or a player to swap."
            } else {
                "Click positions in preference order. Click again to remove. Ranking is optional."
            };
            label(out, font, rect(MAP.x0, MAP.y1 + 0.006, MAP.x1, MAP_PANEL.y1 - 0.012), hint, 0.012, WHITE, Justify::Middle);

            frame_box(out, inset(MAP, -0.005), None, INPUT_EDGE, 0.014, 0.003);
            if map.preview.is_some() {
                image(out, MAP_PREVIEW, MAP, [0., 0., 1., 1.], [0.92, 0.92, 0.92, 1.], w3_ui::Blend::Alpha);
            }
            let mut detail = if self.counting_down() {
                String::new()
            } else if standard {
                "Ranked bidding requires an updated rustcraft3 host.".into()
            } else if d.review {
                "Veto reopens bidding. Everyone must continue to start.".to_string()
            } else if ballot.len() == 1 {
                "1 position ranked".into()
            } else {
                format!("{} positions ranked", ballot.len())
            };
            let bidders = if d.review {
                None
            } else if self.is_host() {
                Some(d.bidder_masks())
            } else {
                d.bidders
            };
            let mut tip = None;
            for (i, r) in areas(&self.setup, map) {
                let slot = &self.setup.slots[i];
                let rank = ballot.iter().position(|&s| s == i);
                let selected = if d.review { slot.holder == Holder::Human(self.me) } else { rank.is_some() };
                if hover(r) {
                    detail = format!(
                        "Position {}   {}",
                        i + 1,
                        if d.review {
                            slot.name.as_str()
                        } else if selected {
                            "Remove from ballot"
                        } else {
                            "Add to ballot"
                        }
                    );
                }
                panel(out, r, tint(slot, if hover(r) { 0.68 } else { 0.36 }));
                let border = if hover(r) {
                    WHITE
                } else if selected {
                    GOLD
                } else {
                    tint(slot, 1.)
                };
                let b = if selected { 0.0025 } else { 0.0012 };
                for edge in [Rect { x1: r.x0 + b, ..r }, Rect { x0: r.x1 - b, ..r }, Rect { y1: r.y0 + b, ..r }, Rect { y0: r.y1 - b, ..r }] {
                    panel(out, edge, border);
                }
                if let Some(masks) = &bidders {
                    bidder_dots(out, r, masks[i], self.me);
                    if hover(r) {
                        tip = Some((r, masks[i]));
                    }
                }
                let tag = rect(r.x0 + 0.002, r.y0 + 0.004, r.x1 - 0.002, r.y0 + 0.030);
                panel(out, tag, DARK_PLATE);
                let mut text = if d.review {
                    if slot.name.is_empty() { "Open".into() } else { slot.name.clone() }
                } else {
                    rank.map_or_else(|| format!("{}", i + 1), |k| format!("Rank {}", k + 1))
                };
                if d.review || selected {
                    let number = rect(r.x0 + 0.003, r.y1 - 0.021, r.x0 + 0.021, r.y1 - 0.003);
                    panel(out, number, DARK_PLATE);
                    label(out, font, number, (i + 1).to_string(), 0.011, WHITE, Justify::Middle);
                }
                let size = 0.0145 * ((tag.w() - 0.003) / db.text_width(font, 0.0145, &text)).clamp(0.65, 1.);
                if db.text_width(font, size, &text) > tag.w() - 0.003 {
                    while !text.is_empty() && db.text_width(font, size, &format!("{text}...")) > tag.w() - 0.003 {
                        text.pop();
                    }
                    text.push_str("...");
                }
                label(out, font, tag, text, size, if selected { GOLD } else { WHITE }, Justify::Middle);
            }
            if let Some((area, mask)) = tip {
                bidder_tip(out, db, area, mask, &people, self.me);
            }
            label(out, font, rect(MAP.x0, MAP_PANEL.y0 + 0.012, MAP.x1, MAP.y0 - 0.004), detail, SIZE, GOLD, Justify::Middle);
        } else {
            label(out, font, MAP, "Waiting for map download...", 0.016, GOLD, Justify::Middle);
        }

        // Open handicap dropdown or its hover tooltip renders above everything else.
        if let Some((button, current)) = own_handicap {
            if self.handicap_open {
                let menu = handicap_menu_rect(button);
                frame_box(out, menu, Some((BTN_BG, 0.032, WHITE)), BTN_BORDERED_EDGE, 0.011, 0.003);
                for (percent, r) in handicap_options(button) {
                    if hover(r) {
                        image(out, BTN_HOVER, r, [0., 0., 1., 1.], WHITE, w3_ui::Blend::Add);
                    }
                    let col = if hover(r) || current == percent { GOLD } else { WHITE };
                    label(out, font, r, format!("{percent}%"), 0.011, col, Justify::Middle);
                }
            } else if hover(button) {
                let tip = rect(0.080, button.y1 + 0.003, 0.252, button.y1 + 0.029);
                tooltip_box(out, tip);
                label(out, font, tip, "Click to set your handicap", 0.0115, GOLD, Justify::Middle);
            }
        }
    }
}
