//! Rendering for the Warcraft III port, built on wgpu.

pub mod anim;
pub mod camera;
pub mod decal;
pub mod dnc;
pub mod fog;
pub mod gpu;
pub mod lights;
pub mod model;
pub mod particles;
pub mod terrain;
pub mod texture;
pub mod ui;

pub use gpu::Gpu;

/// Counts of the frame's model drawing (`--perf-log`): draws, pipeline, texture and buffer
/// changes; taken and cleared by `take_counts`.
pub mod counts {
    use std::sync::atomic::{AtomicU32, Ordering};
    pub static DRAWS: AtomicU32 = AtomicU32::new(0);
    pub static PIPELINES: AtomicU32 = AtomicU32::new(0);
    pub static TEXTURES: AtomicU32 = AtomicU32::new(0);
    pub static BUFFERS: AtomicU32 = AtomicU32::new(0);

    pub fn add(c: &AtomicU32, n: u32) {
        c.fetch_add(n, Ordering::Relaxed);
    }

    pub fn take() -> [u32; 4] {
        [&DRAWS, &PIPELINES, &TEXTURES, &BUFFERS].map(|c| c.swap(0, Ordering::Relaxed))
    }
}
