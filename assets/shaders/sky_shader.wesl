import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::view;

struct SkyUniform {
    sun_dir: vec4<f32>,
    horizon_color: vec4<f32>,
    zenith_color: vec4<f32>,
    time: f32,
    sun_factor: f32,
    storm: f32,
    lightning: f32,
    wetness: f32,
    rain: f32,
    rt_mode: u32,
    classic_clouds: u32,
    enabled: u32,
    profile_level: u32,
    effects: u32,
    sunshafts_power: f32,
    sunshafts_samples: u32,
    sunshafts_blur: u32,
    cloud_shape: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0)
var<uniform> sky: SkyUniform;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var star_map: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var star_sampler: sampler;

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    // For a sky dome centered at camera, world_normal points radially.
    let ray = normalize(in.world_normal);
    let up = clamp(ray.y, -1.0, 1.0);

    // 1. Horizon -> Zenith gradient
    let h_factor = pow(1.0 - clamp(up, 0.0, 1.0), 2.6);
    var col = mix(sky.zenith_color.rgb, sky.horizon_color.rgb, h_factor);

    if sky.lightning > 0.001 {
        col += vec3<f32>(0.62, 0.70, 1.0) * sky.lightning * (0.30 + 0.70 * h_factor);
    }

    if sky.enabled == 0u {
        return vec4<f32>(col, 1.0);
    }

    let sun_dir = normalize(sky.sun_dir.xyz);
    let sun_dot = max(dot(ray, sun_dir), 0.0);

    // 2. Golden-hour horizon glow near the sun
    let weather_sun = sky.sun_factor * (1.0 - sky.storm * 0.82);
    let golden = clamp(1.0 - abs(sky.sun_factor - 0.55) * 3.5, 0.0, 1.0);
    let glow_tint = mix(vec3<f32>(1.0, 0.85, 0.65), vec3<f32>(1.0, 0.52, 0.22), golden);
    if (sky.effects & 4u) != 0u {
    col += glow_tint * pow(sun_dot, 8.0) * (0.28 + 0.35 * golden) * weather_sun;

    // 3. Sun disc + corona (bright enough for Bloom to catch!)
    let sun_disc = smoothstep(0.9985, 0.9994, sun_dot);
    let sun_corona = pow(sun_dot, 96.0) * 0.85;
    let sun_vis = smoothstep(-0.08, 0.08, sun_dir.y) * (1.0 - sky.storm * 0.92);
    col += vec3<f32>(2.4, 2.1, 1.6) * sun_disc * sun_vis;
    col += glow_tint * sun_corona * sun_vis;

    }

    // 4. Moon & Stars at night
    let night_vis = clamp(1.0 - sky.sun_factor * 2.2, 0.0, 1.0) * (1.0 - sky.storm * 0.48);
    if night_vis > 0.01 && up > -0.05 {
        if (sky.effects & 4u) != 0u {
        let moon_dir = -sun_dir;
        let moon_dot = max(dot(ray, moon_dir), 0.0);
        let moon_disc = smoothstep(0.9987, 0.9993, moon_dot);
        let moon_glow = pow(moon_dot, 48.0) * 0.16;
        col += vec3<f32>(0.85, 0.92, 1.1) * (moon_disc * 1.1 + moon_glow) * night_vis;

        }
        if (sky.effects & 2u) != 0u {
        // Equirectangular HDR map: longitude wraps, latitude clamps at the poles.
        let star_uv = vec2<f32>(atan2(ray.z, ray.x) / 6.28318530718 + 0.5,
            acos(clamp(ray.y, -1.0, 1.0)) / 3.14159265359);
        let stars = textureSampleLevel(star_map, star_sampler, star_uv, 0.0).rgb;
        col += stars * night_vis * smoothstep(-0.02, 0.12, up);
        }

    }

    return vec4<f32>(col, 1.0);
}
