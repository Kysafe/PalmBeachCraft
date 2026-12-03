import bevy_render::view::View;
import package::shaders::cloud_volume::{cloud_density, cloud_density_layer, cloud_shafts};

struct SkyUniform {
    sun_dir: vec4<f32>,
    horizon_color: vec4<f32>,
    zenith_color: vec4<f32>,
    time: f32,
    sun_factor: f32,
    storm: f32,
    enabled: u32,
    profile_level: u32,
    effects: u32,
    sunshafts_power: f32,
    sunshafts_samples: u32,
    sunshafts_blur: u32,
    cloud_shape: vec4<f32>,
    rt_cloud_layer: vec4<f32>,
    rt_cloud_quality: vec4<f32>,
}

struct FullscreenInput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}
@group(0) @binding(0) var scene_depth: texture_depth_2d;
@group(0) @binding(1) var<uniform> view: View;
@group(0) @binding(2) var<uniform> sky: SkyUniform;
@group(1) @binding(0) var low_volume: texture_2d<f32>;
@group(1) @binding(1) var scene: texture_2d<f32>;
@group(1) @binding(2) var low_shafts: texture_2d<f32>;
@group(1) @binding(3) var cloud_shadow: texture_2d<f32>;
@group(1) @binding(4) var current_volume: texture_2d<f32>;
@group(1) @binding(5) var previous_volume: texture_2d<f32>;
@group(1) @binding(6) var motion_vectors: texture_2d<f32>;

fn pixel(uv: vec2<f32>, size: vec2<u32>) -> vec2<i32> {
    return clamp(vec2<i32>(uv * vec2<f32>(size)), vec2<i32>(0), vec2<i32>(size) - 1);
}

fn depth_at(uv: vec2<f32>) -> f32 {
    // FSR expands the color buffer, but depth still occupies the main-pass viewport.
    let size = vec2<i32>(textureDimensions(scene_depth));
    let start = clamp(vec2<i32>(view.main_pass_viewport.xy), vec2<i32>(0), size - 1);
    let end = clamp(start + vec2<i32>(view.main_pass_viewport.zw) - 1, start, size - 1);
    let coord = vec2<i32>(floor(view.main_pass_viewport.xy + uv * view.main_pass_viewport.zw));
    return textureLoad(scene_depth, clamp(coord, start, end), 0);
}

struct VolumeOutput {
    @location(0) clouds: vec4<f32>,
    @location(1) shafts: vec4<f32>,
}

// Progressive 8x8 blue-noise rank tile; frame shifts decorrelate ray starts over time.
const BLUE_NOISE_8X8: array<u32, 64> = array<u32, 64>(
    11u, 42u, 4u, 38u, 9u, 62u, 7u, 52u,
    41u, 22u, 45u, 28u, 36u, 23u, 56u, 20u,
    2u, 54u, 14u, 60u, 0u, 44u, 15u, 53u,
    35u, 16u, 37u, 27u, 50u, 31u, 46u, 30u,
    8u, 61u, 6u, 57u, 13u, 32u, 5u, 49u,
    34u, 17u, 59u, 26u, 43u, 24u, 58u, 18u,
    1u, 51u, 12u, 47u, 3u, 48u, 10u, 39u,
    40u, 29u, 55u, 25u, 63u, 21u, 33u, 19u,
);

fn blue_noise_jitter(pixel: vec2<f32>, frame: f32) -> f32 {
    let frame_index = u32(frame);
    let p = vec2<u32>(pixel);
    let x = (p.x + frame_index * 3u) % 8u;
    let y = (p.y + frame_index * 5u) % 8u;
    return (f32(BLUE_NOISE_8X8[y * 8u + x]) + 0.5) / 64.0;
}

