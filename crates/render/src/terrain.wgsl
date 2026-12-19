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
    /// Fog of war grid: origin xy and size zw in world units; z of 0 disables it.
    fow_extent: vec4<f32>,
    /// [FogOfWar] FoggedTerrain and FoggedObject (rgb, alpha).
    fow_terrain: vec4<f32>,
    fow_object: vec4<f32>,
    fow_masked_terrain: vec4<f32>,
    fow_masked_object: vec4<f32>,
    water_tint: vec4<f32>,
    /// The light grid's first cell and its size in cells (zero: no grid).
    light_grid: vec4<f32>,
    fow_boundary_terrain: vec4<f32>,
    fow_fogged_boundary_terrain: vec4<f32>,
    fow_boundary_object: vec4<f32>,
    fow_fogged_boundary_object: vec4<f32>,
};

struct Light {
    pos: vec4<f32>,
    diffuse: vec4<f32>,
    ambient: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<uniform> extent: vec4<f32>;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;
@group(2) @binding(0) var shadow_tex: texture_2d<f32>;
@group(2) @binding(1) var shadow_samp: sampler;
@group(0) @binding(2) var fow_tex: texture_2d<f32>;
@group(0) @binding(3) var fow_samp: sampler;
@group(0) @binding(4) var<storage, read> lights: array<Light>;
@group(0) @binding(6) var deform_tex: texture_2d<f32>;
/// x: whether the water moves with the deformations (SetWaterDeforms).
@group(0) @binding(7) var<uniform> deform_params: vec4<f32>;
@group(0) @binding(5) var<storage, read> light_cells: array<u32>;

// The lights of the cell the ground is in (see lights.rs, and the model shader).
fn lighting(n: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let sun = globals.terrain_ambient.rgb + globals.terrain_light_color.rgb * max(dot(n, -normalize(globals.light_dir.xyz)), 0.0);
    let g = globals.light_grid;
    let ci = floor((world.xy + vec2<f32>(512.0)) / 1024.0) - g.xy;
    if (g.z <= 0.0 || ci.x < 0.0 || ci.y < 0.0 || ci.x >= g.z || ci.y >= g.w) {
        return clamp(sun, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    let cell = u32(ci.y) * u32(g.z) + u32(ci.x);
    var sum = vec3<f32>(0.0);
    for (var k = 0u; k < 8u; k++) {
        let i = light_cells[cell * 8u + k];
        if (i == 0xffffffffu) {
            break;
        }
        if (i == 0xfffffffeu) {
            sum += sun;
            continue;
        }
        let l = lights[i];
        if (l.pos.w < 0.5) {
            sum += l.ambient.rgb + l.diffuse.rgb * max(dot(n, -normalize(l.pos.xyz)), 0.0);
            continue;
        }
        let d = l.pos.xyz - world;
        let dist = length(d);
        if (dist < 10000.0) {
            let att = 1.0 / (1.0 + 0.0005 * dist * dist);
            sum += (l.ambient.rgb + l.diffuse.rgb * max(dot(n, d / max(dist, 0.001)), 0.0)) * att;
        }
    }
    return clamp(sum, vec3<f32>(0.0), vec3<f32>(1.0));
}

/// Fog of war over terrain: fogged cells blend toward FoggedTerrain by its alpha, masked
/// cells toward the masked color by its.  The texture holds 255 visible, 128 fogged, and 0
/// masked.
fn fow(c: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    if (globals.fow_extent.z <= 0.0) {
        return c;
    }
    let fuv = (world.xy - globals.fow_extent.xy) / globals.fow_extent.zw;
    let s = textureSample(fow_tex, fow_samp, fuv);
    let v = s.r;
    let fogged = mix(c, globals.fow_terrain.rgb, globals.fow_terrain.a);
    let masked = mix(c, globals.fow_masked_terrain.rgb, globals.fow_masked_terrain.a);
    let inside = mix(mix(masked, fogged, clamp(v / 0.5, 0.0, 1.0)), c, clamp(v * 2.0 - 1.0, 0.0, 1.0));
    // The world's boundary ramps through its own colors (FUN_6f747700's tables 1 and 3).
    let b_fogged = mix(c, globals.fow_fogged_boundary_terrain.rgb, globals.fow_fogged_boundary_terrain.a);
    let b_seen = mix(c, globals.fow_boundary_terrain.rgb, globals.fow_boundary_terrain.a);
    let edge = mix(mix(masked, b_fogged, clamp(v / 0.5, 0.0, 1.0)), b_seen, clamp(v * 2.0 - 1.0, 0.0, 1.0));
    return mix(inside, edge, s.g);
}

/// Darkening applied by the map's baked shadows: the alpha of UI\MiscData.txt
/// [FogOfWar] ShadowImageColor (170 of 255).
const SHADOW_STRENGTH: f32 = 0.6667;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) world: vec3<f32>,
    // The ground's light and the distance fog's amount, at the vertex (as the original's
    // Direct3D fixed function lights and fogs it): per pixel, eight lights a cell over
    // each of the ground's blended layers held a Snapdragon 835 at 12 fps on
    // NightElfX01's torch-lit night (35 without the ground).
    @location(4) lit: vec3<f32>,
    @location(5) fog: f32,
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

/// The terrain deformations' change in height at a world point, between its corners.
fn deform_at(p: vec2<f32>) -> f32 {
    let size = vec2<i32>(textureDimensions(deform_tex));
    let f = clamp((p - extent.xy) / 128.0, vec2<f32>(0.0), vec2<f32>(size - vec2<i32>(1)));
    let i = vec2<i32>(floor(f));
    let t = f - vec2<f32>(i);
    let j = min(i + vec2<i32>(1), size - vec2<i32>(1));
    let a = mix(textureLoad(deform_tex, i, 0).r, textureLoad(deform_tex, vec2<i32>(j.x, i.y), 0).r, t.x);
    let b = mix(textureLoad(deform_tex, vec2<i32>(i.x, j.y), 0).r, textureLoad(deform_tex, j, 0).r, t.x);
    return mix(a, b, t.y);
}

fn deformed(v: VsIn) -> VsOut {
    var out: VsOut;
    let d = deform_at(v.pos.xy);
    var pos = v.pos;
    var normal = v.normal;
    if (d != 0.0 || deform_at(v.pos.xy + vec2<f32>(64.0, 0.0)) != 0.0 || deform_at(v.pos.xy + vec2<f32>(0.0, 64.0)) != 0.0) {
        pos.z = pos.z + d;
        // The surface's slope gains the deformation's.
        let ddx = (deform_at(v.pos.xy + vec2<f32>(64.0, 0.0)) - deform_at(v.pos.xy - vec2<f32>(64.0, 0.0))) / 128.0;
        let ddy = (deform_at(v.pos.xy + vec2<f32>(0.0, 64.0)) - deform_at(v.pos.xy - vec2<f32>(0.0, 64.0))) / 128.0;
        normal = normalize(normal / max(normal.z, 0.05) - vec3<f32>(ddx, ddy, 0.0));
    }
    out.clip = globals.view_proj * vec4<f32>(pos, 1.0);
    out.uv = v.uv;
    out.normal = normal;
    out.color = v.color;
    out.world = pos;
    return out;
}

fn distance_fog(world: vec3<f32>) -> f32 {
    if (globals.fog.z <= 0.0) {
        return 0.0;
    }
    return fog_amount(distance(world, globals.camera_pos.xyz));
}

@vertex
fn vs_main(v: VsIn) -> VsOut {
    var out = deformed(v);
    out.lit = lighting(normalize(out.normal), out.world);
    out.fog = distance_fog(out.world);
    return out;
}

/// Water moves with the deformations only under SetWaterDeforms (FUN_6f74ced0).
@vertex
fn vs_water(v: VsIn) -> VsOut {
    var out: VsOut;
    if (deform_params.x != 0.0) {
        out = deformed(v);
    } else {
        out.clip = globals.view_proj * vec4<f32>(v.pos, 1.0);
        out.uv = v.uv;
        out.normal = v.normal;
        out.color = v.color;
        out.world = v.pos;
    }
    out.lit = vec3<f32>(1.0);
    out.fog = distance_fog(out.world);
    return out;
}

fn fog(c: vec3<f32>, amount: f32) -> vec3<f32> {
    return mix(c, globals.fog_color.rgb, amount);
}

@fragment
fn fs_ground(in: VsOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, in.uv);
    var lit = in.lit;
    let suv = (in.world.xy - extent.xy) / extent.zw;
    // Rows run south to north.
    let shadow = textureSample(shadow_tex, shadow_samp, suv).r;
    lit = lit * (1.0 - shadow * SHADOW_STRENGTH);
    return vec4<f32>(fog(fow(t.rgb * lit, in.world), in.fog), t.a);
}

@fragment
fn fs_water(in: VsOut) -> @location(0) vec4<f32> {
    let tx = textureSample(tex, samp, in.uv);
    // Its color, Water.slk's by depth times the water's tint, is lit as a vertex color
    // is, then held to one, and the texture modulated by it.  Water whose row asks for
    // lighting carries an up normal and takes the units' day and night light, its
    // ambient and its sun, unclamped before the color (measured with Water.slk white:
    // a tint of 128 shows 0.71 of the texture under Dalaran's light at 8.87 and 0.53
    // under Lordaeron's at noon, as the units' lights there, 1.41 and 1.05, give, and
    // a tint of 255 the texture itself); other water carries none.
    var c = in.color.rgb * globals.water_tint.rgb;
    if (length(in.normal) > 0.5) {
        let n = normalize(in.normal);
        c = c * (globals.ambient.rgb + globals.light_color.rgb * max(dot(n, -normalize(globals.light_dir.xyz)), 0.0));
    }
    let rgb = tx.rgb * clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(fog(fow(rgb, in.world), in.fog), tx.a * in.color.a * globals.water_tint.a);
}
