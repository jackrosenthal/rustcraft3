//! The map and controls share hit rectangles in the glue's 0.8 x 0.6 space.
use super::*;
use crate::skirmish::{MAP_PREVIEW, MapSummary};

type Color = [f32; 4];
const GOLD: Color = [1., 0.81, 0.37, 1.];
const MUTED: Color = [0.63, 0.72, 0.77, 1.];
const WHITE: Color = [0.97, 0.97, 0.93, 1.];
const INK: Color = [0.025, 0.05, 0.075, 1.];
const GREEN: Color = [0.45, 0.94, 0.68, 1.];
const COLORS: [u32; 12] = [0xff0303, 0x0042ff, 0x1ce6b9, 0x9300bb, 0xfffc01, 0xfe8a0e, 0x20c000, 0xe55bb0, 0x959697, 0x7ebff1, 0x106246, 0x4e2a04];

const fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
    Rect { x0, y0, x1, y1 }
}
const MAP: Rect = rect(0.262, 0.031, 0.8, 0.569);
const MODE: Rect = rect(0.015, 0.487, 0.247, 0.513);
const PRIMARY: Rect = rect(0.137, 0.016, 0.247, 0.06);
const SECONDARY: Rect = rect(0.015, 0.016, 0.126, 0.06);
const LEAVE: Rect = rect(0.190, 0.550, 0.247, 0.582);
const INPUT: Rect = rect(0.020, 0.08, 0.241, 0.11);
const CHAT: Rect = rect(0.015, 0.122, 0.247, 0.269);
const SIZE: f32 = 0.012;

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

fn label(out: &mut Vec<Draw>, font: &str, rect: Rect, text: impl Into<String>, size: f32, color: Color, justify_h: Justify) {
    out.push(Draw::Text { font: font.into(), size, rect, text: text.into(), color, justify_h, justify_v: Justify::Middle, shadow: None });
}

// Two rows of six fit between the position number and the rank label.
fn bidder_dots(out: &mut Vec<Draw>, area: Rect, bidders: u16, me: u8) {
    let count = bidders.count_ones() as usize;
    if count == 0 {
        return;
    }
    let cx = (area.x0 + area.x1) / 2.;
    let cy = area.y0 + 0.05;
    let half_w = 0.004 * count.min(6) as f32 + 0.001;
    let half_h = if count > 6 { 0.011 } else { 0.006 };
    panel(out, rect(cx - half_w, cy - half_h, cx + half_w, cy + half_h), INK);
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
    panel(out, tip, GOLD);
    panel(out, inset(tip, 0.001), INK);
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
        Some((i, rect(x - 0.029, y - 0.023, x + 0.029, y + 0.067)))
    })
}

impl Lan {
    pub(in crate::lan) fn scroll_draft(&mut self, x: f32, y: f32, steps: i32) {
        if x < MAP.x0 && y > CHAT.y0 && y < 0.45 && steps != 0 {
            let end = self.draft_chat_end;
            let first = self.chat_first.unwrap_or(end).saturating_add_signed(-(steps as isize));
            self.chat_first = (first < end).then_some(first);
        }
    }

