//! Named timing zones (`--perf-log`): `let _z = zone("units");` adds the time until the end
//! of its scope to that name; `line` reports the means per frame and starts again.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

static ON: AtomicBool = AtomicBool::new(false);
static TOTALS: Mutex<BTreeMap<&'static str, (f64, u32)>> = Mutex::new(BTreeMap::new());

pub fn enable(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub struct Zone(Option<(&'static str, Instant)>);

pub fn zone(name: &'static str) -> Zone {
    Zone(ON.load(Ordering::Relaxed).then(|| (name, Instant::now())))
}

impl Drop for Zone {
    fn drop(&mut self) {
        if let Some((name, t)) = self.0 {
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            if let Ok(mut m) = TOTALS.lock() {
                let e = m.entry(name).or_insert((0.0, 0));
                e.0 += ms;
                e.1 += 1;
            }
        }
    }
}

/// The zones' milliseconds per frame over `frames` frames, then cleared.
pub fn line(frames: u32) -> String {
    TOTALS.lock().map_or(String::new(), |mut m| {
        let mut v: Vec<_> = m.iter().map(|(k, (ms, _))| (*k, ms / frames.max(1) as f64)).collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        m.clear();
        v.iter().filter(|(_, ms)| *ms >= 0.05).map(|(k, ms)| format!("{k} {ms:.2}")).collect::<Vec<_>>().join(", ")
    })
}
