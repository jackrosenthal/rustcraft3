//! The console's side panels on a screen wider than 4:3, where the console is held at the
//! 4:3 shape it was drawn for (`w3_ui::set_hold_aspect`): 1.29 and later draw a tile of
//! stone wall either side of both bands; 1.27's data has none, so it is made from the
//! console's first tile.  The method is OpenWar3's (elevchyt/openwar3,
//! src/vfs/derivedArt.ts `wallFromConsole`, MIT): the widest run of plain stone across
//! the lower band, mirrored over and over, and the top strip's first 64 columns the same.

/// Where the bottom band starts and the top strip ends, as shares of a tile's height.
const BAND_TOP: f32 = 0.3125;
const STRIP_BOTTOM: f32 = 0.125;

/// The wall made from a console tile's pixels (RGBA, `w` by `h`), the same size.
pub fn wall_from_console(data: &[u8], w: usize, h: usize) -> Option<Vec<u8>> {
    if data.len() < w * h * 4 || w < 16 || h < 16 {
        return None;
    }
    let from = (h as f32 * 0.55) as usize;
    let rows = (h - from) as f32;
    // A column of stone: opaque all the way down, and not the black of a socket.
    let stone = |x: usize| {
        let (mut opaque, mut dark) = (0, 0);
        for y in from..h {
            let i = (y * w + x) * 4;
            if data[i + 3] > 200 {
                opaque += 1;
            }
            if (data[i] as u32 + data[i + 1] as u32 + data[i + 2] as u32) < 36 {
                dark += 1;
            }
        }
        opaque as f32 >= rows * 0.97 && (dark as f32) < rows * 0.2
    };
    let mut best = (0usize, 0usize);
    let mut start: Option<usize> = None;
    for x in 0..=w {
        let ok = x < w && stone(x);
        match (ok, start) {
            (true, None) => start = Some(x),
            (false, Some(s)) => {
                if x - s > best.1 - best.0 {
                    best = (s, x);
                }
                start = None;
            }
            _ => {}
        }
    }
    // Inset: the run's first and last columns are where the stone meets a socket's bevel.
    let a = best.0 + 2;
    let sw = (best.1 - best.0).saturating_sub(4);
    if sw < 12 {
        return None;
    }
    let mirror = |x: usize, period: usize| {
        let k = x % (2 * period);
        if k < period { k } else { 2 * period - 1 - k }
    };
    let mut out = vec![0u8; w * h * 4];
    let band_top = (h as f32 * BAND_TOP) as usize;
    let strip_bottom = (h as f32 * STRIP_BOTTOM).ceil() as usize;
    let rail = 64.min(w);
    for y in 0..h {
        if y >= strip_bottom && y < band_top {
            continue;
        }
        for x in 0..w {
            let sx = if y < strip_bottom { mirror(x, rail) } else { a + mirror(x, sw) };
            let (si, di) = ((y * w + sx) * 4, (y * w + x) * 4);
            out[di..di + 4].copy_from_slice(&data[si..si + 4]);
        }
    }
    Some(out)
}

/// The texture name the side panels draw with, made at run time for a race's skin.
pub fn texture_name(skin: &str) -> String {
    format!("rc3\\ConsoleSide{skin}")
}

/// The side panels' draws: tiles 0.256 wide from the 4:3 area's edges out to the screen's,
/// the top strip (0.032) and the bottom band (0.176), the right side mirrored.
pub fn draws(skin: &str, width: f32, root: w3_ui::Rect, out: &mut Vec<w3_ui::Draw>) {
    if width <= w3_ui::UI_WIDTH + 1e-4 {
        return;
    }
    const TILE: f32 = 0.256;
    let texture = texture_name(skin);
    let top = w3_ui::UI_HEIGHT;
    let mut tile = |x0: f32, x1: f32, right: bool| {
        // The part of the tile shown: all of it, or its inner end where the screen cuts it.
        // Left tiles run outward from the 4:3 area; the right side is the left mirrored.
        let share = (x1 - x0) / TILE;
        let (ul, ur) = if right { (1.0, 1.0 - share) } else { (1.0 - share, 1.0) };
        for (y0, y1, v0, v1) in [(0.0, 0.176, BAND_TOP, 1.0), (top - 0.032, top, 0.0, STRIP_BOTTOM)] {
            out.push(w3_ui::Draw::Image { texture: texture.clone(), rect: w3_ui::Rect { x0, x1, y0, y1 }, uv: [ul, v0, ur, v1], color: [1.0; 4], blend: w3_ui::Blend::AlphaKey, rotated: false });
        }
    };
    let mut x = root.x0;
    while x > 0.0 {
        tile((x - TILE).max(0.0), x, false);
        x -= TILE;
    }
    let mut x = root.x1;
    while x < width {
        tile(x, (x + TILE).min(width), true);
        x += TILE;
    }
}
