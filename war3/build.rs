//! Gives the program the commit it is built from, for the main menu's version line:
//! WAR3_GIT_HASH is " (<hash>)", with "-dirty" after the hash if tracked files differ from
//! the commit, or empty when built outside the project's repository (a source archive).
//! And a hash of the simulation's sources, WAR3_SIM_HASH, which network games' players
//! compare (`gamecheck`): the same for the same sources however they were come by.

use std::path::Path;
use std::process::Command;

/// A git command's output, trimmed, if it succeeds.  It takes no optional locks, so a
/// build does not get in the way of another git command.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").env("GIT_OPTIONAL_LOCKS", "0").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn hash() -> Option<String> {
    // Sources unpacked inside some other repository are not of its commit.
    if git(&["rev-parse", "--show-prefix"])? != "war3/" {
        return None;
    }
    let hash = git(&["rev-parse", "--short=7", "HEAD"])?;
    let dirty = git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
    Some(if dirty { format!("{hash}-dirty") } else { hash })
}

/// The crates a game's course depends on.
const SIMULATION: [&str; 4] = ["formats", "game", "jass", "mpq"];

/// The Rust sources under `dir`, by their paths from `root` with forward slashes.
fn sources(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    for e in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = e.unwrap().path();
        if path.is_dir() {
            sources(root, &path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            out.push((name, std::fs::read(&path).unwrap()));
        }
    }
}

/// The simulation's sources' hash (FNV-1a), in the same order on every system and
/// without the carriage returns a Windows checkout adds.
fn simulation() -> u64 {
    let root = Path::new("../crates");
    let mut files = Vec::new();
    for c in SIMULATION {
        sources(root, &root.join(c).join("src"), &mut files);
    }
    files.sort();
    let bytes = files.iter().flat_map(|(n, b)| n.bytes().chain([0]).chain(b.iter().copied().filter(|&b| b != b'\r')).chain([0]));
    bytes.fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

fn main() {
    // Run again when a commit or checkout moves HEAD (its log has each move), or when the
    // sources change.  Only paths that exist: a missing one would run this every build.
    let mut watched: Vec<String> = ["HEAD", "logs/HEAD"].iter().filter_map(|p| git(&["rev-parse", "--git-path", p])).collect();
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watched.extend(git(&["rev-parse", "--git-path", &branch]));
    }
    watched.extend(["build.rs", "Cargo.toml", "src", "sounds", "../crates", "../Cargo.toml", "../Cargo.lock"].map(String::from));
    for path in watched.iter().filter(|p| Path::new(p).exists()) {
        println!("cargo::rerun-if-changed={path}");
    }
    let hash = hash().map_or(String::new(), |h| format!(" ({h})"));
    println!("cargo::rustc-env=WAR3_GIT_HASH={hash}");
    println!("cargo::rustc-env=WAR3_SIM_HASH={:016x}", simulation());
}
