struct Globals {
    view_proj: mat4x4<f32>,
    light_dir: vec4<f32>,
    light_color: vec4<f32>,
    ambient: vec4<f32>,
    fog_color: vec4<f32>,
    fog: vec4<f32>,
    camera_pos: vec4<f32>,
    terrain_light_color: vec4<f32>,
    terrain_ambient: vec4<f32>,
    fow_extent: vec4<f32>,
    fow_terrain: vec4<f32>,
    fow_object: vec4<f32>,
    fow_masked_terrain: vec4<f32>,
    fow_masked_object: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(2) var fow_tex: texture_2d<f32>;
@group(0) @binding(3) var fow_samp: sampler;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) flags: u32,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    // The fog of war's light (x) and the distance fog's amount (y), at the corner.
    @location(2) shade: vec2<f32>,
    @location(3) @interpolate(flat) flags: u32,
};

// Direct3D's fog modes as game.dll sets them (style 0 linear from start to end, 1
// exponential, 2 squared exponential, by density): fog.z is the style + 1, fog.w the
// density.
fn fog_amount(d: f32) -> f32 {
    if (globals.fog.z > 2.5) {
        let e = d * globals.fog.w;
        return 1.0 - exp(-e * e);
    }
    if (globals.fog.z > 1.5) {
        return 1.0 - exp(-d * globals.fog.w);
    }
    return clamp((d - globals.fog.x) / max(globals.fog.y - globals.fog.x, 1.0), 0.0, 1.0);
}

@vertex
fn vs_main(v: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = globals.view_proj * vec4<f32>(v.pos, 1.0);
    out.uv = v.uv;
    out.color = v.color;
    out.flags = v.flags;
    // The fog of war and the distance fog are taken at the quad's corners (as Direct3D's
    // vertex fog the original draws with): a particle is small against either's change,
    // and a phone's fill rate goes on the pixels of thousands of overlapping quads (a
    // map's burning trees and torches: NightElfX01's opening, some 6000 a frame).
    var shade = vec2<f32>(1.0, 0.0);
    if (globals.fow_extent.z > 0.0) {
        let fuv = (v.pos.xy - globals.fow_extent.xy) / globals.fow_extent.zw;
        shade.x = clamp(textureSampleLevel(fow_tex, fow_samp, fuv, 0.0).r, 0.0, 1.0);
    }
    if (globals.fog.z > 0.0 && (v.flags & 1u) == 0u) {
        shade.y = fog_amount(distance(v.pos, globals.camera_pos.xyz));
    }
    out.shade = shade;
    return out;
}

/// flags: 1 unfogged, 2 alpha key, 4 additive (fog fades it out), 8 the color added by
/// the vertex alpha alone (the blend adds it whole).
@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var c = textureSample(tex, samp, in.uv) * in.color;
    if ((in.flags & 8u) != 0u) {
        c = vec4<f32>(c.rgb * in.color.a, 1.0);
    }
    if ((in.flags & 2u) != 0u && c.a < 0.75) {
        discard;
    }
    var fc = globals.fog_color.rgb;
    if ((in.flags & 4u) != 0u) {
        fc = vec3<f32>(0.0);
    }
    return vec4<f32>(mix(c.rgb * in.shade.x, fc, in.shade.y), c.a);
}
