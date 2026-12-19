//! Scripted play test: loads a map, runs commands, steps the simulation, and writes a PNG.
//!
//! `playtest <datadir> <map> <out.png> <width> <height> <commands...>`
//! Commands: `select x0 y0 x1 y1` (screen box), `click x y` (right click), `wait secs`,
//! `camera x y`.

use std::path::Path;

use war3::data::GameData;
use war3::scene::{Assets, Scene};

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    // RC3_PPROF (the `profile` feature): a CPU profile of the run (war3::perf).
    war3::perf::start_profile();
    let a: Vec<String> = std::env::args().collect();
    let (w, h): (u32, u32) = if a.len() > 5 { (a[4].parse()?, a[5].parse()?) } else { (1920, 1080) };
    let data = GameData::open(Path::new(&a[1]), std::env::var("W3CLASSIC").is_ok())?;
    // W3_DRAWS: each of the main generator's draws, and where it came from.
    if std::env::var_os("W3_DRAWS").is_some() {
        w3_game::rng::TRACE.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // W3SEED: the game's random seed (hex), as a save's slot table has it.
    if let Ok(v) = std::env::var("W3SEED") {
        data.setup_seed.set(u32::from_str_radix(v.trim_start_matches("0x"), 16)?);
    }
    // W3TAGTRACE: record the engine objects' tags as taken and freed (for `tagtrace`).
    if std::env::var("W3TAGTRACE").is_ok() {
        w3_game::tags::RECORD.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // W3CAMPAIGN: a custom campaign (.w3n) whose maps and data the map is played with.
    if let Ok(c) = std::env::var("W3CAMPAIGN") {
        data.chain.mount(std::sync::Arc::new(w3_mpq::Archive::open(&c)?), None, war3::data::PRIORITY_CAMPAIGN);
    }
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    desc.backends = wgpu::Backends::PRIMARY.with_env();
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut assets = Assets::new(&device, &queue, &data);
    // A saved game (.w3z) starts its map with the saved state.
    let (map, restore) = if a[2].to_ascii_lowercase().ends_with(".w3z") {
        let save = w3_game::save::read(Path::new(&a[2]))?;
        (data.map_of_save(&save).to_string_lossy().to_string(), Some(save))
    } else {
        (a[2].clone(), None)
    };
    // W3LOBBY="L1,C3" fills the slots in order: L the local player, R a human on another
    // computer, C a computer, E empty, O the local player observing, each followed by its
    // race (1 Human, 2 Orc, 3 Undead, 4 Night Elf, none random).
    let lobby: Option<Vec<w3_game::LobbySlot>> = std::env::var("W3LOBBY").ok().map(|v| {
        v.split(',')
            .enumerate()
            .map(|(i, s)| {
                let fill = match s.chars().next() {
                    Some('L') => w3_game::SlotFill::Local,
                    Some('R') => w3_game::SlotFill::Remote,
                    Some('C') => w3_game::SlotFill::Computer,
                    Some('O') => w3_game::SlotFill::Observer(true),
                    _ => w3_game::SlotFill::Empty,
                };
                // An optional "t<team>" after the race puts the slot on that team.
                let (race, team) = match s[1..].split_once('t') {
                    Some((r, t)) => (r.parse().ok(), t.parse().unwrap_or(i as i32)),
                    None => (s[1..].parse().ok(), i as i32),
                };
                let team = if s.starts_with('O') { 12 } else { team };
                w3_game::LobbySlot { player: i as u8, fill, name: None, race, team, color: i as i32, handicap: 100.0, difficulty: 1 }
            })
            .collect()
    });
    // W3REPLAY: a replay to watch on the map instead of playing.
    let replay = match std::env::var("W3REPLAY") {
        Ok(f) => Some(w3_game::replay::Replay::parse(&std::fs::read(f)?)?),
        Err(_) => None,
    };
    let mut scene = Scene::load(&device, &queue, format, &data, &mut assets, Path::new(&map), w as f32 / h as f32, lobby.as_deref(), restore, replay)?;
    scene.sync_units(&device, &queue, &mut assets);
    scene.sync_destructables(&device, &queue, &mut assets);
    scene.sync_items(&device, &queue, &mut assets);
    // W3SAVES: where the game menu keeps saved games, for testing.
    if let Ok(d) = std::env::var("W3SAVES") {
        scene.saves_dir = d.clone().into();
        if let Some(g) = scene.game.as_mut() {
            g.world.saves_dir = Some(d.into());
        }
    }
    let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    let color = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: w3_render::gpu::DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let cv = color.create_view(&Default::default());
    let dv = depth.create_view(&Default::default());
    let mut i = 6;
    let num = |s: &str| s.parse::<f32>().unwrap();
    // A handle, whole (handles pass 2^24, past what an f32 holds exactly).
    let hnd = |s: &str| s.parse::<u32>().unwrap();
    let mut a = a;
    let mut flow_last: Vec<String> = Vec::new();
    let mut touch = war3::touch::Touch::new(true);
    while i < a.len() {
        scene.update_menu(&assets.frames, w as f32 / h as f32);
        scene.sync_hud(&assets.frames, w as f32 / h as f32);
        // "@type" or "@type#k" in a command's arguments: player 0's living unit of that
        // type (the k-th, from 0, in the order units were made), as its handle.
        if let Some(g) = scene.game.as_ref() {
            for k in i + 1..a.len().min(i + 5) {
                let Some(spec) = a[k].strip_prefix('@') else { continue };
                let (ty, nth) = spec.split_once('#').map_or((spec, 0), |(t, n)| (t, n.parse().unwrap_or(0)));
                let id = w3_game::objects::id_from_str(ty);
                let found = g.world.unit_order.iter().copied().filter(|&h| g.world.unit(h).is_some_and(|u| u.owner == 0 && !u.dead && u.type_id == id)).nth(nth);
                a[k] = found.unwrap_or(0).to_string();
            }
        }
        match a[i].as_str() {
            // build <worker> <type> <x> <y>: the interface's build order at a map point,
            // snapped as its placement snaps.
            "build" => {
                if let Some(g) = scene.game.as_mut() {
                    let (u, id) = (hnd(&a[i + 1]), w3_game::objects::id_from_str(&a[i + 2]));
                    let (x, y) = g.world.snap_placement(id, num(&a[i + 3]), num(&a[i + 4]));
                    let r = g.apply(w3_game::replay::Command::Build { worker: u, id, x, y, queue: false });
                    eprintln!("build {} at {x} {y}: {r:?} gold {} lumber {}", a[i + 2], g.world.players[0].get_state(1), g.world.players[0].get_state(2));
                }
                i += 5;
            }
            // findplace <type> <x> <y>: the nearest places, 64 apart, where the structure
            // can be built.
            "findplace" => {
                if let Some(g) = scene.game.as_mut() {
                    let id = w3_game::objects::id_from_str(&a[i + 1]);
                    let (x0, y0) = (num(&a[i + 2]), num(&a[i + 3]));
                    let mut found = Vec::new();
                    for r in 0..40i32 {
                        for dx in -r..=r {
                            for dy in -r..=r {
                                if dx.abs().max(dy.abs()) != r {
                                    continue;
                                }
                                let (x, y) = g.world.snap_placement(id, x0 + dx as f32 * 64.0, y0 + dy as f32 * 64.0);
                                if found.len() < 6 && g.world.can_place(id, x, y) && !found.contains(&(x, y)) {
                                    found.push((x, y));
                                }
                            }
                        }
                    }
                    eprintln!("places {} {:?}", a[i + 1], found);
                }
                i += 4;
            }
            // train <structure> <type>, upgrade <structure> <type>: the interface's train
            // and upgrade commands.
            "train" | "upgrade" => {
                if let Some(g) = scene.game.as_mut() {
                    let (b, id) = (hnd(&a[i + 1]), w3_game::objects::id_from_str(&a[i + 2]));
                    let c = if a[i] == "train" { w3_game::replay::Command::Train { building: b, id } } else { w3_game::replay::Command::Upgrade { building: b, id } };
                    let r = g.apply(c);
                    eprintln!("{} {}: {r:?} gold {} lumber {}", a[i], a[i + 2], g.world.players[0].get_state(1), g.world.players[0].get_state(2));
                }
                i += 3;
            }
            // cardof <unit> <main|build>: the unit's command card page, each button's
            // action, place, whether enabled, tip, costs, and requirements.
            "cardof" => {
                scene.selection = vec![hnd(&a[i + 1])];
                let page = if a[i + 2] == "build" { war3::card::Page::Build } else { war3::card::Page::Main };
                if let Some(hd) = scene.hud.as_mut() {
                    hd.page = page;
                }
                for b in scene.card_now(&assets.frames) {
                    eprintln!("card {:?} ({},{}) enabled {} \"{}\" costs {:?} {}", b.action, b.x, b.y, b.enabled, b.tip, b.costs, b.requires.replace('\n', " "));
                }
                if let Some(hd) = scene.hud.as_mut() {
                    hd.page = war3::card::Page::Main;
                }
                i += 3;
            }
            // owned <player>: the player's units, with handles, types, and what they do.
            // speeds <player>: each of a player's living units' move speed and place.
            "speeds" => {
                if let Some(g) = scene.game.as_ref() {
                    let p = num(&a[i + 1]) as u8;
                    for &h in &g.world.unit_order {
                        if let Some(u) = g.world.unit(h).filter(|u| u.owner == p && !u.dead) {
                            eprintln!("speed {h} {} {:.4} at {:.2} {:.2} t {:.2}", w3_game::objects::id_str(u.type_id), u.move_speed, u.x, u.y, g.world.time);
                        }
                    }
                }
                i += 2;
            }
            "owned" => {
                if let Some(g) = scene.game.as_ref() {
                    let p = num(&a[i + 1]) as u8;
                    for &h in &g.world.unit_order {
                        if let Some(u) = g.world.unit(h).filter(|u| u.owner == p && !u.dead) {
                            eprintln!("owned {h} {} at {:.0} {:.0} constructing {:?} queue {:?} {:?}", w3_game::objects::id_str(u.type_id), u.x, u.y, u.constructing, u.queue.iter().map(|q| w3_game::objects::id_str(*q)).collect::<Vec<_>>(), u.action);
                        }
                    }
                }
                i += 2;
            }
            // ustate <unit>: a unit's type, life, construction or queue, abilities, and
            // weapons (damage, cooldown, range, splash, and targets).
            "ustate" => {
                if let Some(g) = scene.game.as_ref() {
                    let h = hnd(&a[i + 1]);
                    if let Some(u) = g.world.unit(h) {
                        let o = g.world.objects.units.get(u.type_id);
                        eprintln!("ustate {h} {} \"{}\" p{} life {:.1}/{:.0} build {:?} of {:.2} queue {:?} progress {:.2} abils {:?} acquire {} point value {} {:?} t {:.2}", w3_game::objects::id_str(u.type_id), o.map(|o| o.str("Name")).unwrap_or_default(), u.owner, u.life, u.max_life, u.constructing, u.build_time, u.queue.iter().map(|q| w3_game::objects::id_str(*q)).collect::<Vec<_>>(), u.queue_progress, u.abilities.iter().map(|(a, l)| format!("{}:{}", w3_game::objects::id_str(*a), l)).collect::<Vec<_>>(), u.acquire_range, o.map_or(0, |o| o.int("points")), u.action, g.world.time);
                        for (n, wp) in w3_game::sim::unit_weapons(&g.world, u) {
                            eprintln!("  weapon {n} damage {}+{}d{} cooldown {} range {} type {} {} areas {}/{}/{} targets {} missile speed {}", wp.base, wp.dice, wp.sides, wp.cooldown, wp.range, wp.attack_type, wp.weapon_type, wp.full_area, wp.half_area, wp.quarter_area, wp.targets, wp.missile_speed);
                        }
                    }
                }
                i += 2;
            }
            "select" => {
                scene.select((num(&a[i + 1]), num(&a[i + 2])), (num(&a[i + 3]), num(&a[i + 4])), (w, h), false);
                eprintln!("selected {:?}", scene.selection);
                i += 5;
            }
            // doodads <text>: doodad instances whose model path contains the text.
            "doodads" => {
                for inst in &scene.instances {
                    if inst.model.path.to_ascii_lowercase().contains(&a[i + 1].to_ascii_lowercase()) {
                        eprintln!("doodad {} at {:?} seq {:?} visible {}", inst.model.path, inst.transform.w_axis, inst.sequence, inst.visible);
                    }
                }
                i += 2;
            }
            // blightdump x y: the world's blighted terrain corners around a point.
            "blightdump" => {
                if let Some(g) = scene.game.as_ref() {
                    let w = &g.world;
                    if let Some(t) = w.terrain_heights.as_ref() {
                        let (x, y) = (num(&a[i + 1]), num(&a[i + 2]));
                        let cx = ((x - t.offset[0]) / 128.0).round() as i32;
                        let cy = ((y - t.offset[1]) / 128.0).round() as i32;
                        eprintln!("blight total {} of {}", w.blight.iter().filter(|b| **b).count(), w.blight.len());
                        for j in (cy - 4..=cy + 4).rev() {
                            let row: String = (cx - 6..=cx + 6).map(|i| if w.blight.get((j * t.width as i32 + i) as usize).copied().unwrap_or(false) { 'b' } else { '.' }).collect();
                            eprintln!("blight {row}");
                        }
                    }
                }
                i += 3;
            }
            // touch <down|move|up> <finger> [x y]: a finger on the touch screen (the touch
            // scheme's camera gestures reach the scene as the app gives them).
            "touch" => {
                let id: u64 = a[i + 2].parse().unwrap();
                let n = if a[i + 1] == "up" { 3 } else { 5 };
                let ev = match a[i + 1].as_str() {
                    "down" => TouchEv::Down(id, (num(&a[i + 3]), num(&a[i + 4]))),
                    "move" => TouchEv::Move(id, (num(&a[i + 3]), num(&a[i + 4]))),
                    _ => TouchEv::Up(id),
                };
                touch_send(&mut scene, &mut touch, ev, (w, h));
                touch_send(&mut scene, &mut touch, TouchEv::Frame, (w, h));
                i += n;
            }
            // touchmode: the touch scheme's interface (its buttons, no cursor), as `--touch`.
            "touchmode" => {
                war3::touch::set_cursor_hidden(true);
                i += 1;
            }
            // seltype <type>: player 0's living units of the type selected.
            "seltype" => {
                if let Some(g) = scene.game.as_ref() {
                    let id = w3_game::objects::id_from_str(&a[i + 1]);
                    scene.selection = g.world.unit_order.iter().copied().filter(|&h| g.world.unit(h).is_some_and(|u| u.owner == 0 && !u.dead && u.type_id == id)).collect();
                }
                i += 2;
            }
            // tgroup <k> <hold>: touch group button k (0 to 3) tapped, or held (1: it takes
            // the selection).
            "tgroup" => {
                scene.touch_group(num(&a[i + 1]) as usize, a[i + 2] == "1");
                i += 3;
            }
            // camfollow <unit|0>: the camera follows the unit (SetCameraTargetController).
            "camfollow" => {
                if let Some(g) = scene.game.as_mut() {
                    let u = hnd(&a[i + 1]);
                    g.world.camera.follow = (u != 0).then_some((u, 0.0, 0.0));
                }
                i += 2;
            }
            // camscript: a script camera call now (GameCamera.scripted_at).
            "camscript" => {
                if let Some(g) = scene.game.as_mut() {
                    g.world.camera.scripted_at = g.world.time;
                }
                i += 1;
            }
            // touchfuzz <events> <seed>: random fingers (up to three, lifted in any order,
            // anywhere on the screen, pinches past the zoom's ends), all lifted at the end;
            // says when the camera leaves the bounds (by more than its margin) or is not a
            // number.
            "touchfuzz" => {
                let ok = touch_fuzz(&mut scene, &mut touch, (w, h), num(&a[i + 1]) as usize, hnd(&a[i + 2]));
                println!("touchfuzz {}", if ok { "OK" } else { "FAILED" });
                i += 3;
            }
            // touchsweep <rounds>: two-finger gestures only, as a player's: pinch out to the
            // farthest zoom, pan to each map edge and corner (pinching there too), pinch in
            // to the nearest, the same again; says where each pan got to against the camera
            // bounds and whether every gesture still moved the camera.
            "touchsweep" => {
                let ok = touch_sweep(&mut scene, &mut touch, (w, h), num(&a[i + 1]) as usize);
                println!("touchsweep {}", if ok { "OK" } else { "FAILED" });
                i += 2;
            }
            "camdump" => {
                if let Some(g) = scene.game.as_ref() {
                    let c = &g.world.camera;
                    eprintln!("camera target {} {} fields {:?}", c.x, c.y, c.fields);
                }
                let r = &scene.camera;
                eprintln!("render camera target {:?} aoa {} rot {} dist {} fov {} roll {}", r.target, r.angle_of_attack, r.rotation, r.distance, r.fov, r.roll);
                i += 1;
            }
            // hover <x> <y>: moves the pointer (screen pixels).
            "hover" => {
                scene.hover(num(&a[i + 1]), num(&a[i + 2]), (w, h));
                i += 3;
            }
            // ended: whether the game has ended (EndGame), and with a score screen.
            // stock <shop> <good>: a shop's stock of one good.
            "stock" => {
                if let Some(g) = &scene.game {
                    let (shop, id) = (hnd(&a[i + 1]), w3_game::objects::id_from_str(&a[i + 2]));
                    eprintln!("stock {:?} added {:?}", g.world.shops.stock.get(&(shop, id)), g.world.shops.added.get(&(shop, id)));
                }
                i += 3;
            }
            "ended" => {
                eprintln!("ended {} score {}", scene.ended, scene.final_score.is_some());
                i += 1;
            }
            "lclick" => {
                let consumed = scene.left_click(num(&a[i + 1]), num(&a[i + 2]), (w, h));
                eprintln!("left click consumed: {consumed}");
                i += 3;
            }
            // lclickw, rclickw, hoverw <x> <y>: a left click, a right click, or the
            // pointer at the screen point showing a map point (on the ground there).
            "lclickw" | "rclickw" | "hoverw" => {
                let (x, y) = (num(&a[i + 1]), num(&a[i + 2]));
                let z = scene.game.as_ref().map_or(0.0, |g| g.world.ground_z(x, y));
                // A point past the screen's edges, or behind the console, takes no click
                // (`Scene::command` drops it unsaid): said here, not clicked.
                let shown = scene.project(glam::Vec3::new(x, y, z), (w, h)).filter(|&(sx, sy)| (0.0..w as f32).contains(&sx) && (0.0..h as f32).contains(&sy));
                match shown {
                    Some((sx, sy)) if a[i] != "hoverw" && scene.over_console(sx, sy, (w, h)) => eprintln!("{} {x} {y}: behind the console at ({sx:.0}, {sy:.0})", a[i]),
                    Some((sx, sy)) => {
                        match a[i].as_str() {
                            "lclickw" => eprintln!("left click at ({sx:.0}, {sy:.0}) consumed: {}", scene.left_click(sx, sy, (w, h))),
                            "rclickw" => scene.command(sx, sy, (w, h)),
                            _ => scene.hover(sx, sy, (w, h)),
                        }
                    }
                    None => eprintln!("{} {x} {y}: off the screen", a[i]),
                }
                i += 3;
            }
            // network: plays on as a network game's computer does (World::network).
            "network" => {
                if let Some(g) = scene.game.as_mut() {
                    g.world.network = true;
                }
                i += 1;
            }
            // chatdialog: as in a network game, opens the chat dialog, to look at.
            "chatdialog" => {
                if let Some(g) = scene.game.as_mut() {
                    g.world.network = true;
                }
                scene.open_log();
                i += 1;
            }
            // starts: each player's start location.
            "starts" => {
                if let Some(g) = &scene.game {
                    for p in 0..12 {
                        let pl = &g.world.players[p];
                        if pl.slot_state == 1 {
                            eprintln!("start p{p} team {} at {}", pl.team, pl.start_location);
                        }
                    }
                }
                i += 1;
            }
            // allies: opens the Allies dialog, to look at.
            "allies" => {
                let aspect = w as f32 / h as f32;
                if let (Some(hud), Some(g)) = (scene.hud.as_mut(), scene.game.as_ref()) {
                    hud.alliance = war3::alliance::AllianceDialog::new(&assets.frames, &g.world, aspect);
                }
                i += 1;
            }
            // alliances: each player's alliance flags toward the others, and allied victory.
            "alliances" => {
                if let Some(g) = scene.game.as_ref() {
                    for p in [0usize, 1, 2, 3, 12, 15] {
                        let pl = &g.world.players[p];
                        let flags: Vec<String> = [0usize, 1, 2, 3, 12, 15].into_iter().map(|q| pl.alliances[q].iter().map(|&b| if b { '1' } else { '0' }).collect()).collect();
                        eprintln!("p{p} team {} allied_victory {} toward 0,1,2,3,12,15 {:?}", pl.team, pl.get_state(w3_game::types::player_state::ALLIED_VICTORY), flags);
                    }
                }
                i += 1;
            }
            // netdialog: shows the host's waiting dialog for player 2, to look at.
            "netdialog" => {
                let aspect = w as f32 / h as f32;
                if let Some(hud) = scene.hud.as_mut() {
                    hud.net_dialog = war3::netdialog::NetDialog::suspend(&assets.frames, aspect, &[(1, "Player 2".into(), 1), (2, "Player 3".into(), 2)]);
                }
                i += 1;
            }
            // replaysave <file>: the replay so far.
            "replaysave" => {
                if let Some(r) = scene.game.as_ref().and_then(|g| g.recorder.as_ref()) {
                    std::fs::write(&a[i + 1], r.replay.to_bytes()?)?;
                }
                i += 2;
            }
            // zoom <steps>: Page Up (positive) or Page Down (negative) that many times.
            "zoom" => {
                let n = num(&a[i + 1]) as i32;
                for _ in 0..n.abs() {
                    scene.zoom_step(n > 0);
                }
                i += 2;
            }
            // rotate <0|1|2>: holds Insert (1) or Delete (2), or lets go (0).
            "rotate" => {
                match num(&a[i + 1]) as usize {
                    0 => {
                        scene.rotate_key(1, false);
                        scene.rotate_key(2, false);
                    }
                    s => scene.rotate_key(s, true),
                }
                i += 2;
            }
            "key" => {
                scene.key(a[i + 1].chars().next().unwrap());
                i += 2;
            }
            "click" => {
                scene.command(num(&a[i + 1]), num(&a[i + 2]), (w, h));
                i += 3;
            }
            // mkunit <id> <owner> <dx> <dy>: a unit that far from player 0's start.
            "mkunit" => {
                if let Some(g) = scene.game.as_mut() {
                    let id: [u8; 4] = a[i + 1].as_bytes().try_into().unwrap();
                    let (sx, sy) = g.world.start_of(0);
                    let h = w3_game::natives::units::create_unit(&mut g.world, a[i + 2].parse().unwrap(), id, sx + num(&a[i + 3]), sy + num(&a[i + 4]), 270.0);
                    eprintln!("unit {} = {h}", a[i + 1]);
                }
                scene.sync_units(&device, &queue, &mut assets);
                i += 5;
            }
            // selbuffs: the selection's buffs.
            "selbuffs" => {
                if let Some(g) = scene.game.as_ref() {
                    for &h in &scene.selection {
                        if let Some(u) = g.world.unit(h) {
                            eprintln!("buffs of {h}: {:?}", u.buffs.iter().map(|b| String::from_utf8_lossy(&b.id).to_string()).collect::<Vec<_>>());
                        }
                    }
                }
                i += 1;
            }
            // mkitem <id> <dx> <dy>: an item on the ground that far from player 0's start.
            "mkitem" => {
                if let Some(g) = scene.game.as_mut() {
                    let id: [u8; 4] = a[i + 1].as_bytes().try_into().unwrap();
                    let (sx, sy) = g.world.start_of(0);
                    w3_game::natives::objects::create_item(&mut g.world, id, sx + num(&a[i + 2]), sy + num(&a[i + 3]));
                }
                scene.sync_items(&device, &queue, &mut assets);
                i += 4;
            }
            "camera" => {
                if let Some(g) = scene.game.as_mut() {
                    g.world.camera.pan_to(num(&a[i + 1]), num(&a[i + 2]), 0.0);
                }
                scene.sync_camera();
                i += 3;
            }
            // camstart <dx> <dy>: centers the camera near player 0's start.
            "camstart" => {
                if let Some(g) = scene.game.as_ref() {
                    let (sx, sy) = g.world.start_of(0);
                    let (dx, dy) = (num(&a[i + 1]), num(&a[i + 2]));
                    if let Some(g) = scene.game.as_mut() {
                        g.world.camera.pan_to(sx + dx, sy + dy, 0.0);
                    }
                    scene.sync_camera();
                }
                i += 3;
            }
            // sum: the game's checksum now (its keepalive's), for comparing builds.
            "sum" => {
                if let Some(g) = scene.game.as_mut() {
                    println!("sum {:08x} at {:.2}", g.world.keepalive(), g.world.time);
                }
                i += 1;
            }
            "wait" => {
                let mut t = num(&a[i + 1]);
                while t > 0.0 {
                    scene.update(0.02);
                    scene.sync_units(&device, &queue, &mut assets);
                    scene.sync_destructables(&device, &queue, &mut assets);
                    scene.sync_items(&device, &queue, &mut assets);
                    t -= 0.02;
                }
                i += 2;
            }
            // shot <path>: the frame now, rendered a few times first so its particles
            // and blends settle.
            "shot" => {
                for _ in 0..3 {
                    let mut enc = device.create_command_encoder(&Default::default());
                    scene.render(&device, &queue, &mut enc, &cv, &dv, (w, h), &mut assets);
                    queue.submit([enc.finish()]);
                }
                save_frame(&device, &queue, &mut scene, &mut assets, &color, &cv, &dv, (w, h), &a[i + 1])?;
                i += 2;
            }
            "card" => {
                for b in scene.card_now(&assets.frames) {
                    eprintln!("card {:?} ({},{}) enabled {} {} {}", b.action, b.x, b.y, b.enabled, b.tip, b.requires.replace('\n', " "));
                }
                i += 1;
            }
            "all" => {
                if let Some(g) = &scene.game {
                    let w = &g.world;
                    for &h in &w.unit_order {
                        if let Some(u) = w.unit(h).filter(|u| u.owner == w.local_player) {
                            let v = scene.units.get(&h).map(|v| (v.inst.sequence, v.inst.frame as i32, v.inst.visible, v.inst.tint));
                            eprintln!("{h:#x} {} at ({:.0},{:.0}) {:?} anim {} hidden {} path {:?} next {:?} n {} facing {:.0} view {:?}", String::from_utf8_lossy(&u.type_id), u.x, u.y, u.action, u.anim, u.hidden, u.path.last(), u.path.first(), u.path.len(), u.facing, v);
                        }
                    }
                }
                i += 1;
            }
            "loadreq" => {
                eprintln!("load requested: {:?}", scene.load_requested);
                i += 1;
            }
            // save <out.w3z>: as the game's Save writes it.
            "save" | "savefiles" => {
                std::fs::write(&a[i + 1], scene.save_files()?)?;
                i += 2;
            }
            "pgold" => {
                if let Some(g) = &scene.game {
                    let w = &g.world;
                    for (pi, p) in w.players.iter().enumerate().take(12) {
                        let st = |k: i32| p.state.get(&k).copied().unwrap_or(0);
                        let cnt = |id: &[u8; 4]| w.unit_order.iter().filter_map(|&h| w.unit(h)).filter(|u| u.owner as usize == pi && !u.dead && &u.type_id == id).count();
                        let g0 = st(w3_game::types::player_state::RESOURCE_GOLD);
                        if g0 == 0 && cnt(b"uaco") == 0 && cnt(b"ugol") == 0 { continue; }
                        eprintln!("pgold t {:.0} p{pi} gold {} lumber {} ugol {} uaco {} unpl {}", w.time, g0, st(w3_game::types::player_state::RESOURCE_LUMBER), cnt(b"ugol"), cnt(b"uaco"), cnt(b"unpl") + cnt(b"unp1") + cnt(b"unp2"));
                    }
                }
                i += 1;
            }
            // setres <player> <gold> <lumber>: debug, sets a player's gold and lumber.
            "setres" => {
                if let Some(g) = scene.game.as_mut() {
                    let p = &mut g.world.players[num(&a[i + 1]) as usize];
                    p.state.insert(w3_game::types::player_state::RESOURCE_GOLD, num(&a[i + 2]) as i32);
                    p.state.insert(w3_game::types::player_state::RESOURCE_LUMBER, num(&a[i + 3]) as i32);
                }
                i += 4;
            }
            "res" => {
                if let Some(g) = &scene.game {
                    let p = &g.world.players[g.world.local_player as usize];
                    let st = |k: i32| p.state.get(&k).copied().unwrap_or(0);
                    eprintln!("t {:.1} gold {} lumber {} food {}/{} tokens {}", g.world.time, st(w3_game::types::player_state::RESOURCE_GOLD), st(w3_game::types::player_state::RESOURCE_LUMBER), st(w3_game::types::player_state::RESOURCE_FOOD_USED), st(w3_game::types::player_state::RESOURCE_FOOD_CAP), st(w3_game::types::player_state::RESOURCE_HERO_TOKENS));
                }
                i += 1;
            }
            // "timerlog": each agent timer start the port counted, with its kind (W3_TIMERLOG).
            "timerlog" => {
                if let Some(g) = &scene.game {
                    for (n, k, c) in g.world.tags.timer_log.iter().flatten() {
                        if *k == "prop" {
                            eprintln!("prop {n} {}", String::from_utf8_lossy(&c.to_be_bytes()));
                        } else {
                            eprintln!("timer {n} {k} {:.6}", f32::from_bits(*c));
                        }
                    }
                }
                i += 1;
            }
            // "unitorder": each unit as made, its type, owner, and object's slot and birth.
            "unitorder" => {
                if let Some(g) = &scene.game {
                    let wd = &g.world;
                    for &h in &wd.unit_order {
                        if let Some(u) = wd.unit(h) {
                            eprintln!("unit {} {} owner {} slot {:?}", h, w3_game::objects::id_str(u.type_id), u.owner, u.extra.object_slots[0].first());
                        }
                    }
                }
                i += 1;
            }
            // captains: each computer's captains (units by type and action, goal, target,
            // retreating) and its harvest requests.
            "captains" => {
                if let Some(g) = &scene.game {
                    let wd = &g.world;
                    for (p, st) in &wd.ai {
                        for (name, c) in [("attack", &st.attack), ("defense", &st.defense)] {
                            let us: Vec<String> = c.units.iter().filter_map(|&h| wd.unit(h)).map(|u| format!("{}:{}", w3_game::objects::id_str(u.type_id), format!("{:?}", u.action).split(|ch: char| !ch.is_alphanumeric()).next().unwrap_or(""))).collect();
                            eprintln!("captain p{p} {name} goal {:?} home {:?} target {} retreating {} units {us:?}", c.goal, c.home, c.target, c.retreating);
                        }
                        eprintln!("harvest p{p} {:?}", st.harvest);
                    }
                }
                i += 1;
            }
            // heroes: each hero's level, attributes, life, mana, and inventory.
            "heroes" => {
                if let Some(g) = &scene.game {
                    let wd = &g.world;
                    for &h in &wd.unit_order {
                        let Some(u) = wd.unit(h).filter(|u| u.is_hero) else { continue };
                        let inv: Vec<String> = u.inventory.iter().map(|&i| wd.item(i).map_or("-".into(), |it| w3_game::objects::id_str(it.type_id).to_string())).collect();
                        eprintln!("hero {} {} owner {} level {} xp {} attrs {:?} bonus {:?} life {}/{} mana {}/{} inv {inv:?}", h, w3_game::objects::id_str(u.type_id), u.owner, u.level, u.hero_xp, [u.str_, u.agi, u.int], u.item_bonus, u.life, u.max_life, u.mana, u.max_mana);
                    }
                }
                i += 1;
            }
            // runs: each worker's gold run: its slot, kind, phase, and its order's objects
            // (slot, birth, live kind or "-").
            "runs" => {
                if let Some(g) = &scene.game {
                    let wd = &g.world;
                    for &h in &wd.unit_order {
                        let Some(u) = wd.unit(h) else { continue };
                        let Some(r) = u.extra.gold_run.as_ref() else { continue };
                        let objs: Vec<String> = r.order.iter().map(|s| wd.tags.live.get(s).map_or(format!("{s}:-"), |(c, b)| format!("{s}/{b}:{}", String::from_utf8_lossy(c)))).collect();
                        eprintln!("run {:?} {:?} {:?} order {} {:?}", u.extra.object_slots[0].first(), r.kind, r.phase, objs.len(), objs);
                        let f = f32::from_bits;
                        eprintln!("  at ({:.4}, {:.4}) bonus {} travel {} before {} factor {} timer {:?} mover {:?} coarse {:?} path {:?}", u.x, u.y, f(r.bonus), f(r.travel), f(r.bonus_before), f(r.factor), r.timer_due.map(f), u.extra.mover.as_ref().map(|m| (f(m.x), f(m.y), f(m.vx), f(m.vy), f(m.heading))), u.extra.coarse.as_ref().map(|c| (c.points.clone(), c.index)), u.path);
                    }
                }
                i += 1;
            }
            // walks: each walker's order objects (slot, birth, kind), mover, coarse way,
            // and local path.
            "walks" => {
                if let Some(g) = &scene.game {
                    let wd = &g.world;
                    let f = f32::from_bits;
                    for &h in &wd.unit_order {
                        let Some(u) = wd.unit(h) else { continue };
                        let Some(m) = u.extra.mover.as_ref() else { continue };
                        let objs: Vec<String> = u.extra.order_tags.iter().map(|s| wd.tags.live.get(s).map_or(format!("{s}:-"), |(c, b)| format!("{s}/{b}:{}", String::from_utf8_lossy(c)))).collect();
                        eprintln!("walk {:?} {:?} order {:?} objs {} {:?}", u.extra.object_slots[0].first(), u.action, (u.order.id, u.order.target_x, u.order.target_y), objs.len(), objs);
                        eprintln!("  mover ({}, {}) v ({}, {}) heading {} coarse {:?} path {:?}", f(m.x), f(m.y), f(m.vx), f(m.vy), f(m.heading), u.extra.coarse.as_ref().map(|c| (c.points.clone(), c.index)), u.path);
                    }
                }
                i += 1;
            }
            "dump" => {
                if let Some(g) = &scene.game {
                    for &h in &scene.selection {
                        if let Some(u) = g.world.unit(h) {
                            eprintln!("{h:#x} at ({:.0},{:.0}) {:?} gold {} lumber {} anim {} path {:?}", u.x, u.y, u.action, u.carry_gold, u.carry_lumber, u.anim, u.path.len());
                        }
                    }
                }
                i += 1;
            }
            "pick" => {
                let (x, y) = (num(&a[i + 1]), num(&a[i + 2]));
                if let Some(g) = &scene.game {
                    let wd = &g.world;
                    eprintln!("{} destructables", wd.destructable_order.len());
                    if let Some((gx, gy)) = scene.ground_at(x, y, (w, h)) {
                        let mut best = (f32::MAX, 0u32);
                        for &d in &wd.destructable_order {
                            if let Some(w3_game::types::Obj::Destructable(dd)) = wd.handles.get(d) {
                                let dist = (dd.x - gx).hypot(dd.y - gy);
                                if dist < best.0 { best = (dist, d); }
                            }
                        }
                        if let Some(w3_game::types::Obj::Destructable(dd)) = wd.handles.get(best.1) {
                            let o = wd.objects.destructables.get(dd.type_id).unwrap();
                            eprintln!("nearest dest {:.0} away at ({:.0},{:.0},{:.0}) life {} vis {} sel {} occH {}", best.0, dd.x, dd.y, dd.z, dd.life, dd.visible, o.str("selSize"), o.str("occH"));
                        }
                    }
                }
                eprintln!("unit {:?} dest {:?} ground {:?}", scene.pick_unit(x, y, (w, h)), scene.pick_destructable(x, y, (w, h)), scene.ground_at(x, y, (w, h)));
                i += 3;
            }
            "players" => {
                if let Some(g) = &scene.game {
                    let w = &g.world;
                    for p in 0..16u8 {
                        let n = w.unit_order.iter().filter(|&&h| w.unit(h).is_some_and(|u| u.owner == p && !u.dead)).count();
                        if p >= 2 && n == 0 {
                            continue;
                        }
                        let mut types: std::collections::BTreeMap<String, i32> = Default::default();
                        for &h in &w.unit_order {
                            if let Some(u) = w.unit(h) { if u.owner == p && !u.dead { *types.entry(w3_game::objects::id_str(u.type_id)).or_default() += 1; } }
                        }
                        eprintln!("p{p} gold {} lumber {} food {}/{} units {n} {:?}", w.players[p as usize].get_state(1), w.players[p as usize].get_state(2), w.players[p as usize].get_state(5), w.players[p as usize].get_state(4), types);
                    }
                }
                i += 1;
            }
            // spawn <type> <player> <dx> <dy>: creates a unit near player 0's start.
            "spawn" => {
                if let Some(g) = scene.game.as_mut() {
                    let (sx, sy) = g.world.start_of(0);
                    let id = w3_game::objects::id_from_str(&a[i + 1]);
                    let hd = w3_game::natives::units::create_unit(&mut g.world, num(&a[i + 2]) as u8, id, sx + num(&a[i + 3]), sy + num(&a[i + 4]), 270.0);
                    eprintln!("spawned {} = {hd}", a[i + 1]);
                }
                i += 5;
            }
            // spawnat <type> <owner> <x> <y>: creates a unit at a map point.
            "spawnat" => {
                if let Some(g) = scene.game.as_mut() {
                    let id = w3_game::objects::id_from_str(&a[i + 1]);
                    let hd = w3_game::natives::units::create_unit(&mut g.world, num(&a[i + 2]) as u8, id, num(&a[i + 3]), num(&a[i + 4]), 270.0);
                    eprintln!("spawned {} = {hd}", a[i + 1]);
                }
                i += 5;
            }
            // destat <type> <x> <y>: creates a destructable at a map point (CreateDestructable).
            "destat" => {
                if let Some(g) = scene.game.as_mut() {
                    let id = w3_game::objects::id_from_str(&a[i + 1]);
                    let hd = w3_game::natives::objects::create_destructable(&mut g.world, id, num(&a[i + 2]), num(&a[i + 3]), None, 270.0, 1.0, 0, false);
                    eprintln!("created {} = {hd}", a[i + 1]);
                }
                i += 4;
            }
            // tags: the engine's own text tags now (gold, bounty, miss).
            "tags" => {
                if let Some(g) = scene.game.as_ref() {
                    let texts: Vec<&str> = g.world.local_text_tags.iter().map(|t| t.text.as_str()).collect();
                    eprintln!("tags {:?}", texts);
                }
                i += 1;
            }
            // give <unit> <item type>: creates an item in the unit's inventory.
            "give" => {
                if let Some(g) = scene.game.as_mut() {
                    let u = hnd(&a[i + 1]);
                    let id = w3_game::objects::id_from_str(&a[i + 2]);
                    let it = w3_game::natives::objects::create_item(&mut g.world, id, 0.0, 0.0);
                    let ok = g.world.give_item(&mut g.vm, u, it, None);
                    eprintln!("gave {} = {it}: {ok}", a[i + 2]);
                }
                i += 3;
            }
            // useslot <n>: uses the selected unit's item in a slot (as a click on it), saying
            // what it is used on.
            "useslot" => {
                if let (Some(&u), Some(g)) = (scene.selection.first(), scene.game.as_ref()) {
                    eprintln!("slot {} targeting {:?}", a[i + 1], g.world.item_targeting(u, num(&a[i + 1]) as usize));
                }
                scene.use_inventory_slot(num(&a[i + 1]) as usize);
                i += 2;
            }
            // books <unit>: prints the unit's spell books and their spells.
            "books" => {
                if let Some(g) = scene.game.as_ref() {
                    if let Some(u) = g.world.unit(hnd(&a[i + 1])) {
                        for (b, s) in &u.extra.books {
                            eprintln!("book {} spells {:?}", w3_game::objects::id_str(*b), s.iter().map(|x| w3_game::objects::id_str(*x)).collect::<Vec<_>>());
                        }
                    }
                }
                i += 2;
            }
            // tree <dx> <dy>: prints the standing tree nearest a point (relative to the
            // start) and where it is.
            "tree" => {
                if let Some(g) = scene.game.as_ref() {
                    let (sx, sy) = g.world.start_of(0);
                    let (px, py) = (sx + num(&a[i + 1]), sy + num(&a[i + 2]));
                    let best = g.world.handles.iter().filter_map(|(h, o)| match o {
                        w3_game::types::Obj::Destructable(d) if d.life > 0.0 && g.world.objects.destructables.get(d.type_id).is_some_and(|o| o.str("category").eq_ignore_ascii_case("D")) => Some((h, d.x, d.y)),
                        _ => None,
                    }).min_by(|p, q| (p.1 - px).hypot(p.2 - py).total_cmp(&(q.1 - px).hypot(q.2 - py)));
                    if let Some((h, x, y)) = best {
                        eprintln!("tree {h} at {} {}", x - sx, y - sy);
                    }
                }
                i += 3;
            }
            // hero <handle> <xp> <ability>: grants experience and learns an ability.
            "hero" => {
                if let Some(g) = scene.game.as_mut() {
                    let h = hnd(&a[i + 1]);
                    g.world.add_hero_xp(h, num(&a[i + 2]) as i32);
                    let ok = g.world.learn_skill(h, w3_game::objects::id_from_str(&a[i + 3]));
                    let u = g.world.unit(h).unwrap();
                    eprintln!("hero level {} xp {} str {} agi {} int {} life {}/{} mana {}/{} learned {ok} skill points {}", u.level, u.hero_xp, u.str_, u.agi, u.int, u.life, u.max_life, u.mana, u.max_mana, u.skill_points);
                }
                i += 4;
            }
            // orderpt <unit> <order> <dx> <dy>: an order at a point near player 0's start.
            "orderpt" => {
                if let Some(g) = scene.game.as_mut() {
                    let (sx, sy) = g.world.start_of(0);
                    let id = w3_game::natives::basic::order_id(&a[i + 2]);
                    g.world.order_unit(hnd(&a[i + 1]), id, sx + num(&a[i + 3]), sy + num(&a[i + 4]), 0);
                }
                i += 5;
            }
            // orderw <unit> <order> <x> <y>: the local player's order at a world point, the
            // unit selected alone (as the interface gives it).
            "orderw" => {
                if let Some(g) = scene.game.as_mut() {
                    let order = w3_game::natives::basic::order_id(&a[i + 2]);
                    g.world.order_error = None;
                    let player = g.world.local_player;
                    g.apply(w3_game::replay::Command::Select { player, units: vec![hnd(&a[i + 1])] });
                    let r = g.apply(w3_game::replay::Command::SelectionOrder { player, order, at: Some((num(&a[i + 3]), num(&a[i + 4]))), target: 0, queue: false, formation: std::env::var_os("W3FORMATION").is_some() });
                    eprintln!("orderw {} {} {} {}: {r:?}{}", a[i + 1], a[i + 2], a[i + 3], a[i + 4], g.world.order_error.take().map(|e| format!(" refused: {e}")).unwrap_or_default());
                }
                i += 5;
            }
            // orderu <unit> <order> <x> <y>: a script's order at a world point
            // (IssuePointOrder).
            "orderu" => {
                if let Some(g) = scene.game.as_mut() {
                    let id = w3_game::natives::basic::order_id(&a[i + 2]);
                    g.world.order_error = None;
                    g.world.order_unit(hnd(&a[i + 1]), id, num(&a[i + 3]), num(&a[i + 4]), 0);
                    if let Some(e) = g.world.order_error.take() {
                        eprintln!("order refused: {e}");
                    }
                }
                i += 5;
            }
            // chat <text>: the local player's chat line to all (cheats among them).
            "chat" => {
                if let Some(g) = scene.game.as_mut() {
                    let player = g.world.local_player;
                    g.apply(w3_game::replay::Command::Chat { player, text: a[i + 1].clone(), to: 0 });
                }
                i += 2;
            }
            // chat <text>: the local player's chat line (a cheat when it is one).
            "chat" => {
                if let Some(g) = scene.game.as_mut() {
                    let player = g.world.local_player;
                    g.apply(w3_game::replay::Command::Chat { player, text: a[i + 1].clone(), to: 0 });
                }
                i += 2;
            }
            // pathcells <x0> <y0> <x1> <y1>: the pathing cells there, north on top ('.'
            // walkable on foot, '#' not).
            "pathcells" => {
                if let Some(p) = scene.game.as_ref().and_then(|g| g.world.pathing.as_ref()) {
                    let (a0, b0) = p.cell_of(num(&a[i + 1]), num(&a[i + 2]));
                    let (a1, b1) = p.cell_of(num(&a[i + 3]), num(&a[i + 4]));
                    for cy in (b0..=b1).rev() {
                        let row: String = (a0..=a1).map(|cx| if p.passable((cx, cy), w3_game::pathing::Move::Foot) { '.' } else { '#' }).collect();
                        eprintln!("cells {:6.0} {row}", p.center((a0, cy)).1);
                    }
                }
                i += 5;
            }
            // loadmap <map>: a new game on another map in the same process, as the game
            // starts one after another (same textures and models held).
            "loadmap" => {
                scene = Scene::load(&device, &queue, format, &data, &mut assets, Path::new(&a[i + 1]), w as f32 / h as f32, lobby.as_deref(), None, None)?;
                scene.sync_units(&device, &queue, &mut assets);
                scene.sync_destructables(&device, &queue, &mut assets);
                scene.sync_items(&device, &queue, &mut assets);
                i += 2;
            }
            // upath <unit>: a unit's place, action, coarse way, and local path.
            "upath" => {
                if let Some(u) = scene.game.as_ref().and_then(|g| g.world.unit(hnd(&a[i + 1]))) {
                    eprintln!("upath {} at {:.1} {:.1} {:?} coarse {:?} path {:?}", a[i + 1], u.x, u.y, u.action, u.extra.coarse.as_ref().map(|c| (c.points.clone(), c.index)), u.path);
                }
                i += 2;
            }
            // order <unit> <order> <target>: issues an order at a unit.
            "order" => {
                if let Some(g) = scene.game.as_mut() {
                    let id = w3_game::natives::basic::order_id(&a[i + 2]);
                    g.world.order_error = None;
                    g.world.order_unit(hnd(&a[i + 1]), id, 0.0, 0.0, hnd(&a[i + 3]));
                    if let Some(e) = g.world.order_error.take() {
                        eprintln!("order refused: {e}");
                    }
                }
                i += 4;
            }
            "unit" => {
                if let Some(g) = scene.game.as_ref() {
                    if let Some(u) = g.world.unit(hnd(&a[i + 1])) {
                        eprintln!("unit {} life {}/{} mana {} action {:?} buffs {:?}{}", w3_game::objects::id_str(u.type_id), u.life, u.max_life, u.mana, u.action, u.buffs.iter().map(|b| (w3_game::objects::id_str(b.id), b.remaining, b.stun)).collect::<Vec<_>>(), if u.extra.corpses.is_empty() { String::new() } else { format!(" corpses {}", u.extra.corpses.len()) } + if u.extra.sleeping { " asleep" } else { "" });
                        eprintln!("  at {:.0} {:.0} casting {:?} channel {:?} path {} cooldown {:.2} swing {:?} t {:.2}", u.x, u.y, u.casting, u.channel.as_ref().map(|c| (c.elapsed, c.duration, c.next)), u.path.len(), u.cooldown, u.swing.as_ref().map(|s| (s.elapsed, s.done)), g.world.time);
                    }
                }
                i += 2;
            }
            // udebug <unit>: every field of a unit.
            "udebug" => {
                if let Some(u) = scene.game.as_ref().and_then(|g| g.world.unit(hnd(&a[i + 1]))) {
                    eprintln!("udebug {u:?}");
                }
                i += 2;
            }
            "mine" => {
                if let Some(g) = &scene.game {
                    let w = &g.world;
                    let m = hnd(&a[i + 1]);
                    if let Some(u) = w.unit(m) { eprintln!("mine at {:.0},{:.0} inside {} gold {}", u.x, u.y, u.inside, u.resource); }
                    for &h in &w.unit_order {
                        if let Some(u) = w.unit(h) { if matches!(u.action, w3_game::types::Action::Harvest{target} if target == m || m == 0) || u.carry_gold > 0 || u.carry_lumber > 0 { eprintln!("  t={:.1} {h} at {:.0},{:.0} {:?} inside {} path {} lumber {} anim {} facing {:.0} slot {:?}", w.time, u.x, u.y, u.action, u.inside, u.path.len(), u.carry_lumber, u.anim, u.facing, u.extra.mine_slot); } }
                    }
                }
                i += 2;
            }
            // neutrals: prints the neutral players' structures.
            "neutrals" => {
                if let Some(g) = &scene.game {
                    for &h in &g.world.unit_order {
                        if let Some(u) = g.world.unit(h).filter(|u| u.is_building && u.owner >= 12) {
                            eprintln!("  {h} {} owner {} at {:.0},{:.0} hidden {}", w3_game::objects::id_str(u.type_id), u.owner, u.x, u.y, u.hidden);
                        }
                    }
                }
                i += 1;
            }
            // around <x> <y> <radius>: the units there, with owner, life, and action.
            "around" => {
                if let Some(g) = &scene.game {
                    let (x, y, r) = (num(&a[i + 1]), num(&a[i + 2]), num(&a[i + 3]));
                    for &h in &g.world.unit_order {
                        if let Some(u) = g.world.unit(h).filter(|u| !u.dead && (u.x - x).hypot(u.y - y) <= r) {
                            eprintln!("around {h} p{} {} at {:.0},{:.0} life {:.0} mana {:.1}/{:.0} autocast {:?} {:?}", u.owner, w3_game::objects::id_str(u.type_id), u.x, u.y, u.life, u.mana, u.max_mana, u.autocast.iter().map(|a| w3_game::objects::id_str(*a)).collect::<Vec<_>>(), u.action);
                        }
                    }
                }
                i += 4;
            }
            "structs" => {
                if let Some(g) = &scene.game {
                    let w = &g.world;
                    for (h, o) in w.handles.iter() {
                        if let w3_game::types::Obj::Unit(u) = o {
                            if u.owner == 1 && u.is_building { eprintln!("  {h} {} at {:.0},{:.0} constructing {:?} dead {} in order {}", w3_game::objects::id_str(u.type_id), u.x, u.y, u.constructing, u.dead, w.unit_order.contains(&h)); }
                        }
                    }
                }
                i += 1;
            }
            "error" => {
                scene.error(&a[i + 1]);
                i += 2;
            }
            "msg" => {
                if let Some(h) = scene.hud.as_mut() { h.unit_message(&a[i + 1], 0.0, 0.0, -1.0); }
                i += 2;
            }
            // item <type> <dx> <dy>: creates an item near player 0's start.
            "item" => {
                if let Some(g) = scene.game.as_mut() {
                    let (sx, sy) = g.world.start_of(0);
                    let id = w3_game::objects::id_from_str(&a[i + 1]);
                    let h = w3_game::natives::objects::create_item(&mut g.world, id, sx + num(&a[i + 2]), sy + num(&a[i + 3]));
                    eprintln!("item {} = {h}", a[i + 1]);
                }
                i += 4;
            }
            "buy" => {
                if let Some(g) = scene.game.as_mut() {
                    let r = g.buy_item(0, hnd(&a[i + 1]), w3_game::objects::id_from_str(&a[i + 2]));
                    let (shop, id) = (hnd(&a[i + 1]), w3_game::objects::id_from_str(&a[i + 2]));
                    eprintln!("buy: {r:?} gold {} stock {:?}", g.world.players[0].get_state(1), g.world.shops.stock.get(&(shop, id)));
                }
                i += 3;
            }
            // hire <shop> <unit type>: hires a unit for player 0.
            "hire" => {
                if let Some(g) = scene.game.as_mut() {
                    let r = g.hire_unit(0, hnd(&a[i + 1]), w3_game::objects::id_from_str(&a[i + 2]));
                    eprintln!("hire: {r:?} gold {} lumber {}", g.world.players[0].get_state(1), g.world.players[0].get_state(2));
                }
                i += 3;
            }
            // shop <h>: the local player's shopper there, and each good's stock and cost.
            "shop" => {
                if let Some(g) = scene.game.as_ref() {
                    let w = &g.world;
                    let h = hnd(&a[i + 1]);
                    let p = w.local_player;
                    eprintln!("shopper {:?} gold {} lumber {}", w.shopper(p, h), w.players[p as usize].get_state(1), w.players[p as usize].get_state(2));
                    let (items, units) = w.shop_goods(h);
                    for id in items.into_iter().chain(units) {
                        let cost = w.objects.units.get(id).map(|o| (o.int("goldcost"), o.int("lumbercost"))).or_else(|| w.objects.items.get(id).map(|o| (o.int("goldcost"), o.int("lumbercost"))));
                        eprintln!("good {} stock {} cost {:?}", w3_game::objects::id_str(id), w.stock_count(h, id), cost);
                    }
                }
                i += 2;
            }
            // items: the ground items, where they are and where they show on screen.
            "items" => {
                if let Some(g) = scene.game.as_ref() {
                    for (&h, inst) in &scene.items {
                        let Some(it) = g.world.item(h) else { continue };
                        let p = inst.transform.w_axis.truncate();
                        eprintln!("item {h} {} at ({:.0}, {:.0}) visible {} screen {:?}", w3_game::objects::id_str(it.type_id), it.x, it.y, inst.visible, scene.project(p, (w, h)));
                    }
                }
                i += 1;
            }
            // menubutton <name>: presses a game menu button.
            "menubutton" => {
                scene.update_menu(&assets.frames, w as f32 / h as f32);
                scene.menu_button(&a[i + 1]);
                scene.update_menu(&assets.frames, w as f32 / h as f32);
                i += 2;
            }
            "menu" => {
                scene.open_menu((w as u32, h as u32));
                i += 1;
            }
            // type <text>: keys typed one by one; "\n" in it is Enter.
            "type" => {
                for c in a[i + 1].replace("\\n", "\n").chars() {
                    scene.key(c);
                    scene.update_menu(&assets.frames, w as f32 / h as f32);
                }
                i += 2;
            }
            // actions: the units' current actions, counted by type and kind.
            "actions" => {
                if let Some(g) = scene.game.as_ref() {
                    let mut n: std::collections::BTreeMap<String, u32> = Default::default();
                    for &h in &g.world.unit_order {
                        if let Some(u) = g.world.unit(h).filter(|u| !u.dead) {
                            let k = format!("{:?}", u.action);
                            let k = format!("{}:{}", w3_game::objects::id_str(u.type_id), k.split(|c: char| !c.is_alphanumeric()).next().unwrap_or(""));
                            *n.entry(k).or_default() += 1;
                        }
                    }
                    eprintln!("actions {n:?}");
                }
                i += 1;
            }
            // techs: each player's upgrades researched.
            "techs" => {
                if let Some(g) = scene.game.as_ref() {
                    for p in &g.world.players {
                        let mut t: Vec<String> = p.tech_researched.iter().filter(|(id, _)| g.world.objects.upgrades.get(**id).is_some()).map(|(id, l)| format!("{}:{l}", w3_game::objects::id_str(*id))).collect();
                        t.sort();
                        if !t.is_empty() {
                            eprintln!("techs p{} {}", p.id, t.join(" "));
                        }
                    }
                }
                i += 1;
            }
            // tech <upgrade> <level>: gives player 0 research.
            "tech" => {
                if let Some(g) = scene.game.as_mut() {
                    g.world.players[0].tech_researched.insert(w3_game::objects::id_from_str(&a[i + 1]), num(&a[i + 2]) as i32);
                    g.world.research_changed(0);
                }
                i += 3;
            }
            "bonus" => {
                if let Some(g) = scene.game.as_ref() {
                    if let Some(u) = g.world.unit(hnd(&a[i + 1])) {
                        eprintln!("{} life {}/{} bonus {:?}", w3_game::objects::id_str(u.type_id), u.life, u.max_life, g.world.upgrade_bonus(u.owner, u.type_id));
                    }
                }
                i += 2;
            }
            // pickhero: player 0 selects the first hero of player 13 (a hero choice).
            "pickhero" => {
                if let Some(g) = scene.game.as_mut() {
                    let h = g.world.unit_order.iter().copied().find(|&h| g.world.unit(h).is_some_and(|u| u.owner as u32 == hnd(&a[i + 1]) && u.is_hero == (a[i + 2] == "1") && !u.dead));
                    eprintln!("pickhero {h:?} {:?}", h.and_then(|h| g.world.unit(h)).map(|u| u.owner));
                    if let Some(h) = h { g.set_selection(0, &[h]); }
                }
                i += 3;
            }
            // typed <type>: every living unit of a type: place, action, animation shown.
            "typed" => {
                if let Some(g) = &scene.game {
                    let id = w3_game::objects::id_from_str(&a[i + 1]);
                    for &h in &g.world.unit_order {
                        if let Some(u) = g.world.unit(h).filter(|u| !u.dead && u.type_id == id) {
                            let v = scene.units.get(&h).map(|v| v.inst.sequence);
                            eprintln!("typed t={:.2} {h} at ({:.1},{:.1}) {:?} anim {} seq {:?} order {:?} path {:?} speed {}", g.world.time, u.x, u.y, u.action, u.anim, v, (u.order.id, u.order.target_x, u.order.target_y), u.path, u.move_speed);
                        }
                    }
                }
                i += 2;
            }
            "selecth" => {
                scene.selection = vec![hnd(&a[i + 1])];
                i += 2;
            }
            // useitemon <unit> <slot> <target>: uses an item on a unit.
            "useitemon" => {
                if let Some(g) = scene.game.as_mut() {
                    let t = hnd(&a[i + 3]);
                    let (x, y) = g.world.widget_pos(t).unwrap_or((0.0, 0.0));
                    let ok = g.use_item_at(hnd(&a[i + 1]), num(&a[i + 2]) as usize, t, x, y);
                    eprintln!("used: {ok}");
                }
                i += 4;
            }
            "useitem" => {
                if let Some(g) = scene.game.as_mut() {
                    let ok = g.use_item(hnd(&a[i + 1]), num(&a[i + 2]) as usize);
                    eprintln!("used: {ok}");
                }
                i += 3;
            }
            // additem <unit> <item>: puts an item in a unit's inventory.
            "additem" => {
                if let Some(g) = scene.game.as_mut() {
                    let (u, it) = (hnd(&a[i + 1]), hnd(&a[i + 2]));
                    let w3_game::Game { world, vm, .. } = g;
                    world.give_item(vm, u, it, None);
                }
                i += 3;
            }
            // giveitem <unit> <slot> <target>: hands an item to a unit (or sells it to a shop).
            "giveitem" => {
                if let Some(g) = scene.game.as_mut() {
                    g.apply(w3_game::replay::Command::GiveItemTo { unit: hnd(&a[i + 1]), slot: num(&a[i + 2]) as usize, target: hnd(&a[i + 3]) });
                }
                i += 4;
            }
            "inv" => {
                if let Some(g) = scene.game.as_ref() {
                    if let Some(u) = g.world.unit(hnd(&a[i + 1])) {
                        let inv: Vec<String> = u.inventory.iter().map(|&it| g.world.item(it).map(|i| format!("{}x{}", w3_game::objects::id_str(i.type_id), i.charges)).unwrap_or("-".into())).collect();
                        eprintln!("inventory {:?} life {}/{} armor+{} dmg+{}", inv, u.life, u.max_life, u.item_bonus.armor, u.item_bonus.damage);
                    }
                }
                i += 2;
            }
            // killall <player>: kills every unit of a player.
            "killall" => {
                if let Some(g) = scene.game.as_mut() {
                    let p = num(&a[i + 1]) as u8;
                    let hs: Vec<u32> = g.world.unit_order.iter().copied().filter(|&h| g.world.unit(h).is_some_and(|u| u.owner == p && !u.dead)).collect();
                    for h in hs {
                        g.kill(h);
                    }
                }
                i += 2;
            }
            // dnear <x> <y> <r>: the destructables within r of a point.
            "dnear" => {
                let (x, y, r) = (num(&a[i + 1]), num(&a[i + 2]), num(&a[i + 3]));
                if let Some(g) = &scene.game {
                    for (_, o) in g.world.handles.iter() {
                        if let w3_game::types::Obj::Destructable(d) = o {
                            if (d.x - x).hypot(d.y - y) <= r {
                                eprintln!("  dest {} ({:.0},{:.0}) life {:.0} scale {:.2}", w3_game::objects::id_str(d.type_id), d.x, d.y, d.life, d.scale);
                            }
                        }
                    }
                }
                i += 4;
            }
            // near <x> <y> <r>: the living units within r of a point.
            "near" => {
                let (x, y, r) = (num(&a[i + 1]), num(&a[i + 2]), num(&a[i + 3]));
                if let Some(g) = &scene.game {
                    let w = &g.world;
                    eprintln!("near t={:.1}", w.time);
                    for &h in &w.unit_order {
                        if let Some(u) = w.unit(h).filter(|u| !u.dead && (u.x - x).hypot(u.y - y) <= r) {
                            let target = match u.action { w3_game::types::Action::Attack { target } => w.unit(target).map_or(String::new(), |t| w3_game::objects::id_str(t.type_id)), _ => String::new() };
                            eprintln!("  p{} {} ({:.0},{:.0}) life {:.0} {:?} {} order {} sleep {} anim {:?} building {} constructing {:?}", u.owner, w3_game::objects::id_str(u.type_id), u.x, u.y, u.life, u.action, target, w3_game::natives::basic::order_name(u.order.id).unwrap_or(""), u.extra.sleeping, u.anim, u.is_building, u.constructing);
                        }
                    }
                }
                i += 4;
            }
            // aidump [player]: a computer player's units, resources, and AI state.
            "aidump" => {
                let p = a.get(i + 1).and_then(|v| v.parse::<u8>().ok());
                let pl = p.unwrap_or(1);
                if let Some(g) = &scene.game {
                    let w = &g.world;
                    for &h in &w.unit_order {
                        if let Some(u) = w.unit(h) { if u.owner == pl && !u.dead { eprintln!("  {} {:?} order {} queue {:?} gold {} lumber {} inside {} lvl {}", w3_game::objects::id_str(u.type_id), u.action, w3_game::natives::basic::order_name(u.order.id).unwrap_or(""), u.queue.iter().map(|q| w3_game::objects::id_str(*q)).collect::<Vec<_>>(), u.carry_gold, u.carry_lumber, u.inside, u.level); } }
                    }
                    let pp = &w.players[pl as usize];
                    eprintln!("  gold {} lumber {} food {}/{}", pp.get_state(1), pp.get_state(2), pp.get_state(5), pp.get_state(4));
                    if let Some(st) = w.ai.get(&pl) { eprintln!("  script {} harvest {:?} assault {:?} attack {:?} defense {:?} replacements {} threat {} ({}) mega {} flags {:?}", st.script, st.harvest, st.assault.iter().map(|(i, n)| (w3_game::objects::id_str(*i), *n)).collect::<Vec<_>>(), (st.attack.units.len(), st.attack.target, st.attack.goal, st.attack.home), st.defense.units.len(), st.replacements, st.threat, w.unit(st.threat).map_or(String::new(), |u| format!("{} p{} {:.0},{:.0} dead {}", w3_game::objects::id_str(u.type_id), u.owner, u.x, u.y, u.dead)), st.mega, st.flags.get("watch_mega_targets")); }
                }
                i += if p.is_some() { 2 } else { 1 };
            }
            // proj: each unit's screen position at its origin and 50 to 300 above.
            "proj" => {
                scene.update(0.02);
                if let Some(g) = &scene.game {
                    let wo = &g.world;
                    for &hd in &wo.unit_order {
                        let Some(u) = wo.unit(hd) else { continue };
                        let z = wo.ground_z(u.x, u.y) + u.fly_height;
                        let pts: Vec<_> = [0.0, 50.0, 100.0, 150.0, 200.0, 250.0, 300.0].iter().filter_map(|dz| scene.project(glam::Vec3::new(u.x, u.y, z + dz), (w, h))).map(|(x, y)| (x.round(), y.round())).collect();
                        let inst = scene.units.get(&hd).map(|v| v.inst.transform.w_axis);
                        eprintln!("proj {} {hd} ground {} terrain {} at ({}, {}) inst {:?} {:?}", w3_game::objects::id_str(u.type_id), wo.ground_z(u.x, u.y), scene.terrain.height_at(u.x, u.y), u.x, u.y, inst, pts);
                    }
                }
                i += 1;
            }
            // flyh <handle> <height>: sets a unit's flying height.
            "flyh" => {
                if let Some(g) = scene.game.as_mut() {
                    if let Some(u) = g.world.unit_mut(hnd(&a[i + 1])) {
                        u.fly_height = num(&a[i + 2]);
                    }
                }
                i += 3;
            }
            // heights <x> <y>: terrain heights around a point, 64 apart.
            "heights" => {
                let (x, y) = (num(&a[i + 1]), num(&a[i + 2]));
                for dy in (-3..=3).rev() {
                    let row: Vec<String> = (-3..=3).map(|dx| format!("{:.0}", scene.terrain.height_at(x + dx as f32 * 64.0, y + dy as f32 * 64.0))).collect();
                    eprintln!("heights {}", row.join(" "));
                }
                i += 3;
            }
            // rclick <x> <y>: a right click (the selection's smart order).
            "rclick" => {
                scene.command(num(&a[i + 1]), num(&a[i + 2]), (w, h));
                if let Some(g) = scene.game.as_ref() {
                    eprintln!("formations {:?}", g.world.formations);
                }
                i += 3;
            }
            // scores: every player's GetPlayerScore values.
            "scores" => {
                if let Some(g) = &scene.game {
                    for p in 0..2u8 {
                        let pl = &g.world.players[p as usize];
                        eprintln!("player {p} name {:?} race {} color {} team {}", pl.name, pl.race, pl.color, pl.team);
                        let v: Vec<i32> = (0..25).map(|k| g.world.player_score(p, k)).collect();
                        eprintln!("scores p{p} {:?}", v);
                    }
                }
                i += 1;
            }
            // mana <handle> <amount>: sets a unit's mana.
            "mana" => {
                if let Some(u) = scene.game.as_mut().and_then(|g| g.world.unit_mut(hnd(&a[i + 1]))) {
                    u.mana = num(&a[i + 2]);
                    u.max_mana = u.max_mana.max(u.mana);
                }
                i += 3;
            }
            // kill <handle>: kills a unit.
            "kill" => {
                if let Some(g) = scene.game.as_mut() {
                    w3_game::natives::units::kill_unit(&mut g.world, &mut g.vm, hnd(&a[i + 1]), 0);
                }
                i += 2;
            }
            // killby <victim> <killer>: kills a unit by another's hand.
            "killby" => {
                if let Some(g) = scene.game.as_mut() {
                    w3_game::natives::units::kill_unit(&mut g.world, &mut g.vm, hnd(&a[i + 1]), hnd(&a[i + 2]));
                }
                i += 3;
            }
            "alt" => {
                scene.alt_held = true;
                i += 1;
            }
            // waygate <handle> <dx> <dy>: activates a waygate to a point (relative to
            // the start).
            "waygate" => {
                if let Some(g) = scene.game.as_mut() {
                    let (sx, sy) = g.world.start_of(0);
                    let (x, y) = (sx + num(&a[i + 2]), sy + num(&a[i + 3]));
                    if let Some(u) = g.world.unit_mut(hnd(&a[i + 1])) {
                        u.extra.waygate = Some((x, y, true));
                    }
                }
                i += 4;
            }
            // ping <dx> <dy>: pings the minimap at a point (relative to the start).
            "ping" => {
                if let Some(g) = scene.game.as_mut() {
                    let (sx, sy) = g.world.start_of(0);
                    g.world.requests.push(w3_game::world::Request::Ping { x: sx + num(&a[i + 1]), y: sy + num(&a[i + 2]), duration: 3.0, color: None });
                }
                i += 3;
            }
            // lookat <handle> <bone> <target>: turns a unit's bone toward another unit.
            "lookat" => {
                if let Some(g) = scene.game.as_mut() {
                    let t = hnd(&a[i + 3]);
                    if let Some(u) = g.world.unit_mut(hnd(&a[i + 1])) {
                        u.extra.look_at = Some((a[i + 2].clone(), t, [0.0, 0.0, 60.0]));
                    }
                }
                i += 4;
            }
            // find <type> <player>: lists a player's units of a type with their handles,
            // positions, and actions.
            "find" => {
                if let Some(g) = scene.game.as_ref() {
                    let id = w3_game::objects::id_from_str(&a[i + 1]);
                    let p = num(&a[i + 2]) as u8;
                    for &h in &g.world.unit_order {
                        if let Some(u) = g.world.unit(h).filter(|u| u.type_id == id && u.owner == p) {
                            let seen: Vec<u8> = (0..12u8).filter(|&p| g.world.fog_state(u.x, u.y, p) == w3_game::fog::FOG_VISIBLE).collect();
                            eprintln!("found {h} at {:.0} {:.0} dead {} paused {} {:?} seen by {:?}", u.x, u.y, u.dead, u.paused, u.action, seen);
                        }
                    }
                }
                i += 3;
            }
            // dests <x> <y> <r>: destructables near a world point, with life and pathing.
            "dests" => {
                if let Some(g) = scene.game.as_ref() {
                    let (x, y, r) = (num(&a[i + 1]), num(&a[i + 2]), num(&a[i + 3]));
                    for (h, o) in g.world.handles.iter() {
                        if let w3_game::types::Obj::Destructable(d) = o {
                            if (d.x - x).hypot(d.y - y) <= r {
                                eprintln!("dest {h} {} at {:.0} {:.0} facing {:.0} life {} cells {}", w3_game::objects::id_str(d.type_id), d.x, d.y, d.facing, d.life, d.pathing_cells.len());
                            }
                        }
                    }
                }
                i += 4;
            }
            // abils <handle>: a unit's abilities and levels.
            "abils" => {
                if let Some(g) = scene.game.as_ref() {
                    if let Some(u) = g.world.unit(hnd(&a[i + 1])) {
                        eprintln!("abils {:?}", u.abilities.iter().map(|(a, l)| format!("{}:{}", w3_game::objects::id_str(*a), l)).collect::<Vec<_>>());
                    }
                }
                i += 2;
            }
            // aithreads: where each computer player's script threads wait.
            // aiground: the computers' AI threads written as saved and read back,
            // their differences.
            "aiground" => {
                if let Some(g) = scene.game.as_mut() {
                    let d = g.check_thread_round_trip();
                    eprintln!("aiground: {} threads differ", d.len());
                    for l in d.iter().take(10) {
                        eprintln!("aiground {l}");
                    }
                }
                i += 1;
            }
            "aithreads" => {
                if let Some(g) = scene.game.as_ref() {
                    for (p, a) in &g.world.ai_vms {
                        for (at, t) in &a.sleepers {
                            eprintln!("aithread p{p} wakes {at:.1} {:?}", t.backtrace(&a.vm.module));
                        }
                        if let Some(st) = g.world.ai.get(p) {
                            for (name, c) in [("attack", &st.attack), ("defense", &st.defense)] {
                                let t = g.world.unit(c.target).map(|u| format!("{} {} at {:.0} {:.0} life {:.0}", w3_game::objects::id_str(u.type_id), c.target, u.x, u.y, u.life));
                                let units: Vec<String> = c.units.iter().filter_map(|&h| g.world.unit(h).map(|u| format!("{}@{:.0},{:.0}:{:?}", w3_game::objects::id_str(u.type_id), u.x, u.y, u.action))).collect();
                                eprintln!("captain p{p} {name} target {t:?} goal {:?} units {units:?}", c.goal);
                            }
                        }
                    }
                }
                i += 1;
            }
            // pathtime <x1> <y1> <x2> <y2> <nodes>: times a ground path search.
            "pathtime" => {
                if let Some(g) = scene.game.as_ref() {
                    if let Some(m) = &g.world.pathing {
                        let t0 = std::time::Instant::now();
                        let path = m.find_path((num(&a[i + 1]), num(&a[i + 2])), (num(&a[i + 3]), num(&a[i + 4])), 16.0, num(&a[i + 5]) as usize);
                        let mut at = (num(&a[i + 1]), num(&a[i + 2]));
                        let mut len = 0.0;
                        for p in &path {
                            len += (p.0 - at.0).hypot(p.1 - at.1);
                            at = *p;
                        }
                        eprintln!("pathtime {:?} waypoints {} length {len} path {:?}", t0.elapsed(), path.len(), path.iter().map(|p| (p.0 as i32, p.1 as i32)).collect::<Vec<_>>());
                    }
                }
                i += 6;
            }
            // pathmap <x1> <y1> <x2> <y2>: the walkable cells of a box ('.' open, '#'
            // unwalkable ground, 'o' blocked by an object), top row first.
            "pathmap" => {
                if let Some(g) = scene.game.as_ref() {
                    if let Some(m) = &g.world.pathing {
                        let (a0, b0) = m.cell_of(num(&a[i + 1]), num(&a[i + 2]));
                        let (a1, b1) = m.cell_of(num(&a[i + 3]), num(&a[i + 4]));
                        for cy in (b0..=b1).rev() {
                            let row: String = (a0..=a1).map(|cx| match m.flags_at((cx, cy)) {
                                None => ' ',
                                Some(f) if f & w3_game::pathing::NO_WALK != 0 => '#',
                                Some(f) if f & w3_game::pathing::NO_BUILD != 0 && m.walkable((cx, cy)) => ',',
                                Some(_) if m.walkable((cx, cy)) => '.',
                                Some(_) => 'o',
                            }).collect();
                            eprintln!("pathmap {row}");
                        }
                    }
                }
                i += 5;
            }
            // nofog: turns the fog of war and black mask off.
            "nofog" => {
                if let Some(g) = scene.game.as_mut() {
                    g.world.fog_enabled = false;
                    g.world.fog_mask_enabled = false;
                }
                i += 1;
            }
            // camfield <field> <value>: sets a game camera field (CAMERA_FIELD_* order).
            "camfield" => {
                if let Some(g) = scene.game.as_mut() {
                    let f = num(&a[i + 1]) as usize;
                    if f < g.world.camera.fields.len() {
                        g.world.camera.fields[f] = num(&a[i + 2]);
                    }
                }
                i += 3;
            }
            // sounddur <path>: a sound file's length as GetSoundFileDuration measures it.
            "sounddur" => {
                if let Some(g) = scene.game.as_ref() {
                    let ms = g.world.chain.read(&a[i + 1]).ok().and_then(|d| w3_game::natives::presentation::sound_file_ms(&d));
                    eprintln!("sounddur {} {:?}", a[i + 1], ms);
                }
                i += 2;
            }
            // info <unit>: a unit's type, owner, life, place, and action.
            "info" => {
                if let Some(g) = scene.game.as_ref() {
                    let h = hnd(&a[i + 1]);
                    if let Some(u) = g.world.unit(h) {
                        eprintln!("info {h} {} p{} life {}/{} at {:.0} {:.0} {:?} swing {:?} acquire {}", w3_game::objects::id_str(u.type_id), u.owner, u.life, u.max_life, u.x, u.y, u.action, u.swing.is_some(), u.acquire_range);
                    }
                }
                i += 2;
            }
            // life <unit> <amount>: sets a unit's life.
            "life" => {
                if let Some(g) = scene.game.as_mut() {
                    if let Some(u) = g.world.unit_mut(hnd(&a[i + 1])) {
                        u.life = num(&a[i + 2]).min(u.max_life);
                    }
                }
                i += 3;
            }
            // missiles: every missile in flight.
            // waitmissile <secs>: steps until a missile flies, then `secs` more (a shot of it in flight).
            "waitmissile" => {
                let mut t = 0.0;
                while scene.game.as_ref().is_some_and(|g| g.world.missiles.is_empty()) && t < 20.0 {
                    scene.update(0.02);
                    scene.sync_units(&device, &queue, &mut assets);
                    t += 0.02;
                }
                let mut t = num(&a[i + 1]);
                while t > 0.0 {
                    scene.update(0.02);
                    scene.sync_units(&device, &queue, &mut assets);
                    t -= 0.02;
                }
                i += 2;
            }
            // waitdraw <secs>: steps the game and draws each step (particles emit as they draw).
            "waitdraw" => {
                let mut t = num(&a[i + 1]);
                while t > 0.0 {
                    scene.update(0.02);
                    scene.sync_units(&device, &queue, &mut assets);
                    scene.sync_destructables(&device, &queue, &mut assets);
                    scene.sync_items(&device, &queue, &mut assets);
                    let mut enc = device.create_command_encoder(&Default::default());
                    scene.render(&device, &queue, &mut enc, &cv, &dv, (w, h), &mut assets);
                    queue.submit([enc.finish()]);
                    t -= 0.02;
                }
                i += 2;
            }
            "missiles" => {
                if let Some(g) = scene.game.as_ref() {
                    for m in &g.world.missiles {
                        eprintln!("missile {} {} at {:.0} {:.0} to {:?} target {} stampede {:?}", m.id, m.model, m.x, m.y, m.impact, m.target, m.stampede.map(|s| s.2));
                    }
                }
                i += 1;
            }
            // drag <x0> <y0> <x1> <y1>: holds the left button down in a drag from the
            // first screen point to the second (its box shown, not yet let go).
            "drag" => {
                scene.drag = Some(((num(&a[i + 1]), num(&a[i + 2])), (num(&a[i + 3]), num(&a[i + 4]))));
                i += 5;
            }
            // shift <0|1>: holds Shift (queued orders).
            "shift" => {
                scene.shift_held = num(&a[i + 1]) != 0.0;
                i += 2;
            }
            // log: opens the message log (F12).
            "log" => {
                scene.open_log();
                i += 1;
            }
            // quests: opens the quest log (F9).
            "quests" => {
                scene.open_quests();
                i += 1;
            }
            // tod <hour>: sets the time of day.
            "tod" => {
                if let Some(g) = scene.game.as_mut() {
                    g.world.time_of_day = num(&a[i + 1]);
                }
                i += 2;
            }
            // handles <n>: the handles in order as runs of their objects' kinds, the first n
            // runs.
            "handles" => {
                if let Some(g) = &scene.game {
                    // By the handles scripts know them by.
                    let mut ids: Vec<(u32, u32)> = g.world.handles.ids().into_iter().filter_map(|id| g.world.handles.known_handle(id).map(|h| (h, id))).collect();
                    ids.extend(g.world.handles.pending().iter().map(|&h| (h, u32::MAX)));
                    ids.sort();
                    let kind = |id: u32| g.world.handles.get(id).map_or("none".to_string(), |o| format!("{o:?}").split(['(', ' ', '{']).next().unwrap_or_default().to_string());
                    let mut runs: Vec<(String, usize, u32)> = Vec::new();
                    for (h, id) in ids {
                        let k = kind(id);
                        match runs.last_mut() {
                            Some(r) if r.0 == k => r.1 += 1,
                            _ => runs.push((k, 1, h)),
                        }
                    }
                    for (k, n, from) in runs.iter().take(num(&a[i + 1]) as usize) {
                        eprintln!("{k} x{n} (from {from:#x})");
                    }
                }
                i += 2;
            }
            // effects <from hex>: the effects from a handle on, their models and targets.
            "effects" => {
                if let Some(g) = &scene.game {
                    let from = u32::from_str_radix(a[i + 1].trim_start_matches("0x"), 16).unwrap();
                    let mut ids = g.world.handles.ids();
                    ids.sort();
                    for h in ids.into_iter().filter(|&h| h >= from).take(12) {
                        if let Some(w3_game::types::Obj::Effect(e)) = g.world.handles.get(h) {
                            eprintln!("{h:#x} {} at {:.0},{:.0} on {:?} destroyed {}", e.model, e.x, e.y, e.target, e.destroyed);
                        }
                    }
                }
                i += 2;
            }
            // tagtrace <file>: the tags taken and freed so far (with W3TAGTRACE), a line
            // each, turns numbered.
            "tagtrace" => {
                if let Some(g) = &scene.game {
                    let mut turn = 0;
                    let mut text = String::new();
                    for e in g.world.tags.trace.iter().flatten() {
                        match e {
                            w3_game::tags::TagEvent::Take(c, s) => text += &format!("take {} {s} turn {turn}\n", String::from_utf8_lossy(c)),
                            w3_game::tags::TagEvent::Free(s) => text += &format!("free {s} turn {turn}\n"),
                            w3_game::tags::TagEvent::Turn => turn += 1,
                            _ => {}
                        }
                    }
                    std::fs::write(&a[i + 1], text).unwrap();
                }
                i += 2;
            }
            // w3zcompare <save>: the pieces of a save the port makes, against the
            // original's save of the same moment.
            "w3zcompare" => {
                if let Some(g) = &scene.game {
                    let orig = w3_formats::w3z::SaveGame::read(&std::fs::read(&a[i + 1]).unwrap()).unwrap();
                    for l in g.world.compare_save(&orig) {
                        eprintln!("w3z {l}");
                    }
                    for l in g.compare_script(&orig) {
                        eprintln!("w3z script {l}");
                    }
                    for l in g.compare_state(&orig) {
                        eprintln!("w3z state {l}");
                    }
                }
                i += 2;
            }
            // w3zwrite <template> <out>: a save from the port's state, the pieces it
            // does not yet make taken from the original's save of the same moment.
            "w3zwrite" => {
                if let Some(g) = &scene.game {
                    let bytes = std::fs::read(&a[i + 1]).unwrap();
                    let (header, _) = w3_formats::container::unpack(&bytes).unwrap();
                    let orig = w3_formats::w3z::SaveGame::read(&bytes).unwrap();
                    std::fs::write(&a[i + 2], g.write_save(&orig).to_file(&header)).unwrap();
                }
                i += 3;
            }
            // w3zfresh <out.w3z>: a save written from the port's state alone, no template.
            "w3zfresh" => {
                if let Some(g) = &scene.game {
                    let ms = war3::replays::map_stat(&data, Path::new(&map)).unwrap_or_default();
                    let host = g.world.players.get(g.world.local_player as usize).map_or_else(String::new, |p| p.name.clone());
                    // (Its settings: the speed, fast, as a game played alone has it.)
                    let stat = w3_net::GameStat { settings: 2, map_width: ms.width, map_height: ms.height, map_xoro: ms.xoro, map_path: ms.path.clone(), host, map_sha1: ms.sha1 }.to_bytes();
                    let head = w3_game::w3zscript::SaveHead { map: ms.path, stat, xoro: ms.xoro, sha1: ms.sha1, network: None };
                    let header = w3_formats::container::Header { product: *b"PX3W", version: 27, build: 6059, flags: 0, length_ms: 0 };
                    std::fs::write(&a[i + 1], g.write_save_fresh(&head).to_file(&header)).unwrap();
                }
                i += 2;
            }
            // objtable <file>: the engine's live objects, a line each: slot, code, birth.
            "objtable" => {
                if let Some(g) = &scene.game {
                    let text: String = g.world.tags.live.iter().map(|(s, (c, b))| format!("{s} {} {b}\n", String::from_utf8_lossy(c))).collect();
                    std::fs::write(&a[i + 1], text).unwrap();
                    eprintln!("born {} slots {} free {} (last freed first) {:?}", g.world.tags.born, g.world.tags.slots, g.world.tags.free.len(), g.world.tags.free.iter().rev().take(40).collect::<Vec<_>>());
                }
                i += 2;
            }
            // global <name>: a map script variable's value, and the time of day.
            "global" => {
                if let Some(g) = &scene.game {
                    let v = g.vm.global(&a[i + 1]);
                    // A unit's type, by the handle the script has.
                    let unit = match v.clone() {
                        Some(w3_jass::Value::Handle(h)) => g.world.unit(g.world.handles.resolve(h)).map(|u| w3_game::objects::id_str(u.type_id).to_string()),
                        _ => None,
                    };
                    eprintln!("{} = {:?} {:?}; time of day {}", a[i + 1], v, unit, g.world.time_of_day);
                }
                i += 2;
            }
            "state" => {
                if let Some(g) = &scene.game {
                    let p = &g.world.players[g.world.local_player as usize];
                    eprintln!("gold {} lumber {}", p.get_state(1), p.get_state(2));
                }
                i += 1;
            }
            // ufields <type> <fields>: a unit type's fields (comma separated), as the
            // game reads them.
            "ufields" => {
                if let Some(g) = &scene.game {
                    let id = w3_game::objects::id_from_str(&a[i + 1]);
                    if let Some(o) = g.world.objects.units.get(id) {
                        let vals: Vec<String> = a[i + 2].split(',').map(|f| format!("{f}={}", o.str(f))).collect();
                        eprintln!("ufields {} {}", a[i + 1], vals.join(" "));
                    }
                }
                i += 3;
            }
            // leave <player>: the player leaves, as a network game's player does (its
            // slot left, EVENT_PLAYER_LEAVE).
            "leave" => {
                if let Some(g) = scene.game.as_mut() {
                    let p = num(&a[i + 1]) as u8;
                    g.world.players[p as usize].slot_state = w3_game::types::slot_state::LEFT;
                    g.player_event(p, w3_game::event_ids::EVENT_PLAYER_LEAVE);
                }
                i += 2;
            }
            // afields <ability> <fields>: an ability's fields (comma separated).
            "afields" => {
                if let Some(g) = &scene.game {
                    let id = w3_game::objects::id_from_str(&a[i + 1]);
                    if let Some(o) = g.world.objects.abilities.get(id) {
                        let vals: Vec<String> = a[i + 2].split(',').map(|f| format!("{f}={}", o.str(f))).collect();
                        eprintln!("afields {} {}", a[i + 1], vals.join(" "));
                    }
                }
                i += 3;
            }
            // setglobal <name> <integer>: sets a map script variable.
            "setglobal" => {
                if let Some(g) = scene.game.as_mut() {
                    let ok = g.vm.set_global(&a[i + 1], w3_jass::Value::Int(a[i + 2].parse().unwrap()));
                    eprintln!("setglobal {} {ok}", a[i + 1]);
                }
                i += 3;
            }
            // killallby <player> <killer>: kills every living unit of a player by a unit's
            // hand, the killer a handle or <type>:<owner> (the owner's first of the type).
            "killallby" => {
                if let Some(g) = scene.game.as_mut() {
                    let p = num(&a[i + 1]) as u8;
                    let killer = match a[i + 2].split_once(':') {
                        Some((t, o)) => {
                            let (id, o) = (w3_game::objects::id_from_str(t), o.parse::<u8>().unwrap());
                            g.world.unit_order.iter().copied().find(|&h| g.world.unit(h).is_some_and(|u| u.type_id == id && u.owner == o && !u.dead)).unwrap_or(0)
                        }
                        None => a[i + 2].parse::<u32>().unwrap(),
                    };
                    let hs: Vec<u32> = g.world.unit_order.iter().copied().filter(|&h| g.world.unit(h).is_some_and(|u| u.owner == p && !u.dead)).collect();
                    for h in hs {
                        w3_game::natives::units::kill_unit(&mut g.world, &mut g.vm, h, killer);
                    }
                }
                i += 3;
            }
            // flow <secs> <globals> <player>: waits, printing with the time whatever of
            // the game's flow changed: the script's globals named (comma separated), the
            // player's food used and living units, the leaderboards, the timer dialogs
            // shown, the players' results, and the game's end.  (RUST_LOG=war3::scene=info
            // also prints the messages shown.)
            "flow" => {
                let names: Vec<String> = a[i + 2].split(',').map(str::to_string).collect();
                let watched = num(&a[i + 3]) as u8;
                let snapshot = |scene: &war3::scene::Scene| -> Vec<String> {
                    let Some(g) = scene.game.as_ref() else { return Vec::new() };
                    let w = &g.world;
                    let mut out: Vec<String> = names.iter().map(|n| format!("{n} = {:?}", g.vm.global(n))).collect();
                    let alive = w.unit_order.iter().filter(|&&h| w.unit(h).is_some_and(|u| u.owner == watched && !u.dead)).count();
                    out.push(format!("p{watched} food used {} alive {alive}", w.players[watched as usize].get_state(5)));
                    let golds: Vec<String> = (0..12).filter(|&p| w.players[p].slot_state == 1).map(|p| format!("p{p} {}/{}", w.players[p].get_state(1), w.players[p].get_state(2))).collect();
                    out.push(format!("gold/lumber {}", golds.join(" ")));
                    let mut boards: Vec<(u32, String)> = w.handles.iter().filter_map(|(h, o)| match o {
                        w3_game::types::Obj::Leaderboard(b) => Some((h, format!("board {h} shown {} \"{}\" {:?}", b.displayed, b.label, b.items.iter().map(|it| format!("p{} {}={}", it.player, it.label, it.value)).collect::<Vec<_>>()))),
                        w3_game::types::Obj::TimerDialog(d) if d.displayed => Some((h, format!("timer dialog {h} {:?}", d.title))),
                        _ => None,
                    }).collect();
                    boards.sort();
                    out.extend(boards.into_iter().map(|b| b.1));
                    let mut results: Vec<_> = w.player_results.iter().collect();
                    results.sort();
                    out.push(format!("results {results:?} ended {}", scene.ended));
                    out
                };
                // (Each flow goes on from where the last left off: the first prints all.)
                let now = snapshot(&scene);
                for l in now.iter().filter(|l| !flow_last.contains(l)) {
                    eprintln!("flow t={:.2} {l}", scene.game.as_ref().map_or(0.0, |g| g.world.time));
                }
                let mut last = now;
                let mut t = num(&a[i + 1]);
                while t > 0.0 {
                    scene.update(0.02);
                    scene.sync_units(&device, &queue, &mut assets);
                    t -= 0.02;
                    let now = snapshot(&scene);
                    for l in now.iter().filter(|l| !last.contains(l)) {
                        eprintln!("flow t={:.2} {l}", scene.game.as_ref().map_or(0.0, |g| g.world.time));
                    }
                    last = now;
                }
                flow_last = last;
                i += 4;
            }
            other => panic!("unknown command {other}"),
        }
    }
    scene.update_menu(&assets.frames, w as f32 / h as f32);
    scene.update(0.02);
    scene.sync_units(&device, &queue, &mut assets);
    scene.sync_destructables(&device, &queue, &mut assets);
    scene.sync_items(&device, &queue, &mut assets);
    // Particles emit as frames are drawn: draw a second (W3WARM seconds) of frames
    // before the shot.
    let warm: f32 = std::env::var("W3WARM").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
    for _ in 0..(warm * 30.0) as u32 {
        scene.update(1.0 / 30.0);
        let mut enc = device.create_command_encoder(&Default::default());
        scene.render(&device, &queue, &mut enc, &cv, &dv, (w, h), &mut assets);
        queue.submit([enc.finish()]);
    }
    // W3BENCH=<frames>: how long a frame takes (update, sync, draw, and the GPU's
    // finishing it), on average.
    if let Some(n) = std::env::var("W3BENCH").ok().and_then(|v| v.parse::<u32>().ok()) {
        let t0 = std::time::Instant::now();
        let mut cpu = 0.0;
        for _ in 0..n {
            let c0 = std::time::Instant::now();
            scene.update(1.0 / 60.0);
            scene.sync_units(&device, &queue, &mut assets);
            let mut enc = device.create_command_encoder(&Default::default());
            scene.render(&device, &queue, &mut enc, &cv, &dv, (w, h), &mut assets);
            cpu += c0.elapsed().as_secs_f64();
            queue.submit([enc.finish()]);
            device.poll(wgpu::PollType::wait_indefinitely())?;
        }
        let total = t0.elapsed().as_secs_f64();
        eprintln!("bench {n} frames at {w}x{h}: {:.2} ms a frame ({:.2} ms on the CPU)", total * 1000.0 / n as f64, cpu * 1000.0 / n as f64);
    }
    save_frame(&device, &queue, &mut scene, &mut assets, &color, &cv, &dv, (w, h), &a[3])?;
    Ok(())
}

/// Renders the scene once and writes the frame to a PNG.
#[allow(clippy::too_many_arguments)]
enum TouchEv {
    Down(u64, (f32, f32)),
    Move(u64, (f32, f32)),
    Up(u64),
    /// The end of a round of events (`Touch::frame`), and a frame's time.
    Frame,
}

/// A finger event through the touch reader, its camera acts to the scene (as `app` does).
fn touch_send(scene: &mut Scene, touch: &mut war3::touch::Touch, ev: TouchEv, size: (u32, u32)) {
    use war3::touch::Act;
    let acts = match ev {
        TouchEv::Down(id, p) => touch.down(id, p, false),
        TouchEv::Move(id, p) => touch.moved(id, p, size, false, false),
        TouchEv::Up(id) => touch.up(id, false),
        TouchEv::Frame => {
            let acts = touch.frame();
            touch_acts(scene, acts, size);
            scene.update(1.0 / 60.0);
            return;
        }
    };
    touch_acts(scene, acts, size);
}

fn touch_acts(scene: &mut Scene, acts: Vec<war3::touch::Act>, size: (u32, u32)) {
    use war3::touch::Act;
    for act in acts {
        match act {
            Act::Grab(p) => scene.touch_grab(&p, size),
            Act::Drag(p) => scene.touch_drag(&p, size),
            Act::Release => scene.touch_release(),
            _ => {}
        }
    }
}

/// Two fingers down at `from`, moved in `steps` to `to`, lifted (the second first, or the
/// first when `first_up`).
fn touch_gesture(scene: &mut Scene, touch: &mut war3::touch::Touch, size: (u32, u32), from: [(f32, f32); 2], to: [(f32, f32); 2], steps: usize, first_up: bool) {
    touch_send(scene, touch, TouchEv::Down(1, from[0]), size);
    touch_send(scene, touch, TouchEv::Down(2, from[1]), size);
    touch_send(scene, touch, TouchEv::Frame, size);
    for s in 1..=steps {
        let t = s as f32 / steps as f32;
        for (k, id) in [1u64, 2].into_iter().enumerate() {
            let p = (from[k].0 + (to[k].0 - from[k].0) * t, from[k].1 + (to[k].1 - from[k].1) * t);
            touch_send(scene, touch, TouchEv::Move(id, p), size);
        }
        touch_send(scene, touch, TouchEv::Frame, size);
    }
    let order = if first_up { [1, 2] } else { [2, 1] };
    for id in order {
        touch_send(scene, touch, TouchEv::Up(id), size);
        touch_send(scene, touch, TouchEv::Frame, size);
    }
}

/// Two fingers down at the first pair, moved through the others (`steps` events each),
/// lifted: the camera at each pair.
fn touch_path(scene: &mut Scene, touch: &mut war3::touch::Touch, size: (u32, u32), keys: &[[(f32, f32); 2]], steps: usize) -> Vec<(f32, f32, f32)> {
    touch_send(scene, touch, TouchEv::Down(1, keys[0][0]), size);
    touch_send(scene, touch, TouchEv::Down(2, keys[0][1]), size);
    touch_send(scene, touch, TouchEv::Frame, size);
    let mut out = vec![touch_cam(scene)];
    for w in keys.windows(2) {
        for s in 1..=steps {
            let t = s as f32 / steps as f32;
            for (k, id) in [1u64, 2].into_iter().enumerate() {
                let p = (w[0][k].0 + (w[1][k].0 - w[0][k].0) * t, w[0][k].1 + (w[1][k].1 - w[0][k].1) * t);
                touch_send(scene, touch, TouchEv::Move(id, p), size);
            }
            touch_send(scene, touch, TouchEv::Frame, size);
        }
        out.push(touch_cam(scene));
    }
    touch_send(scene, touch, TouchEv::Up(2), size);
    touch_send(scene, touch, TouchEv::Up(1), size);
    touch_send(scene, touch, TouchEv::Frame, size);
    out
}

fn touch_cam(scene: &Scene) -> (f32, f32, f32) {
    let c = &scene.game.as_ref().unwrap().world.camera;
    (c.x, c.y, c.fields[w3_game::camera::FIELD_TARGET_DISTANCE])
}

fn touch_fuzz(scene: &mut Scene, touch: &mut war3::touch::Touch, size: (u32, u32), events: usize, seed: u32) -> bool {
    let mut r = seed.max(1);
    let mut rnd = move || {
        r ^= r << 13;
        r ^= r >> 17;
        r ^= r << 5;
        r as f32 / u32::MAX as f32
    };
    let (fw, fh) = (size.0 as f32, size.1 as f32);
    let mut down: Vec<(u64, (f32, f32))> = Vec::new();
    let mut next = 10u64;
    let mut ok = true;
    for e in 0..events {
        let roll = rnd();
        if (down.len() < 3 && roll < 0.15) || down.is_empty() {
            let p = (rnd() * fw, rnd() * fh);
            touch_send(scene, touch, TouchEv::Down(next, p), size);
            down.push((next, p));
            next += 1;
        } else if roll < 0.3 {
            let k = (rnd() * down.len() as f32) as usize % down.len();
            let (id, _) = down.remove(k);
            touch_send(scene, touch, TouchEv::Up(id), size);
        } else {
            // A finger moves: a step, or far (a fast pinch or swipe), at times off the screen.
            let k = (rnd() * down.len() as f32) as usize % down.len();
            let far = rnd() < 0.2;
            let reach = if far { fw } else { fh * 0.05 };
            let p = down[k].1;
            let q = ((p.0 + (rnd() - 0.5) * reach).clamp(-20.0, fw + 20.0), (p.1 + (rnd() - 0.5) * reach).clamp(-20.0, fh + 20.0));
            down[k].1 = q;
            touch_send(scene, touch, TouchEv::Move(down[k].0, q), size);
        }
        if rnd() < 0.5 {
            touch_send(scene, touch, TouchEv::Frame, size);
        }
        let (x, y, d) = touch_cam(scene);
        if !(x.is_finite() && y.is_finite() && d.is_finite()) {
            println!("event {e}: camera ({x}, {y}) distance {d}");
            ok = false;
            break;
        }
    }
    for (id, _) in down {
        touch_send(scene, touch, TouchEv::Up(id), size);
    }
    touch_send(scene, touch, TouchEv::Frame, size);
    let (x, y, d) = touch_cam(scene);
    println!("touchfuzz: camera at ({x:.0}, {y:.0}) distance {d:.0}");
    ok
}

fn touch_sweep(scene: &mut Scene, touch: &mut war3::touch::Touch, size: (u32, u32), rounds: usize) -> bool {
    let (fw, fh) = (size.0 as f32, size.1 as f32);
    let (cx, cy) = (fw / 2.0, fh * 0.45);
    let b = scene.game.as_ref().unwrap().world.camera_bounds;
    let xs = [b[0], b[2], b[4], b[6]];
    let ys = [b[1], b[3], b[5], b[7]];
    let (x0, x1) = (xs.iter().copied().fold(f32::INFINITY, f32::min), xs.iter().copied().fold(f32::NEG_INFINITY, f32::max));
    let (y0, y1) = (ys.iter().copied().fold(f32::INFINITY, f32::min), ys.iter().copied().fold(f32::NEG_INFINITY, f32::max));
    println!("camera bounds x {x0:.0}..{x1:.0} y {y0:.0}..{y1:.0}");
    let mut ok = true;
    let pinch = |scene: &mut Scene, touch: &mut war3::touch::Touch, out: bool, first_up: bool| {
        let (wide, near) = (fh * 0.42, fh * 0.03);
        let (a, z) = if out { (wide, near) } else { (near, wide) };
        touch_gesture(scene, touch, size, [(cx - a, cy), (cx + a, cy)], [(cx - z, cy), (cx + z, cy)], 12, first_up);
    };
    let dirs: [(&str, f32, f32); 8] = [("W", -1.0, 0.0), ("NW", -1.0, 1.0), ("N", 0.0, 1.0), ("NE", 1.0, 1.0), ("E", 1.0, 0.0), ("SE", 1.0, -1.0), ("S", 0.0, -1.0), ("SW", -1.0, -1.0)];
    for round in 0..rounds {
        for (zoom, out) in [("far", true), ("near", false)] {
            for _ in 0..3 {
                pinch(scene, touch, out, round % 2 == 1);
            }
            let d = touch_cam(scene).2;
            let want = if out { war3::scene::TOUCH_ZOOM.1 } else { war3::scene::TOUCH_ZOOM.0 };
            if !d.is_finite() || (d - want).abs() > 1.0 {
                println!("round {round}: pinched {zoom} to distance {d}, not {want}");
                ok = false;
            }
            for (k, &(name, ex, ey)) in dirs.iter().enumerate() {
                // Fingers drag the ground: the camera goes the other way on the screen
                // (the view looks north: up the screen is +y).
                let len = (ex * ex + ey * ey).sqrt();
                let (mx, my) = (-ex / len * fh * 0.35, ey / len * fh * 0.35);
                let mut strokes = 0;
                loop {
                    let before = touch_cam(scene);
                    let from = [(cx - fh * 0.1 - mx, cy - my), (cx + fh * 0.1 - mx, cy - my)];
                    let to = [(cx - fh * 0.1 + mx, cy + my), (cx + fh * 0.1 + mx, cy + my)];
                    touch_gesture(scene, touch, size, from, to, 10, (strokes + k) % 2 == 0);
                    let after = touch_cam(scene);
                    strokes += 1;
                    let moved = (after.0 - before.0).abs() + (after.1 - before.1).abs();
                    if std::env::var_os("W3TOUCHLOG").is_some() {
                        println!("  {name} stroke {strokes}: {before:?} -> {after:?}");
                    }
                    if !after.0.is_finite() || !after.1.is_finite() || !after.2.is_finite() {
                        println!("round {round} {zoom} {name}: camera not finite: {after:?}");
                        return false;
                    }
                    if moved < 1.0 || strokes >= 80 {
                        break;
                    }
                }
                let (x, y, d) = touch_cam(scene);
                let reached = (ex >= 0.0 || x <= x0 + 1.0) && (ex <= 0.0 || x >= x1 - 1.0) && (ey >= 0.0 || y <= y0 + 1.0) && (ey <= 0.0 || y >= y1 - 1.0);
                // In one gesture the fingers push on past the edge, then turn back a little:
                // the camera turns back with them at once.
                let start = [(cx - fh * 0.1 - mx * 0.5, cy - my * 0.5), (cx + fh * 0.1 - mx * 0.5, cy - my * 0.5)];
                let over = start.map(|p| (p.0 + mx * 1.5, p.1 + my * 1.5));
                let back = over.map(|p| (p.0 - mx * 0.3, p.1 - my * 0.3));
                let cams = touch_path(scene, touch, size, &[start, over, back], 10);
                let inward = ((cams[2].0 - cams[1].0) * -ex + (cams[2].1 - cams[1].1) * -ey) / len;
                if inward < 30.0 {
                    println!("round {round} {zoom} {name}: pushed past the edge, the fingers turned back and the camera did not ({inward:.0})");
                    ok = false;
                }
                // A pinch on past the zoom's end, then back a little: the zoom turns back.
                let (a0, a1, a2) = if out { (0.3, 0.02, 0.03) } else { (0.05, 0.45, 0.3) };
                let pair = |a: f32| [(cx - fh * a, cy), (cx + fh * a, cy)];
                let cams = touch_path(scene, touch, size, &[pair(a0), pair(a1), pair(a2)], 10);
                if (cams[2].2 - cams[1].2).abs() < 100.0 {
                    println!("round {round} {zoom} {name}: pinched past the zoom's end ({:.0}), the fingers turned back and the zoom did not ({:.0})", cams[1].2, cams[2].2);
                    ok = false;
                }
                // Back to where it was.
                let target = if out { war3::scene::TOUCH_ZOOM.1 } else { war3::scene::TOUCH_ZOOM.0 };
                for _ in 0..3 {
                    if (touch_cam(scene).2 - target).abs() > 1.0 {
                        pinch(scene, touch, out, false);
                    }
                }
                // A pinch there zooms, and the edge holds the camera within its margin.
                pinch(scene, touch, !out, false);
                let d2 = touch_cam(scene).2;
                pinch(scene, touch, out, true);
                let (x3, y3, d3) = touch_cam(scene);
                let m = war3::scene::TOUCH_ZOOM.1 / 3.0 + 1.0;
                let inside = x3 >= x0 - m && x3 <= x1 + m && y3 >= y0 - m && y3 <= y1 + m;
                let zoomed = (d2 - d).abs() > 100.0 && (d3 - d).abs() < 1.0;
                println!("round {round} {zoom} {name}: {strokes} strokes to ({x:.0}, {y:.0}) distance {d:.0}{}; pinch there {d2:.0} and back {d3:.0} at ({x3:.0}, {y3:.0})", if reached { "" } else { " NOT AT THE EDGE" });
                if !reached || !zoomed || !inside {
                    ok = false;
                }
            }
        }
    }
    ok
}

fn save_frame(device: &wgpu::Device, queue: &wgpu::Queue, scene: &mut war3::scene::Scene, assets: &mut war3::scene::Assets, color: &wgpu::Texture, cv: &wgpu::TextureView, dv: &wgpu::TextureView, (w, h): (u32, u32), path: &str) -> anyhow::Result<()> {
    let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    let mut enc = device.create_command_encoder(&Default::default());
    scene.render(device, queue, &mut enc, cv, dv, (w, h), assets);
    let stride = (w * 4).div_ceil(256) * 256;
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (stride * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    enc.copy_texture_to_buffer(
        color.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(h) },
        },
        size,
    );
    queue.submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely())?;
    let data = buf.slice(..).get_mapped_range().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for row in 0..h {
        let s = (row * stride) as usize;
        px.extend_from_slice(&data[s..s + (w * 4) as usize]);
    }
    for p in px.chunks_mut(4) {
        p[3] = 255;
    }
    image::save_buffer(path, &px, w, h, image::ExtendedColorType::Rgba8)?;
    Ok(())
}
