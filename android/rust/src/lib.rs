//! The Android app's native part.  The app's Java launcher (android/app) checks the
//! storage access, finds the game's folder, and writes what it found into the app's own
//! files before it starts this activity:
//!
//! - `files/datadir.txt`: the folder holding War3.mpq (on shared storage),
//! - `files/maps.txt`: more map folders, one a line (the release's map collection).
//!
//! The player's data (profiles, settings, saved games, replays) stays in `files/user`.
//! A panic is written to `files/crash/<time>.txt`, which the launcher logs on the next
//! start.

#[cfg(target_os = "android")]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid;
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("war3"));
    let files = app.internal_data_path().unwrap_or_else(|| "/data/local/tmp".into());
    war3::crash::install(files.join("crash"));
    let read = |name: &str| std::fs::read_to_string(files.join(name)).unwrap_or_default();
    let datadir = read("datadir.txt").trim().to_string();
    let maps: Vec<std::path::PathBuf> = read("maps.txt").lines().map(str::trim).filter(|l| !l.is_empty()).map(Into::into).collect();
    // Test switches, one a line, in the app's folder on shared storage (Android/data/<package>/files/args.txt).
    let extra: Vec<String> = app.external_data_path().and_then(|d| std::fs::read_to_string(d.join("args.txt")).ok()).map(|t| t.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()).unwrap_or_default();
    let mut args = war3::cli::Args::touch_defaults_with(&extra);
    args.datadir = (!datadir.is_empty()).then(|| datadir.into());
    args.userdir = Some(files.join("user"));
    args.maps = maps;
    let event_loop = match winit::event_loop::EventLoop::builder().with_android_app(app).build() {
        Ok(e) => e,
        Err(e) => {
            log::error!("event loop: {e}");
            return;
        }
    };
    if let Err(e) = war3::app::run_with(args, event_loop) {
        log::error!("{e:#}");
        war3::crash::report(&format!("{e:#}"));
    }
}