fn integrate_rt_clouds(origin: vec3<f32>, ray: vec3<f32>, surface_distance: f32,
    pixel_pos: vec2<f32>) -> VolumeOutput {
    let base_y = sky.rt_cloud_layer.x;
    let top_y = max(sky.rt_cloud_layer.y, base_y + 16.0);
    var entry = 0.0;
    var exit_distance = surface_distance;
    if abs(ray.y) <= 0.0001 {
        if origin.y < base_y || origin.y > top_y {
            return VolumeOutput(vec4<f32>(0.0), vec4<f32>(0.0));
        }
    } else {
        let a = (base_y - origin.y) / ray.y;
        let b = (top_y - origin.y) / ray.y;
        entry = max(min(a, b), 0.0);
        exit_distance = min(max(a, b), min(surface_distance, 2600.0));
    }
    if exit_distance <= entry {
        return VolumeOutput(vec4<f32>(0.0), vec4<f32>(0.0));
    }

    let steps = u32(clamp(sky.rt_cloud_quality.x, 8.0, 48.0));
    let nominal_step = (exit_distance - entry) / f32(steps);
    let jitter = blue_noise_jitter(pixel_pos, floor(sky.time * 30.0));
    var travel = entry + jitter * nominal_step;
    var transmittance = 1.0;
    var scattered = vec3<f32>(0.0);
    let sun = normalize(sky.sun_dir.xyz);
    let moon = sun.y < 0.0;
    let light_dir = select(sun, -sun, moon);
    let light_factor = select(sky.sun_factor, 1.0 - sky.sun_factor, moon);
    let controls = vec4<f32>(0.34, 0.30, sky.rt_cloud_layer.z, 0.48);
    for (var i = 0u; i < steps && travel < exit_distance; i++) {
        let ds = min(nominal_step, exit_distance - travel);
        let p = origin + ray * (travel + ds * 0.5);
        let density = cloud_density_layer(p, sky.time, controls, base_y, top_y, sky.rt_cloud_layer.w);
        if density < 0.012 {
            // Empty space is cheap: jump over two nominal samples. Density regions keep the fine step.
            travel += ds * 2.5;
            i += 1u;
            continue;
        }

        let sun_probe = cloud_density_layer(p + light_dir * 18.0, sky.time, controls,
            base_y, top_y, sky.rt_cloud_layer.w);
        let sun_transmittance = exp(-(density + sun_probe * 0.7) * 1.35);
        let optical_depth = density * ds * 0.052;
        let alpha = 1.0 - exp(-optical_depth);
        let alignment = max(dot(ray, light_dir), 0.0);
        let silver_lining = pow(alignment, 32.0) * (1.0 - sun_transmittance) * 1.8;
        let multiple_scattering = 1.0 + (1.0 - sun_transmittance) * 0.55;
        let ambient = mix(vec3<f32>(0.12, 0.15, 0.22), sky.horizon_color.rgb, 0.45);
        let direct = vec3<f32>(1.0, 0.84, 0.66) * sun_transmittance * (0.25 + pow(alignment, 6.0));
        let lighting = ambient + direct * light_factor * multiple_scattering
            + vec3<f32>(1.0, 0.72, 0.46) * silver_lining * light_factor;
        scattered += transmittance * alpha * lighting;
        transmittance *= exp(-optical_depth);
        if transmittance < 0.01 { break; }
        travel += ds;
    }
    return VolumeOutput(vec4<f32>(scattered, 1.0 - transmittance), vec4<f32>(0.0));
}

@fragment
fn cloud_shadow_map(in: FullscreenInput) -> @location(0) vec4<f32> {
    if sky.rt_cloud_quality.z < 0.5 || sky.rt_cloud_quality.y <= 0.0 {
        return vec4<f32>(1.0);
    }
    let extent = max(sky.rt_cloud_quality.w, 64.0);
    let ground_xz = view.world_position.xz + (in.uv - vec2<f32>(0.5)) * extent;
    let sun = normalize(sky.sun_dir.xyz);
    let light_dir = select(sun, -sun, sun.y < 0.0);
    if light_dir.y < 0.025 {
        return vec4<f32>(1.0);
    }
    let base_y = sky.rt_cloud_layer.x;
    let top_y = max(sky.rt_cloud_layer.y, base_y + 16.0);
    let mid_y = (base_y + top_y) * 0.5;
    let travel = (mid_y - 64.0) / light_dir.y;
    let cloud_xz = ground_xz + light_dir.xz * travel;
    let controls = vec4<f32>(0.34, 0.30, sky.rt_cloud_layer.z, 0.48);
    let low = cloud_density_layer(vec3<f32>(cloud_xz.x, base_y + (top_y - base_y) * 0.28, cloud_xz.y),
        sky.time, controls, base_y, top_y, sky.rt_cloud_layer.w);
    let high = cloud_density_layer(vec3<f32>(cloud_xz.x, base_y + (top_y - base_y) * 0.72, cloud_xz.y),
        sky.time, controls, base_y, top_y, sky.rt_cloud_layer.w);
    let optical_depth = (low + high) * (top_y - base_y) * 0.5 / max(light_dir.y, 0.10) * 0.008;
    let transmittance = exp(-optical_depth);
    return vec4<f32>(transmittance, transmittance, transmittance, 1.0);
}

