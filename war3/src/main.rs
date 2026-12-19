//! Warcraft III: Reign of Chaos and The Frozen Throne.

use clap::Parser;
use war3::cli::{Args, normalize_args};

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info,wgpu_core=warn,wgpu_hal=warn,naga=warn")).init();
    let args = Args::parse_from(normalize_args(std::env::args_os()));
    if let Some(d) = args.crash_dir.clone() {
        war3::crash::install(d);
    }
    let r = war3::app::run(args);
    // (A folder without the game is the player's to fix, not a fault.)
    if let Err(e) = r.as_ref().map_err(|e| format!("{e:#}")).map_err(|e| (!e.contains("War3.mpq not found")).then_some(e)) {
        let Some(e) = e else { return r };
        war3::crash::report(&e);
    }
    r
}
