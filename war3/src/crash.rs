//! Crash notes: a panic or a fatal error is written as a small text file into a folder,
//! for whatever started the game (a start script, the Android app's launcher) to pick up.
//! Nothing personal goes into it: the message,
//! where it happened, the program's version and the platform.

use std::path::PathBuf;
use std::sync::OnceLock;

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Writes panics into `dir` from now on (the default hook still prints them).
pub fn install(dir: PathBuf) {
    if DIR.set(dir).is_err() {
        return;
    }
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        let bt = std::backtrace::Backtrace::force_capture();
        let text = format!("panic in thread {thread} at {at}: {msg}\n\n{bt}");
        log::error!("{text}");
        report(&text);
        default(info);
    }));
}

/// Writes one crash note (`<seconds since 1970>.txt`); its first line is the title.
pub fn report(text: &str) {
    let Some(dir) = DIR.get() else { return };
    let _ = std::fs::create_dir_all(dir);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let head = format!("rustcraft3 {} {} {}\n", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    let _ = std::fs::write(dir.join(format!("{now}.txt")), format!("{}\n{head}{}", text.lines().next().unwrap_or(""), text));
}