@fragment
fn temporal_reproject(in: FullscreenInput) -> @location(0) vec4<f32> {
    let current_size = textureDimensions(current_volume);
    let p = pixel(in.uv, current_size);
    let current = textureLoad(current_volume, p, 0);
    let mv_size = textureDimensions(motion_vectors);
    let mv = textureLoad(motion_vectors, pixel(in.uv, mv_size), 0).xy;
    // Bevy motion vectors are in NDC units; convert to normalized UV displacement.
    let previous_uv = in.uv - mv * 0.5;
    if any(previous_uv < vec2<f32>(0.0)) || any(previous_uv > vec2<f32>(1.0)) {
        return current;
    }
    let old = textureLoad(previous_volume, pixel(previous_uv, textureDimensions(previous_volume)), 0);
    let motion = length(mv);
    let agreement = 1.0 - smoothstep(0.06, 0.20, abs(current.a - old.a));
    let history_weight = 0.86 * agreement * (1.0 - smoothstep(0.12, 0.65, motion));
    return mix(current, old, history_weight);
}

@fragment
fn integrate(in: FullscreenInput) -> VolumeOutput {
    let ndc = in.uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let depth = depth_at(in.uv);
    let endpoint = view.world_from_clip * vec4<f32>(ndc, max(depth, 0.000001), 1.0);
    let origin = view.world_position;
    let delta = endpoint.xyz / endpoint.w - origin;
    let ray = normalize(delta);
    let surface_distance = select(2200.0, length(delta), depth > 0.0);
    if sky.rt_cloud_quality.z > 0.5 {
        return integrate_rt_clouds(origin, ray, surface_distance, in.position.xy);
    }
    let sun_dir = normalize(sky.sun_dir.xyz);
    let sun_dot = max(dot(ray, sun_dir), 0.0);
    let golden = clamp(1.0 - abs(sky.sun_factor - 0.55) * 3.5, 0.0, 1.0);
    let glow_tint = mix(vec3<f32>(1.0, 0.85, 0.65), vec3<f32>(1.0, 0.52, 0.22), golden);
    var volume = vec4<f32>(0.0);
    // Integrate extinction and sunlight through a world-space cloud slab.
    if (sky.effects & 1u) != 0u && sky.profile_level >= 1u && abs(ray.y) > 0.015 {
        let a = (160.0 - origin.y) / ray.y;
        let b = (220.0 - origin.y) / ray.y;
        let entry = max(min(a, b), 0.0);
        let exit_distance = min(max(a, b), min(2200.0, surface_distance));
        if exit_distance > entry {
            let steps = select(36u, 56u, sky.profile_level >= 2u);
            let step_size = (exit_distance - entry) / f32(steps);
            var transmittance = 1.0;
            var scattered = vec3<f32>(0.0);
            for (var i = 0u; i < steps; i++) {
                let p = origin + ray * (entry + (f32(i) + 0.5) * step_size);
                let density = cloud_density(p, sky.time, sky.cloud_shape);
                if density > 0.001 {
                    // Estimate local extinction with one probe toward the sun.
                    let sun_density = cloud_density(p + sun_dir * 17.0, sky.time, sky.cloud_shape);
                    let direct = exp(-(density * 0.7 + sun_density) * 2.1);
                    let overcast_sun = sky.sun_factor * (1.0 - sky.storm * 0.84);
                    let storm_cloud = mix(vec3<f32>(0.035, 0.045, 0.060),
                        vec3<f32>(0.14, 0.17, 0.21), overcast_sun);
                    let lighting = mix(storm_cloud,
                        vec3<f32>(0.35, 0.43, 0.55) + glow_tint * direct * (0.8 + pow(sun_dot, 8.0)), overcast_sun);
                    let alpha = 1.0 - exp(-density * step_size * 0.065);
                    // Haze between the camera and this part of the cloud.
                    let travel = entry + (f32(i) + 0.5) * step_size;
                    let haze_distance = travel * 0.0014;
                    let visibility = select(1.0, exp(-haze_distance * haze_distance), (sky.effects & 8u) != 0u);
                    let fogged_light = mix(sky.horizon_color.rgb, lighting, visibility);
                    scattered += transmittance * alpha * fogged_light;
                    transmittance *= 1.0 - alpha;
                    if transmittance < 0.015 { break; }
                }
            }
            volume = vec4<f32>(scattered, 1.0 - transmittance);
        }
    }


    var shafts = vec3<f32>(0.0);
    if (sky.effects & 131073u) == 131073u {
        shafts = cloud_shafts(origin, ray, surface_distance, sun_dir, sky.sun_factor, sky.time, sky.sunshafts_samples, sky.cloud_shape);
    }
    return VolumeOutput(volume, vec4<f32>(shafts * sky.sunshafts_power, 0.0));
}

