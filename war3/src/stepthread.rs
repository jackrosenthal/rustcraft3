//! The thread a game played alone takes its steps on, while the main thread hands the
//! frame to the display (`Scene::run_deferred_tick`), and the cores both run on.

use std::sync::mpsc::{Receiver, Sender, channel};

struct Job(*mut w3_game::Game, f32);
// SAFETY: see `StepThread::start`.
unsafe impl Send for Job {}

/// A thread kept for the game's steps (a new one each frame started on whatever core
/// was free, on a phone often a slow one).
pub struct StepThread {
    jobs: Sender<Job>,
    done: Receiver<std::thread::Result<()>>,
}

/// A step under way; `wait` (or dropping it) waits for its end.
pub struct Running<'a> {
    thread: &'a StepThread,
    waited: bool,
}

impl StepThread {
    pub fn new() -> StepThread {
        let (jobs, rx) = channel::<Job>();
        let (tx, done) = channel();
        std::thread::Builder::new()
            .name("step".into())
            .spawn(move || {
                pin_to_fast_cores();
                while let Ok(Job(game, dt)) = rx.recv() {
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let _z = crate::perf::zones::zone("tick");
                        // SAFETY: `start`'s caller holds the game for the step's length.
                        unsafe { (*game).tick(dt) };
                    }));
                    if tx.send(r).is_err() {
                        break;
                    }
                }
            })
            .expect("step thread");
        StepThread { jobs, done }
    }

    /// Starts a step of `dt` seconds of the game.
    ///
    /// # Safety
    /// Nothing may touch the game until the returned `Running` is waited for or dropped,
    /// and the game may hold no shared pointer that something outside it holds too.
    pub unsafe fn start(&self, game: &mut w3_game::Game, dt: f32) -> Running<'_> {
        let sent = self.jobs.send(Job(game, dt)).is_ok();
        Running { thread: self, waited: !sent }
    }
}

impl Running<'_> {
    pub fn wait(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        if std::mem::replace(&mut self.waited, true) {
            return;
        }
        match self.thread.done.recv() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => std::panic::resume_unwind(e),
            Err(_) => log::error!("step thread gone"),
        }
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        // (On unwinding the game must not be touched while the step goes on.)
        if !self.waited {
            self.waited = true;
            let _ = self.thread.done.recv();
        }
    }
}

/// Whether `pin_to_fast_cores` pins (`--no-pin` turns it off).
pub static PIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Keeps the calling thread on the processor's fastest cores, on a phone's big.LITTLE
/// processor (the scheduler otherwise starts a busy thread on a slow core and moves it
/// late); elsewhere it does nothing.
pub fn pin_to_fast_cores() {
    #[cfg(target_os = "android")]
    if PIN.load(std::sync::atomic::Ordering::Relaxed) {
        let freq = |c: usize| std::fs::read_to_string(format!("/sys/devices/system/cpu/cpu{c}/cpufreq/cpuinfo_max_freq")).ok().and_then(|s| s.trim().parse::<u64>().ok());
        let n = std::thread::available_parallelism().map_or(8, |n| n.get()).max(8);
        let freqs: Vec<(usize, u64)> = (0..n).filter_map(|c| freq(c).map(|f| (c, f))).collect();
        let Some(&(_, top)) = freqs.iter().max_by_key(|(_, f)| *f) else { return };
        // The fastest cores, and the next tier too when the fastest are a single core
        // (a "prime" core).
        let mut fast: Vec<usize> = freqs.iter().filter(|(_, f)| *f == top).map(|(c, _)| *c).collect();
        if fast.len() < 2 {
            if let Some(&(_, second)) = freqs.iter().filter(|(_, f)| *f < top).max_by_key(|(_, f)| *f) {
                fast.extend(freqs.iter().filter(|(_, f)| *f == second).map(|(c, _)| *c));
            }
        }
        // SAFETY: a CPU set built and passed as the call wants, for this thread (0).
        unsafe {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            for c in &fast {
                libc::CPU_SET(*c, &mut set);
            }
            if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) != 0 {
                log::warn!("pinning to cores {fast:?} failed");
            } else {
                log::info!("thread pinned to cores {fast:?}");
            }
        }
    }
}
