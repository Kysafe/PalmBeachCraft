import bevy_render::view::View;
import package::shaders::cloud_volume::{cloud_density, cloud_shafts};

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

@fragment
fn integrate(in: FullscreenInput) -> VolumeOutput {
    let ndc = in.uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let depth = depth_at(in.uv);
    let endpoint = view.world_from_clip * vec4<f32>(ndc, max(depth, 0.000001), 1.0);
    let origin = view.world_position;
    let delta = endpoint.xyz / endpoint.w - origin;
    let ray = normalize(delta);
    let surface_distance = select(2200.0, length(delta), depth > 0.0);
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
    let hdr = textureLoad(scene, pixel(in.uv, textureDimensions(scene)), 0);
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
    return vec4<f32>(hdr.rgb * (1.0 - volume.a) + volume.rgb + shafts / max(shaft_total, 0.0001), hdr.a);
}