@fragment
fn composite(in: FullscreenInput) -> @location(0) vec4<f32> {
    var hdr = textureLoad(scene, pixel(in.uv, textureDimensions(scene)), 0);
    let uv = clamp(in.uv, vec2<f32>(0.0), vec2<f32>(0.999999));
    let size = textureDimensions(low_volume);
    let low_pos = uv * vec2<f32>(size) - 0.5;
    let center = vec2<i32>(floor(low_pos + 0.5));
    let depth = depth_at(uv);
    var volume = vec4<f32>(0.0);
    var total = 0.0;
    var shafts = vec3<f32>(0.0);
    var shaft_total = 0.0;
    let enable_shafts = (sky.effects & 131073u) == 131073u;
    // Joint bilateral blur and upsample. Reject samples from the other side of a silhouette.
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let p = clamp(center + vec2<i32>(x, y), vec2<i32>(0), vec2<i32>(size) - 1);
            let sample_uv = (vec2<f32>(p) + 0.5) / vec2<f32>(size);
            let sample_depth = depth_at(sample_uv);
            if (depth <= 0.0) != (sample_depth <= 0.0) { continue; }
            let relative_depth = abs(depth - sample_depth) / max(max(depth, sample_depth), 0.000001);
            let delta = vec2<f32>(p) - low_pos;
            let weight = exp(-dot(delta, delta) * 0.8) * (1.0 - smoothstep(0.025, 0.18, relative_depth));
            volume += textureLoad(low_volume, p, 0) * weight;
            total += weight;
            if enable_shafts && sky.sunshafts_blur > 0u {
                let blur = f32(sky.sunshafts_blur);
                let spatial = exp(-dot(delta, delta) * (3.2 / (blur * blur)));
                let shaft_weight = spatial * (1.0 - smoothstep(0.025, 0.18, relative_depth));
                shafts += textureLoad(low_shafts, p, 0).rgb * shaft_weight;
                shaft_total += shaft_weight;
            }
        }
    }
    volume /= max(total, 0.0001);
    if enable_shafts && sky.sunshafts_blur == 0u {
        let p = clamp(center, vec2<i32>(0), vec2<i32>(size) - 1);
        let nearest_depth = depth_at((vec2<f32>(p) + 0.5) / vec2<f32>(size));
        let relative = abs(depth - nearest_depth) / max(max(depth, nearest_depth), 0.000001);
        if relative < 0.18 {
            shafts = textureLoad(low_shafts, p, 0).rgb;
            shaft_total = 1.0;
        }
    }
    if sky.rt_cloud_quality.z > 0.5 && depth > 0.0 {
        let world_clip = view.world_from_clip * vec4<f32>(
            in.uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), max(depth, 0.000001), 1.0);
        let world = world_clip.xyz / world_clip.w;
        let extent = max(sky.rt_cloud_quality.w, 64.0);
        let shadow_uv = (world.xz - view.world_position.xz) / extent + vec2<f32>(0.5);
        if all(shadow_uv >= vec2<f32>(0.0)) && all(shadow_uv <= vec2<f32>(1.0)) {
            let shadow_size = textureDimensions(cloud_shadow);
            let shadow_pos = shadow_uv * vec2<f32>(shadow_size) - 0.5;
            let shadow_base = vec2<i32>(floor(shadow_pos));
            let f = fract(shadow_pos);
            let hi = vec2<i32>(shadow_size) - 1;
            let s00 = textureLoad(cloud_shadow, clamp(shadow_base, vec2<i32>(0), hi), 0).r;
            let s10 = textureLoad(cloud_shadow, clamp(shadow_base + vec2<i32>(1, 0), vec2<i32>(0), hi), 0).r;
            let s01 = textureLoad(cloud_shadow, clamp(shadow_base + vec2<i32>(0, 1), vec2<i32>(0), hi), 0).r;
            let s11 = textureLoad(cloud_shadow, clamp(shadow_base + vec2<i32>(1, 1), vec2<i32>(0), hi), 0).r;
            let transmittance = mix(mix(s00, s10, f.x), mix(s01, s11, f.x), f.y);
            let moon = sky.sun_dir.y < 0.0;
            let direct_light = select(sky.sun_factor, 1.0 - sky.sun_factor, moon);
            let direct_shadow = (1.0 - transmittance) * sky.rt_cloud_quality.y * direct_light;
            // Solari does not expose a direct-light buffer here; approximate direct attenuation
            // while retaining a fixed ambient contribution. This is a screen-space compromise.
            let ambient_floor = hdr.rgb * 0.24;
            hdr = vec4<f32>(ambient_floor + (hdr.rgb - ambient_floor) * (1.0 - direct_shadow), hdr.a);
        }
    }
    return vec4<f32>(hdr.rgb * (1.0 - volume.a) + volume.rgb + shafts / max(shaft_total, 0.0001), hdr.a);
}
