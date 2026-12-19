//! `preloaddump <datadir> <map>`: runs a map's script and prints the files it preloaded
//! (a test map's Preload lines).
use std::path::Path;
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let data = war3::data::GameData::open(Path::new(&a[1]), false)?;
    data.chain.mount(std::sync::Arc::new(w3_mpq::Archive::open(&a[2])?), None, war3::data::PRIORITY_MAP);
    // A custom (not melee) map plays with the custom data set, as the game does.
    data.select_data_set(war3::data::DataSet::Custom);
    let mut g = w3_game::Game::load(data.chain.clone(), 1)?;
    g.config()?;
    g.world.preload.dir = Some(std::env::temp_dir());
    g.start(|id, _| if id == 0 { w3_game::SlotFill::Local } else { w3_game::SlotFill::Empty })?;
    for f in &g.world.preload.files {
        println!("{f}");
    }
    Ok(())
}