    pub fn draft_click(&mut self, db: &FrameDb, map: Option<&MapSummary>, x: f32, y: f32) -> bool {
        if LEAVE.contains(x, y) {
            return true;
        }
        if INPUT.contains(x, y) {
            let font = db.decorate("MasterFont");
            let start = self.input_start(db, &font);
            self.line.set_caret(start + db.caret_index(&font, SIZE, &self.line[start..], x - INPUT.x0));
            self.cursor_clock = Instant::now();
        }
        let Some(map) = map.filter(|_| !self.setup.slots.is_empty()) else { return false };
        if self.counting_down() {
            return false;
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
        panel(out, rect(0., 0., 0.8, 0.6), INK);
        panel(out, rect(0.261, 0., 0.262, 0.6), [0.43, 0.39, 0.25, 1.]);
        label(out, font, rect(0.015, 0.55, 0.19, 0.583), "Mafarazzo TD", 0.020, GOLD, Justify::Start);
        label(out, font, LEAVE, "Leave", SIZE, if hover(LEAVE) { WHITE } else { MUTED }, Justify::End);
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
            rect(0.015, 0.514, 0.247, 0.543),
            if standard {
                format!("{} players   /   Standard host", people.len())
            } else {
                format!("{phase}   /   {} of {} {}", d.votes.len(), people.len(), if d.review { "confirmed" } else { "ready" })
            },
            0.015,
            WHITE,
            Justify::Start,
        );
        panel(out, MODE, if !standard && hover(MODE) { [0.16, 0.25, 0.29, 1.] } else { [0.08, 0.13, 0.16, 1.] });
        let mode = if standard {
            if self.communism() { "Communism on (host setting)" } else { "Communism off (host setting)" }
        } else if self.communism() {
            "[x]  Communism   /   Shared gold and lumber"
        } else {
            "[ ]  Communism   /   Share gold and lumber"
        };
        label(out, font, MODE, mode, 0.0105, if self.communism() { GREEN } else { WHITE }, Justify::Middle);
        for (k, (pid, name)) in people.iter().enumerate() {
            let y = 0.481 - k as f32 * 0.017;
            let slot = self.setup.slot_of(*pid);
            if let Some(s) = slot.filter(|_| d.review) {
                panel(out, rect(0.015, y - 0.013, 0.023, y - 0.003), tint(s, 1.));
            }
            let name = if *pid == self.me { format!("{name} (you)") } else { name.clone() };
            label(out, font, rect(0.029, y - 0.017, 0.183, y), name, SIZE, WHITE, Justify::Start);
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
            label(out, font, rect(0.183, y - 0.017, 0.247, y), status, 0.011, if yes { GREEN } else { MUTED }, Justify::End);
        }
        let top = (0.459 - people.len() as f32 * 0.017).max(CHAT.y1);
        label(out, font, rect(0.015, top, 0.247, top + 0.021), "Lobby chat", 0.013, GOLD, Justify::Start);
        let chat = Rect { y1: top - 0.005, ..CHAT };
        let lines: Vec<_> = self.chat.iter().flat_map(|line| db.wrap(font, SIZE, line, chat.w())).collect();
        let count = (chat.h() / 0.016) as usize;
        let last = lines.len().saturating_sub(count);
        self.draft_chat_end = last;
        let first = self.chat_first.unwrap_or(last).min(last);
        for (k, line) in lines.iter().skip(first).take(count).enumerate() {
            let y = chat.y1 - k as f32 * 0.016;
            label(out, font, Rect { y1: y, y0: y - 0.016, ..chat }, line, SIZE, WHITE, Justify::Start);
        }
        panel(out, inset(INPUT, -0.005), [0.085, 0.13, 0.17, 1.]);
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
            out.push(db.caret_draw(font, SIZE, INPUT, input, self.line.caret() - start, WHITE, None));
        }
        let Some(map) = map.filter(|_| !self.setup.slots.is_empty()) else {
            label(out, font, MAP, "Waiting for map download...", 0.016, GOLD, Justify::Middle);
            return;
        };
        if map.preview.is_some() {
            out.push(Draw::Image {
                texture: MAP_PREVIEW.into(),
                rect: MAP,
                uv: [0., 0., 1., 1.],
                color: [0.88, 0.88, 0.88, 1.],
                blend: w3_ui::Blend::Alpha,
                rotated: false,
            });
        }
        let hint = if self.counting_down() {
            "Positions confirmed. Starting game..."
        } else if standard {
            "Click an open position to request a move."
        } else if d.review {
            "Click an open position to move, or a player to swap."
        } else {
            "Click positions in preference order. Click again to remove. Ranking is optional."
        };
        label(out, font, rect(MAP.x0, MAP.y1, MAP.x1, 0.6), hint, 0.012, WHITE, Justify::Middle);
        let mut detail = if self.counting_down() {
            String::new()
        } else if standard {
            "Ranked bidding requires an updated rustcraft3 host.".into()
        } else if d.review {
            "Veto reopens bidding. Everyone must continue to start.".to_string()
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
            panel(out, r, tint(slot, if hover(r) { 0.7 } else { 0.38 }));
            let border = if hover(r) {
                WHITE
            } else if selected {
                GOLD
            } else {
                tint(slot, 1.)
            };
            let b = if selected { 0.0025 } else { 0.001 };
            for edge in [Rect { x1: r.x0 + b, ..r }, Rect { x0: r.x1 - b, ..r }, Rect { y1: r.y0 + b, ..r }, Rect { y0: r.y1 - b, ..r }] {
                panel(out, edge, border);
            }
            if let Some(masks) = &bidders {
                bidder_dots(out, r, masks[i], self.me);
                if hover(r) {
                    tip = Some((r, masks[i]));
                }
            }
            let tag = rect(r.x0 + 0.002, r.y0 + 0.005, r.x1 - 0.002, r.y0 + 0.033);
            panel(out, tag, INK);
            let mut text = if d.review {
                if slot.name.is_empty() { "Open".into() } else { slot.name.clone() }
            } else {
                rank.map_or_else(|| format!("{}", i + 1), |k| format!("Rank {}", k + 1))
            };
            if d.review || selected {
                let number = rect(r.x0 + 0.003, r.y1 - 0.022, r.x0 + 0.022, r.y1 - 0.003);
                panel(out, number, INK);
                label(out, font, number, (i + 1).to_string(), 0.011, WHITE, Justify::Middle);
            }
            let size = 0.015 * ((tag.w() - 0.003) / db.text_width(font, 0.015, &text)).clamp(0.65, 1.);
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
        label(out, font, rect(MAP.x0, 0., MAP.x1, MAP.y0), detail, SIZE, GOLD, Justify::Middle);
        if self.counting_down() {
            return;
        }
        if standard {
            label(out, font, rect(SECONDARY.x0, SECONDARY.y0, PRIMARY.x1, PRIMARY.y1), "Waiting for the host to start", SIZE, MUTED, Justify::Middle);
            return;
        }
        let primary = match (d.review, voted) {
            (true, true) => "Withdraw",
            (true, false) => "Continue",
            (false, true) => "Unready",
            _ => "Ready",
        };
        for (r, title, active) in [(PRIMARY, primary, true), (SECONDARY, if d.review { "Veto" } else { "Clear ranks" }, false)] {
            panel(
                out,
                r,
                if hover(r) {
                    WHITE
                } else if active {
                    GOLD
                } else {
                    MUTED
                },
            );
            panel(out, inset(r, 0.0015), if active { [0.10, 0.27, 0.23, 1.] } else { [0.075, 0.115, 0.15, 1.] });
            label(out, font, r, title, 0.015, WHITE, Justify::Middle);
        }
    }
}
