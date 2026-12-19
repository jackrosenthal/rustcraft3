//! `shopdump <datadir> <map> <minutes>`: plays a map headless with player 1 local, picks
//! the first hero offered by selecting it, and lists every shop's goods each minute.
use std::path::Path;
use w3_game::objects::id_str;
fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let data = war3::data::GameData::open(Path::new(&a[1]), false)?;
    data.chain.mount(std::sync::Arc::new(w3_mpq::Archive::open(&a[2])?), None, war3::data::PRIORITY_MAP);
    let mins: u32 = a.get(3).map_or(3, |s| s.parse().unwrap());
    // A custom (not melee) map plays with the custom data set, as the game does.
    data.select_data_set(war3::data::DataSet::Custom);
    let mut g = w3_game::Game::load(data.chain.clone(), 1)?;
    g.config()?;
    g.start(|id, _| if id == 0 { w3_game::SlotFill::Local } else { w3_game::SlotFill::Empty })?;
    let dt = 1.0 / 32.0;
    let mut picked = false;
    for step in 0..(mins * 60 * 32) {
        g.tick(dt);
        if !picked && step % 32 == 0 {
            // Click every neutral-passive hero (the difficulty dial, then the hero ring).
            // (A neutral unit each second in turn: the dial's units, then a hero.)
            let cands: Vec<u32> = g.world.unit_order.iter().copied().filter(|&h| g.world.unit(h).is_some_and(|u| !u.dead && ((u.owner == 12 && !u.is_hero) || (u.owner == 14 && u.is_hero)))).collect();
            if step % (32 * 15) == 0 {
                let mut own = std::collections::BTreeMap::new();
                for &h in &g.world.unit_order { if let Some(u) = g.world.unit(h) { *own.entry((u.owner, u.is_hero)).or_insert(0) += 1; } }
                eprintln!("t={} cands={} owners={:?}", step / 32, cands.len(), own);
            }
            if !cands.is_empty() {
                let h = cands[(step as usize / 32) % cands.len()];
                g.set_selection(0, &[h]);
                g.set_selection(0, &[]);
            }
            if g.world.unit_order.iter().any(|&h| g.world.unit(h).is_some_and(|u| u.owner == 0 && u.is_hero)) {
                picked = true;
                println!("hero picked at {}s", step / 32);
            }
        }
        if step % (60 * 32) == 60 * 32 - 1 {
            println!("== minute {}", (step + 1) / (60 * 32));
            let w = &g.world;
            for &h in &w.unit_order {
                let Some(u) = w.unit(h) else { continue };
                let (items, units) = w.shop_goods(h);
                if items.is_empty() && units.is_empty() { continue; }
                let show = |v: &Vec<w3_game::objects::Id>| v.iter().map(|&i| {
                    let name = w.objects.items.get(i).or_else(|| w.objects.units.get(i)).map(|o| o.str("Name")).unwrap_or_default();
                    format!("{}({}) {}/{}", id_str(i), name, w.stock_count(h, i), w.shops.added.get(&(h, i)).or_else(|| w.shops.stock.get(&(h, i))).map_or(-1, |s| s.max))
                }).collect::<Vec<_>>().join(", ");
                println!("{} {:?} owner {}: items [{}] units [{}]", id_str(u.type_id), w.objects.units.get(u.type_id).map(|o| o.str("Name")), u.owner, show(&items), show(&units));
            }
        }
    }
    Ok(())
}
