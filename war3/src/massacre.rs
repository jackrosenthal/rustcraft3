//! /massacre: the dashboard's half minute of quickening death cries (`playMassacre` in
//! tddash.html), made into one sound file for this computer's sound to play.  Built from
//! the game's own footman's cry (and the Wilhelm scream and Factorio's alert, each one in
//! ten, and a quack, one in a hundred), so no file of it ships.  A cry sped up keeps its pitch, as on the page.

const RATE: u32 = 44100;
/// The page's numbers: how long it lasts, how fast a cry goes at most, how close together
/// the cries come at the end, and one in how many is each of the others,
/// or before them a quack.
const SECONDS: f32 = 30.0;
const FASTEST: f32 = 4.0;
const MIN_GAP: f32 = 0.05;
const OTHER_ODDS: usize = 10;
const QUACK_ODDS: usize = 100;

/// The sound, as a WAV file: `cry`, the `others`, and `quack` are sound files' bytes.
pub fn render(cry: Vec<u8>, others: Vec<Vec<u8>>, quack: Option<Vec<u8>>) -> Option<Vec<u8>> {
    let cry = w3_audio::decode_mono(cry, RATE).filter(|c| !c.is_empty())?;
    let others: Vec<Vec<f32>> = others.into_iter().filter_map(|o| w3_audio::decode_mono(o, RATE)).filter(|c| !c.is_empty()).collect();
    let quack = quack.and_then(|q| w3_audio::decode_mono(q, RATE)).filter(|c| !c.is_empty());
    let mix = mix(|| match &quack {
        Some(q) if rand::random_range(0..QUACK_ODDS) == 0 => q,
        _ => others.get(rand::random_range(0..OTHER_ODDS)).unwrap_or(&cry),
    });
    Some(wav(&mix))
}

/// The cries mixed, `pick` choosing each one's sound.
fn mix<'a>(mut pick: impl FnMut() -> &'a [f32]) -> Vec<f32> {
    let mut out = vec![0.0f32; (SECONDS * RATE as f32) as usize];
    let mut at = 0.0f32;
    loop {
        let sound = pick();
        let length = sound.len() as f32 / RATE as f32;
        let gap = length * (MIN_GAP / length).powf(at / SECONDS);
        let rate = (length / gap).clamp(1.0, FASTEST);
        // The last cries end with the time.
        if at + length / rate > SECONDS {
            break;
        }
        let start = (at * RATE as f32) as usize;
        for (o, s) in out[start..].iter_mut().zip(quicken(sound, rate)) {
            *o += s;
        }
        at += gap.max(MIN_GAP);
    }
    // Where many overlap, eased under full scale rather than clipped.
    for s in &mut out {
        *s = 0.9 * s.tanh();
    }
    out
}

/// A sound `rate` times as fast at its own pitch: overlapping windows of it laid closer
/// together, each taken where it best continues the last (WSOLA).
fn quicken(src: &[f32], rate: f32) -> Vec<f32> {
    const WINDOW: usize = 1024;
    const HOP: usize = WINDOW / 2;
    const SEEK: usize = 256;
    let n = (src.len() as f32 / rate) as usize;
    if rate <= 1.0 || src.len() < WINDOW {
        return src[..n.min(src.len())].to_vec();
    }
    let get = |i: usize| src.get(i).copied().unwrap_or(0.0);
    let window: Vec<f32> = (0..WINDOW).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WINDOW as f32).cos()).collect();
    let mut out = vec![0.0f32; n + WINDOW];
    // Where the last window would have gone on to.
    let mut follow = 0;
    for k in 0..n.div_ceil(HOP) {
        let want = (k as f32 * HOP as f32 * rate) as usize;
        let from = if k == 0 {
            0
        } else {
            // (Every eighth sample is enough to match by, and keeps the making short.)
            let next: Vec<f32> = (0..HOP).step_by(8).map(|i| get(follow + i)).collect();
            let like = |c: usize| next.iter().zip(src.get(c..).unwrap_or_default().iter().step_by(8)).map(|(a, b)| a * b).sum::<f32>();
            let first = want.saturating_sub(SEEK);
            (first..want + SEEK).step_by(8).map(|c| (c, like(c))).max_by(|a, b| a.1.total_cmp(&b.1)).map_or(want, |c| c.0)
        };
        for i in 0..WINDOW {
            // The first window starts at full, having none before it to fade from.
            let w = if k == 0 && i < HOP { 1.0 } else { window[i] };
            out[k * HOP + i] += w * get(from + i);
        }
        follow = from + HOP;
    }
    out.truncate(n);
    // Its end is cut short: faded, so it does not click.
    let fade = HOP.min(n);
    for (i, s) in out[n - fade..].iter_mut().enumerate() {
        *s *= 1.0 - i as f32 / fade as f32;
    }
    out
}

/// 16-bit mono PCM.
fn wav(samples: &[f32]) -> Vec<u8> {
    let bytes = samples.len() as u32 * 2;
    let mut v = Vec::with_capacity(44 + bytes as usize);
    v.extend(b"RIFF");
    v.extend((36 + bytes).to_le_bytes());
    v.extend(b"WAVEfmt ");
    v.extend(16u32.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(RATE.to_le_bytes());
    v.extend((RATE * 2).to_le_bytes());
    v.extend(2u16.to_le_bytes());
    v.extend(16u16.to_le_bytes());
    v.extend(b"data");
    v.extend(bytes.to_le_bytes());
    for s in samples {
        v.extend(((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seconds: f32) -> Vec<f32> {
        (0..(seconds * RATE as f32) as usize).map(|i| 0.5 * (std::f32::consts::TAU * 440.0 * i as f32 / RATE as f32).sin()).collect()
    }

    fn pitch(s: &[f32]) -> f32 {
        s.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32 * RATE as f32 / s.len() as f32
    }

    #[test]
    fn quickened_cries_keep_their_pitch() {
        for rate in [1.0, 1.7, 4.0] {
            let q = quicken(&tone(1.25), rate);
            assert!((q.len() as f32 / RATE as f32 - 1.25 / rate).abs() < 0.001);
            assert!((pitch(&q) - 440.0).abs() < 20.0, "{rate}: {}", pitch(&q));
        }
    }

    #[test]
    fn cries_fill_the_half_minute() {
        let mut n = 0usize;
        let (cry, others, quack) = (tone(1.25), [tone(1.1), tone(0.6)], tone(0.25));
        let m = mix(|| {
            n += 1;
            if n % 100 == 0 { &quack } else { others.get(n % 10).unwrap_or(&cry) }
        });
        assert_eq!(m.len(), 30 * RATE as usize);
        assert!((150..200).contains(&n), "{n} cries");
        // Sounding throughout, to within a moment of its end.
        assert!(m[..(29.8 * RATE as f32) as usize].chunks(RATE as usize / 10).all(|c| c.iter().any(|s| s.abs() > 0.05)));
        assert!(m.iter().all(|s| s.abs() <= 0.9));
        let decoded = w3_audio::decode_mono(wav(&m), RATE).map(|d| d.len());
        // (Longer than the sound keeps decoded: it is streamed.)
        assert_eq!(decoded, None);
        assert_eq!(w3_audio::decode_mono(wav(&m[..1000]), RATE).map(|d| d.len()), Some(1000));
    }
}
