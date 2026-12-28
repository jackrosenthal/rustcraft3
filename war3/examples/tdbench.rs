//! Times a level of Mafarazzo TD: jumps to it, then plays it, reporting where each game
//! second's real time goes (the step, the scene's syncing, and the drawing).
//!
//! tdbench <game dir> <map> [level] [seconds] [towers]
//! (W3PROF=1 breaks the step down; W3BENCH_NODRAW leaves the drawing out.)
use std::path::Path;
use std::time::Instant;

use w3_jass::Value;
use war3::data::GameData;
use war3::scene::{Assets, Scene};

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("error")).init();
    let a: Vec<String> = std::env::args().collect();
    let num = |k: usize, d: usize| a.get(k).and_then(|s| s.parse().ok()).unwrap_or(d);
    let (level, secs, towers) = (num(3, 10), num(4, 30), num(5, 0));
    let (w, h) = (1920u32, 1080u32);
    let data = GameData::open(Path::new(&a[1]), false)?;
    data.setup_seed.set(0x1234);
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    desc.backends = wgpu::Backends::PRIMARY.with_env();
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() }))?;
    println!("adapter {}", adapter.get_info().name);
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut assets = Assets::new(&device, &queue, &data);
    let aspect = w as f32 / h as f32;
    let mut scene = Scene::load(&device, &queue, format, &data, &mut assets, Path::new(&a[2]), aspect, None, None, None, None)?;
    let texture = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let color = texture(format, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
    let depth = texture(w3_render::gpu::DEPTH_FORMAT, wgpu::TextureUsages::RENDER_ATTACHMENT);
    let (cv, dv) = (color.create_view(&Default::default()), depth.create_view(&Default::default()));
    let draw = std::env::var_os("W3BENCH_NODRAW").is_none();
    const DT: f32 = 1.0 / 60.0;
    // Past the map's setup, then to the level: its New Round timer goes off next.
    for _ in 0..(19.0 / DT) as usize {
        scene.update(DT);
    }
    let g = scene.game.as_mut().unwrap();
    g.vm.set_global("udg_Level", Value::Int(level as i32 - 1));
    g.vm.set_global("udg_Lives", Value::Int(100_000));
    let center = {
        let p = g.world.start_of(0);
        g.world.camera.pan_to(p.0, p.1, 0.0);
        p
    };
    // Guard towers about the first player's start, to shoot at what comes by.
    let id = w3_game::objects::id_from_str("hgtw");
    let mut made = 0;
    'place: for r in 0..30i32 {
        for (dx, dy) in (-r..=r).flat_map(|x| (-r..=r).map(move |y| (x, y))).filter(|(x, y)| x.abs().max(y.abs()) == r) {
            if made >= towers {
                break 'place;
            }
            let (x, y) = g.world.snap_placement(id, center.0 + dx as f32 * 192.0, center.1 + dy as f32 * 192.0);
            if g.world.can_place(id, x, y) {
                w3_game::natives::units::create_unit(&mut g.world, 0, id, x, y, 270.0);
                made += 1;
            }
        }
    }
    println!("{made} towers, level {level}");
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    for s in 0..secs {
        let (mut step, mut sync, mut render, mut gpu, mut worst) = (0.0, 0.0, 0.0, 0.0, 0.0f64);
        for _ in 0..(1.0 / DT).round() as usize {
            let t = Instant::now();
            scene.update(DT);
            let u = ms(t);
            step += u;
            worst = worst.max(u);
            if !draw {
                continue;
            }
            let t = Instant::now();
            scene.update_menu(&assets.frames, aspect);
            scene.sync_hud(&assets.frames, aspect);
            scene.sync_units(&device, &queue, &mut assets);
            scene.sync_destructables(&device, &queue, &mut assets);
            scene.sync_items(&device, &queue, &mut assets);
            sync += ms(t);
            let t = Instant::now();
            let mut enc = device.create_command_encoder(&Default::default());
            scene.render(&device, &queue, &mut enc, &cv, &dv, (w, h), &mut assets);
            queue.submit([enc.finish()]);
            render += ms(t);
            let t = Instant::now();
            device.poll(wgpu::PollType::wait_indefinitely())?;
            gpu += ms(t);
        }
        let g = scene.game.as_ref().unwrap();
        let units = g.world.unit_order.len();
        let dead = g.world.unit_order.iter().filter(|&&h| g.world.unit(h).is_some_and(|u| u.dead)).count();
        // Everything's place and life, to tell a change in what the game does.
        let places = g.world.unit_order.iter().filter_map(|&h| g.world.unit(h)).flat_map(|u| [u.x, u.y, u.facing, u.life]).fold(0xcbf29ce484222325u64, |a, v| (a ^ v.to_bits() as u64).wrapping_mul(0x100000001b3));
        println!("{s:3}s t {:6.1} units {units:5} dead {dead:4} | ms per second: step {step:7.0} (worst {worst:6.0}) sync {sync:6.0} render {render:6.0} gpu {gpu:6.0} | keepalive {:08x} places {places:016x}", g.world.time, g.world.keepalive());
    }
    Ok(())
}
