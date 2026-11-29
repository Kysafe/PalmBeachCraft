import bevy_pbr::render::forward_io::VertexOutput;

struct SkyUniform {
    sun_dir: vec4<f32>,
    horizon_color: vec4<f32>,
    zenith_color: vec4<f32>,
    time: f32,
    sun_factor: f32,
    enabled: u32,
    profile_level: u32,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0)
var<uniform> sky: SkyUniform;

fn hash21(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm_clouds(p: vec2<f32>) -> f32 {
    var v = 0.0;
    var a = 0.5;
    var q = p;
    for (var i = 0; i < 4; i = i + 1) {
        v += a * value_noise(q);
        q = q * 2.03 + vec2<f32>(17.1, 31.7);
        a *= 0.5;
    }
    return v;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    // Direction from camera center to sky dome vertex
    let dir = normalize(in.world_position.xyz - in.world_normal * 0.0);
    // For a sky dome centered at camera, world_normal (inward or outward) points radially.
    // Using normalize(in.world_normal) gives exact unit direction independent of camera pos!
    let ray = normalize(in.world_normal);
    let up = clamp(ray.y, -1.0, 1.0);

    // 1. Horizon -> Zenith gradient
    let h_factor = pow(1.0 - clamp(up, 0.0, 1.0), 2.6);
    var col = mix(sky.zenith_color.rgb, sky.horizon_color.rgb, h_factor);

    if sky.enabled == 0u {
        return vec4<f32>(col, 1.0);
    }

    let sun_dir = normalize(sky.sun_dir.xyz);
    let sun_dot = max(dot(ray, sun_dir), 0.0);

    // 2. Golden-hour horizon glow near the sun
    let golden = clamp(1.0 - abs(sky.sun_factor - 0.25) * 3.8, 0.0, 1.0);
    let glow_tint = mix(vec3<f32>(1.0, 0.85, 0.65), vec3<f32>(1.0, 0.52, 0.22), golden);
    col += glow_tint * pow(sun_dot, 8.0) * (0.28 + 0.35 * golden) * sky.sun_factor;

    // 3. Sun disc + corona (bright enough for Bloom to catch!)
    let sun_disc = smoothstep(0.9985, 0.9994, sun_dot);
    let sun_corona = pow(sun_dot, 96.0) * 0.85;
    let sun_vis = smoothstep(-0.08, 0.08, sun_dir.y);
    col += vec3<f32>(2.4, 2.1, 1.6) * sun_disc * sun_vis;
    col += glow_tint * sun_corona * sun_vis;

    // 4. Moon & Stars at night
    let night_vis = clamp(1.0 - sky.sun_factor * 2.2, 0.0, 1.0);
    if night_vis > 0.01 && up > -0.05 {
        let moon_dir = -sun_dir;
        let moon_dot = max(dot(ray, moon_dir), 0.0);
        let moon_disc = smoothstep(0.9987, 0.9993, moon_dot);
        let moon_glow = pow(moon_dot, 48.0) * 0.16;
        col += vec3<f32>(0.85, 0.92, 1.1) * (moon_disc * 1.1 + moon_glow) * night_vis;

        // Stars
        let star_uv = ray.xz / (max(ray.y, 0.05) + 0.35) * 42.0;
        let cell = floor(star_uv);
        let rnd = hash21(cell);
        if rnd > 0.988 {
            let twinkle = 0.65 + 0.35 * sin(sky.time * 2.4 + rnd * 100.0);
            let center_dist = length(fract(star_uv) - 0.5);
            let star = smoothstep(0.32, 0.04, center_dist) * twinkle;
            col += vec3<f32>(0.9, 0.94, 1.0) * star * night_vis * smoothstep(0.0, 0.25, up);
        }
    }

    // 5. Procedural Clouds (Medium/High/Ultra)
    if sky.profile_level >= 1u && up > 0.02 {
        let cloud_plane = ray.xz / (up + 0.16);
        let wind = vec2<f32>(sky.time * 0.012, sky.time * 0.005);
        let n1 = fbm_clouds(cloud_plane * 0.9 + wind);
        let n2 = fbm_clouds(cloud_plane * 2.1 - wind * 0.6);
        let density = n1 * 0.72 + n2 * 0.28;

        let cov = smoothstep(0.50, 0.78, density);
        let horizon_fade = smoothstep(0.02, 0.22, up);
        let cloud_alpha = cov * horizon_fade * 0.85;

        let cloud_lit = mix(
            vec3<f32>(0.18, 0.22, 0.32),
            vec3<f32>(0.98, 0.98, 1.0) + glow_tint * pow(sun_dot, 4.0) * 0.35,
            sky.sun_factor,
        );
        // Subtle self-shadowing inside thicker clouds
        let cloud_shade = mix(cloud_lit * 0.78, cloud_lit, smoothstep(0.45, 0.72, n2));
        col = mix(col, cloud_shade, cloud_alpha);
    }

    return vec4<f32>(col, 1.0);
}
