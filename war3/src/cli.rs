//! Command-line options.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::Parser;

/// Command-line options.  The original's switches (from war3.exe's Storm argument table at
/// 0x45d090: -d3d, -opengl, -swtnl, -classic, -datadir, -loadfile, -gametype, -fullscreen,
/// -window) are accepted with either one or two leading dashes.
#[derive(Parser, Debug)]
#[command(name = "war3", version, about = "Warcraft III: Reign of Chaos and The Frozen Throne")]
pub struct Args {
    /// Play Reign of Chaos instead of The Frozen Throne.
    #[arg(long)]
    pub classic: bool,

    /// Directory holding the game's data archives (War3.mpq and friends).
    #[arg(long, value_name = "DIR")]
    pub datadir: Option<PathBuf>,

    /// Map, saved game, or replay to load at startup.
    #[arg(long, value_name = "FILE")]
    pub loadfile: Option<PathBuf>,

    /// Game type to use with --loadfile.
    #[arg(long, value_name = "TYPE")]
    pub gametype: Option<String>,

    /// Run in a window.
    #[arg(long, conflicts_with = "fullscreen")]
    pub window: bool,

    /// Run fullscreen (the default) on the display in use (on Windows, the primary one), at
    /// its native resolution.
    #[arg(long)]
    pub fullscreen: bool,

    /// Render with OpenGL.
    #[arg(long, conflicts_with = "d3d")]
    pub opengl: bool,

    /// Render with Vulkan where OpenGL is the default (Android).
    #[arg(long)]
    pub vulkan: bool,

    /// Render with Direct3D (Direct3D 12 on Windows).
    #[arg(long)]
    pub d3d: bool,

    /// Accepted for compatibility; vertex processing always runs on the GPU.
    #[arg(long)]
    pub swtnl: bool,

    /// Window width; defaults to the native width of the window's display.
    #[arg(long, value_name = "PIXELS")]
    pub width: Option<u32>,

    /// Window height; defaults to the native height of the window's display.
    #[arg(long, value_name = "PIXELS")]
    pub height: Option<u32>,

    /// Disable vertical sync.
    #[arg(long)]
    pub no_vsync: bool,

    /// For measuring: leave parts of the world's drawing out (bits: 1 sky, 2 ground, 4
    /// decals, 8 models, 16 water, 32 particles, 64 the interface).
    #[arg(long, hide = true, default_value_t = 0)]
    pub debug_skip: u32,

    /// A host whose game the Local Area Network screen lists though it is on another
    /// network (repeatable).  Its game port is asked for its game (UDP), and the game is
    /// joined at the port named here, or else at the one the game gives (TCP).
    #[arg(long, value_name = "HOST[:PORT]")]
    pub connect: Vec<String>,

    /// Keep profiles, settings, saved games, replays, and captures in this folder instead
    /// of the platform's data folder.
    #[arg(long, value_name = "DIR")]
    pub userdir: Option<PathBuf>,

    /// Touch controls from the start (they also come on with the first touch): a tap
    /// orders or selects, a drag draws a selection box, two fingers move and zoom the map,
    /// and the console has buttons for what a keyboard does.
    #[arg(long)]
    pub touch: bool,

    /// The profile to make and choose when there is none yet (a launcher's player name;
    /// a touch device without a keyboard starts with one this way).
    #[arg(long, value_name = "NAME")]
    pub profile: Option<String>,

    /// Log the frame rate every few seconds (`perf:` lines).
    #[arg(long)]
    pub perf_log: bool,

    /// Show the performance overlay from the start (F7 toggles it).
    #[arg(long)]
    pub perf: bool,

    /// The share of the screen's pixels drawn, the display scaling the frame up (Android;
    /// at most 1080 lines on the short side by default).
    #[arg(long, value_name = "SHARE")]
    pub render_scale: Option<f32>,

    /// Draw doodads and destructables out of view too (for tests).
    #[arg(long, hide = true)]
    pub no_cull: bool,

    /// Leave the game's threads to the system's scheduler (phones: they are kept on the
    /// fastest cores otherwise).
    #[arg(long)]
    pub no_pin: bool,

    /// Panic at once (to test the crash notes).
    #[arg(long, hide = true)]
    pub crash_test: bool,

    /// Write crash notes into this folder, for a launcher to send on.
    #[arg(long, value_name = "DIR")]
    pub crash_dir: Option<PathBuf>,

    /// A folder of maps listed beside the game's Maps folder (repeatable).
    #[arg(long, value_name = "DIR")]
    pub maps: Vec<PathBuf>,

    /// Bring back the tower clone bug: double-clicking a structure's upgrade hires a copy
    /// of what it becomes.  Every player in a network game needs it, or the game desyncs.
    #[arg(long)]
    pub tower_clone_bug: bool,
}

impl Args {
    /// The options a touch device starts with: fullscreen, touch controls.
    pub fn touch_defaults() -> Args {
        Self::touch_defaults_with(&[])
    }

    /// The same with more switches (as on a command line); switches it cannot read are left out.
    pub fn touch_defaults_with(extra: &[String]) -> Args {
        let line = std::iter::once("war3".to_string()).chain(extra.iter().cloned());
        let mut a = Args::try_parse_from(normalize_args(line.map(OsString::from))).unwrap_or_else(|_| Args::parse_from(["war3"]));
        a.touch = true;
        a
    }
}

const LEGACY_SWITCHES: &[&str] = &[
    "classic", "datadir", "loadfile", "gametype", "window", "fullscreen", "opengl", "d3d", "swtnl",
];

/// Rewrites the original's single-dash switches (`-window`) to clap's form (`--window`).
pub fn normalize_args(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    args.into_iter()
        .map(|a| match a.to_str() {
            Some(s) if s.starts_with('-') && !s.starts_with("--") => {
                let name = &s[1..];
                if LEGACY_SWITCHES.iter().any(|w| w.eq_ignore_ascii_case(name)) {
                    OsString::from(format!("--{}", name.to_ascii_lowercase()))
                } else {
                    a
                }
            }
            _ => a,
        })
        .collect()
}

