import bevy_pbr::render::pbr_types;
import bevy_pbr::render::pbr_bindings;
import bevy_pbr::render::pbr_functions::alpha_discard;
import bevy_pbr::render::pbr_fragment::pbr_input_from_standard_material;
import bevy_pbr::render::forward_io::{VertexOutput, FragmentOutput};
import bevy_pbr::render::pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing};
import bevy_pbr::render::pbr_types::STANDARD_MATERIAL_FLAGS_UNLIT_BIT;
import bevy_pbr::render::mesh_view_bindings::{globals, view};
@if(DEPTH_PREPASS && !MULTISAMPLED && VIEW_TRANSMISSION_TEXTURE)
import bevy_pbr::render::mesh_view_bindings::{depth_prepass_texture, view_transmission_texture, view_transmission_sampler};
import bevy_pbr::render::view_transformations::{position_world_to_clip, position_ndc_to_world};

struct VoxelShaderUniform {
    caustics_threshold: f32,
    enabled: u32,
    is_water: u32,
    sun_factor: f32,
    water_wave_strength: f32,
    warmth: f32,
    saturation: f32,
    shadow_boost: f32,
    ao_strength: f32,
    hemisphere_intensity: f32,
    caustics_speed: f32,
    profile_level: u32,
    ambient_light: f32,
    freeze_geometry: f32,
    effects: u32,
    caustics_brightness: f32,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> shader_cfg: VoxelShaderUniform;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var normal_height_atlas: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102)
var normal_height_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(103)
var orm_atlas: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(104)
var orm_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(105) var specular_atlas: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(106) var specular_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(107) var water_normal_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(108) var water_normal_sampler: sampler;

// Bit indices match ShaderEffect in settings.rs.
fn effect_enabled(index: u32) -> bool {
    return (shader_cfg.effects & (1u << index)) != 0u;
}

fn adjust_saturation(color: vec3<f32>, sat: f32) -> vec3<f32> {
    let luma = dot(color, vec3<f32>(0.299, 0.587, 0.114));
    return mix(vec3<f32>(luma), color, sat);
}

fn contrast_curve(c: vec3<f32>, strength: f32) -> vec3<f32> {
    let s = c * c * (3.0 - 2.0 * c);
    return mix(c, s, strength);
}

fn color_grade(rgb: vec3<f32>, warmth: f32, sun_factor: f32, shadow_boost: f32) -> vec3<f32> {
    let golden_hour = clamp(1.0 - abs(sun_factor - 0.55) * 3.5, 0.0, 1.0);
    let day_wb = vec3<f32>(1.0 + 0.04 * warmth, 1.0 + 0.01 * warmth, 1.0 - 0.04 * warmth);
    let golden_wb = vec3<f32>(1.14, 0.92, 0.72);
    let night_wb = vec3<f32>(0.84, 0.90, 1.08);

    let base_wb = mix(night_wb, day_wb, sun_factor);
    let final_wb = mix(base_wb, golden_wb, golden_hour * 0.35);

    var c = rgb * final_wb;
    let luma = dot(c, vec3<f32>(0.299, 0.587, 0.114));
    let shadow_mask = 1.0 - smoothstep(0.0, 0.35, luma);
    c += vec3<f32>(-0.004, 0.000, 0.008) * shadow_mask * warmth;

    c = pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.015));
    let hdr_excess = max(c - vec3<f32>(1.0), vec3<f32>(0.0));
    let curved = contrast_curve(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), shadow_boost);
    return curved + hdr_excess;
}

fn world_noise_xz(wp: vec3<f32>) -> f32 {
    let p1 = fract(sin(dot(floor(wp.xz * 2.0), vec2<f32>(127.1, 311.7))) * 43758.5);
    let p2 = fract(sin(dot(floor(wp.xz * 0.15), vec2<f32>(269.5, 183.3))) * 43758.5);
    return (p1 * 0.35 + p2 * 0.65) * 2.0 - 1.0;
}

fn hemisphere_gi(normal: vec3<f32>, sun_factor: f32, intensity: f32) -> vec3<f32> {
    let sky_day = vec3<f32>(0.62, 0.78, 1.00);
    let sky_night = vec3<f32>(0.08, 0.12, 0.22);
    let sky_col = mix(sky_night, sky_day, sun_factor);
    let ground_day = vec3<f32>(0.36, 0.34, 0.26);
    let ground_night = vec3<f32>(0.04, 0.05, 0.09);
    let ground_col = mix(ground_night, ground_day, sun_factor);
    let sky_weight = clamp(normal.y * 0.42 + 0.58, 0.0, 1.0);
    return mix(ground_col, sky_col, sky_weight) * intensity;
}

// Smooth sky-light attenuation curve: keeps deep caves genuinely dim while
// scaling ambient visibility with the user's ambient light setting.
fn smooth_sky_curve(level: f32, ambient_mul: f32) -> f32 {
    let l = clamp(level, 0.0, 1.0);
    let floor_val = clamp(0.05 * ambient_mul, 0.004, 0.25);
    return mix(floor_val, 1.0, pow(l, 1.08));
}

// Smooth inverse-square/cubic falloff for voxel torch light without a hard step.
fn smooth_torch_falloff(level: f32) -> f32 {
    let t = clamp(level, 0.0, 1.0);
    let t2 = t * t;
    let t3 = t2 * t;
    return mix(t3, t2, 0.65);
}

fn voxel_tbn(n_world: vec3<f32>) -> mat3x3<f32> {
    let n = normalize(n_world);
    var up: vec3<f32>;
    let an = abs(n);
    if an.x <= an.y && an.x <= an.z {
        up = vec3<f32>(1.0, 0.0, 0.0);
    } else if an.y <= an.x && an.y <= an.z {
        up = vec3<f32>(0.0, 1.0, 0.0);
    } else {
        up = vec3<f32>(0.0, 0.0, 1.0);
    }
    let t = normalize(cross(up, n));
    let b = cross(n, t);
    return mat3x3<f32>(t, b, n);
}

// Reflection ray against opaque scene depth; alpha is hit confidence.
fn water_ssr(origin: vec3<f32>, direction: vec3<f32>) -> vec4<f32> {
    @if(DEPTH_PREPASS && !MULTISAMPLED && VIEW_TRANSMISSION_TEXTURE) {
        let dimensions = textureDimensions(depth_prepass_texture);
        var previous_distance = 0.15;
        let steps = select(16u, 30u, shader_cfg.profile_level >= 2u);
        for (var i = 1u; i <= steps; i++) {
            let progress = f32(i) / f32(steps);
            let distance = 0.15 + 80.0 * progress * progress;
            let point = origin + direction * distance;
            let clip = position_world_to_clip(point);
            if clip.w <= 0.0 { break; }
            let ndc = clip.xyz / clip.w;
            let uv = ndc.xy * vec2<f32>(0.5, -0.5) + 0.5;
            if any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) { break; }
            let depth = textureLoad(depth_prepass_texture, vec2<i32>(uv * vec2<f32>(dimensions)), 0);
            if depth > 0.0 && ndc.z < depth {
                var lo = previous_distance;
                var hi = distance;
                var hit_uv = uv;
                var scene = position_ndc_to_world(vec3<f32>(ndc.xy, depth));
                for (var j = 0; j < 4; j++) {
                    let mid = (lo + hi) * 0.5;
                    let c = position_world_to_clip(origin + direction * mid);
                    let n = c.xyz / c.w;
                    hit_uv = n.xy * vec2<f32>(0.5, -0.5) + 0.5;
                    let d = textureLoad(depth_prepass_texture, clamp(vec2<i32>(hit_uv * vec2<f32>(dimensions)), vec2<i32>(0), vec2<i32>(dimensions) - 1), 0);
                    if n.z < d { hi = mid; } else { lo = mid; }
                    scene = position_ndc_to_world(vec3<f32>(n.xy, d));
                }
                let error = length(scene - (origin + direction * ((lo + hi) * 0.5)));
                let edge = min(min(hit_uv.x, hit_uv.y), min(1.0-hit_uv.x, 1.0-hit_uv.y));
                let confidence = smoothstep(0.0, 0.08, edge) * (1.0 - smoothstep(0.2, 1.2, error)) * (1.0 - distance / 85.0);
                return vec4<f32>(textureSampleLevel(view_transmission_texture, view_transmission_sampler, hit_uv, 0.0).rgb, confidence);
            }
            previous_distance = distance;
        }
    }
    return vec4<f32>(0.0);
}

fn caustic_cells(p: vec2<f32>, time: f32) -> f32 {
    var nearest = 8.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let cell = floor(p) + vec2<f32>(f32(x), f32(y));
            let phase = vec2<f32>(dot(cell, vec2<f32>(127.1, 311.7)),
                dot(cell, vec2<f32>(269.5, 183.3)));
            let offset = 0.5 + 0.32 * sin(phase + vec2<f32>(time, -time * 0.73));
            let delta = cell - p + offset;
            nearest = min(nearest, dot(delta, delta));
        }
    }
    return smoothstep(shader_cfg.caustics_threshold, shader_cfg.caustics_threshold + 0.19, sqrt(nearest));
}

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let wp = in.world_position.xyz;
    let wp_ddx = dpdx(wp);
    let wp_ddy = dpdy(wp);
    let cam_dist = distance(wp, view.world_position);

    var atlas_uv = in.uv;
    var grad_ddx = dpdx(in.uv);
    var grad_ddy = dpdy(in.uv);

    if in.uv.x >= 5.0 {
        let tile = round(in.uv - vec2<f32>(10.0));
        let cols = 8.0;
        let tile_span = 1.0 / cols;
        let inset = 0.004;
        let n = abs(in.world_normal);
        var deriv_pos: vec2<f32>;
        var deriv_ddx: vec2<f32>;
        var deriv_ddy: vec2<f32>;
        if n.y > 0.5 {
            deriv_pos = wp.xz;
            deriv_ddx = wp_ddx.xz;
            deriv_ddy = wp_ddy.xz;
        } else if n.x > 0.5 {
            deriv_pos = vec2<f32>(wp.z, -wp.y);
            deriv_ddx = vec2<f32>(wp_ddx.z, -wp_ddx.y);
            deriv_ddy = vec2<f32>(wp_ddy.z, -wp_ddy.y);
        } else {
            deriv_pos = vec2<f32>(wp.x, -wp.y);
            deriv_ddx = vec2<f32>(wp_ddx.x, -wp_ddx.y);
            deriv_ddy = vec2<f32>(wp_ddy.x, -wp_ddy.y);
        }
        let local_uv = fract(deriv_pos);
        let uv_min = tile * tile_span + vec2<f32>(inset);
        let uv_size = tile_span - 2.0 * inset;
        grad_ddx = deriv_ddx * uv_size;
        grad_ddy = deriv_ddy * uv_size;

        atlas_uv = uv_min + local_uv * uv_size;
        let tex_color = textureSampleGrad(
            pbr_bindings::base_color_texture,
            pbr_bindings::base_color_sampler,
            atlas_uv,
            grad_ddx,
            grad_ddy,
        );
        pbr_input.material.base_color = tex_color * in.color;
    }

    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );

    var sky_light = 1.0;
    var touches_water = false;
    var block_light = 0.0;
    var is_vegetation = false;
    @if(VERTEX_UVS_B) {
        let light_band = floor(in.uv_b.x * 0.5 + 0.001);
        touches_water = light_band == 1.0;
        sky_light = clamp(in.uv_b.x - 2.0 * light_band, 0.0, 1.0);
        if in.uv_b.y > 3.5 {
            is_vegetation = true;
            block_light = clamp(in.uv_b.y - 4.0, 0.0, 1.0);
        } else if in.uv_b.y > 1.5 {
            is_vegetation = true;
            block_light = clamp(in.uv_b.y - 2.0, 0.0, 1.0);
        } else {
            block_light = clamp(in.uv_b.y, 0.0, 1.0);
        }
    }

    let ambient_mul = clamp(shader_cfg.ambient_light, 0.0, 2.0);
    let sky_curve = smooth_sky_curve(sky_light, ambient_mul);
    let torch_glow = smooth_torch_falloff(block_light);
    // Albedo (texture colour + vertex AO) saved before base_color is adjusted below.
    let albedo = pbr_input.material.base_color.rgb;
    var contact_ao = 1.0;
    var water_depth_factor = 0.0;
    var water_reflection = vec4<f32>(0.0);

    if shader_cfg.enabled != 0u {
        let t = globals.time;

        if shader_cfg.is_water != 0u {
            @if(VERTEX_UVS_B) {
                let depth = floor(in.uv_b.x * 0.5 + 0.001) - 1.0;
                if effect_enabled(22u) { water_depth_factor = smoothstep(1.0, 10.0, depth); }
            }
            let geometric_n = normalize(in.world_normal);
            var perturbed_n = geometric_n;
            var wave = 0.0;
            if effect_enabled(8u) {
            // A tangent basis also keeps the normal map valid on vertical water faces.
            var tangent = vec3<f32>(1.0, 0.0, 0.0);
            if abs(geometric_n.x) > 0.5 { tangent = vec3<f32>(0.0, 0.0, 1.0); }
            let bitangent = normalize(cross(tangent, geometric_n));
            let surface_uv = vec2<f32>(dot(wp, tangent), dot(wp, bitangent));
            let uv1 = surface_uv * 0.12 + t * vec2<f32>(0.180, 0.090);
            let uv2 = surface_uv * 0.21 + t * vec2<f32>(-0.110, 0.160);
            let grad_x = vec2<f32>(dot(wp_ddx, tangent), dot(wp_ddx, bitangent));
            let grad_y = vec2<f32>(dot(wp_ddy, tangent), dot(wp_ddy, bitangent));
            let n1 = textureSampleGrad(water_normal_texture, water_normal_sampler, uv1, grad_x * 0.12, grad_y * 0.12).xyz * 2.0 - 1.0;
            let n2 = textureSampleGrad(water_normal_texture, water_normal_sampler, uv2, grad_x * 0.21, grad_y * 0.21).xyz * 2.0 - 1.0;
            // Blend slopes rather than averaging unit vectors, retaining both wave scales.
            let slopes = n1.xy / max(n1.z, 0.2) + n2.xy / max(n2.z, 0.2);
            let strength = 0.5 * shader_cfg.water_wave_strength * (1.0 - 0.7 * smoothstep(24.0, 120.0, cam_dist));
            perturbed_n = normalize(geometric_n + (tangent * slopes.x + bitangent * slopes.y) * strength);
            wave = length(slopes) * strength * 0.15;
            }
            pbr_input.N = perturbed_n;
            pbr_input.world_normal = perturbed_n;

            let ndotv = clamp(dot(perturbed_n, pbr_input.V), 0.0, 1.0);
            let fresnel = pow(1.0 - ndotv, 3.5);
            let sky_tint = mix(
                vec3<f32>(0.06, 0.12, 0.26),
                vec3<f32>(0.42, 0.68, 0.92),
                shader_cfg.sun_factor,
            );
            let crest = max(0.0, wave) * 0.22;
            let reflected_sky = sky_tint * sky_curve;
            var hit = vec4<f32>(0.0);
            let reflection_weight = 0.02 + 0.98 * pow(1.0 - ndotv, 5.0);
            if effect_enabled(10u) && reflection_weight > 0.045 && cam_dist < 100.0 && water_depth_factor < 0.98 {
                hit = water_ssr(wp + perturbed_n * 0.08, reflect(-pbr_input.V, perturbed_n));
                hit.a *= smoothstep(0.045, 0.08, reflection_weight)
                    * (1.0 - smoothstep(76.0, 100.0, cam_dist))
                    * (1.0 - smoothstep(0.83, 0.98, water_depth_factor));
            }
            water_reflection = vec4<f32>(mix(reflected_sky, hit.rgb, hit.a), reflection_weight);
            // Transmission requests the opaque scene copy; reflection is composited below.
            pbr_input.material.specular_transmission = 0.0;
            let water_rgb = mix(pbr_input.material.base_color.rgb, reflected_sky, fresnel * 0.60)
                + vec3<f32>(crest * sky_curve);
            pbr_input.material.base_color = vec4<f32>(mix(water_rgb, water_rgb * vec3<f32>(0.42, 0.64, 0.79), water_depth_factor), pbr_input.material.base_color.a);
            pbr_input.material.perceptual_roughness = 0.06;
            pbr_input.diffuse_occlusion *= vec3<f32>(sky_curve);
            pbr_input.specular_occlusion *= sky_curve;
            pbr_input.directional_shadow_factor *= smoothstep(0.02, 0.25, sky_light);
        } else {
            var base = albedo;

            if effect_enabled(4u) || effect_enabled(6u) {
            let orm = textureSampleGrad(orm_atlas, orm_sampler, atlas_uv, grad_ddx, grad_ddy);
            if effect_enabled(6u) {
            contact_ao = mix(1.0, orm.r, 0.28 * shader_cfg.ao_strength);
            pbr_input.diffuse_occlusion *= vec3<f32>(contact_ao);
            }
            if effect_enabled(4u) {
            let spec = textureSampleGrad(specular_atlas, specular_sampler, atlas_uv, grad_ddx, grad_ddy);
            pbr_input.material.perceptual_roughness = clamp(orm.g, 0.045, 1.0);
            pbr_input.material.metallic = orm.b;
            pbr_input.material.reflectance = vec3<f32>(sqrt(spec.r / 0.16));
            pbr_input.material.emissive += vec4<f32>(albedo * spec.g * 4.0, 0.0);

            }
            }
            if effect_enabled(5u) && shader_cfg.profile_level >= 2u && !is_vegetation && cam_dist < 48.0 {
                let n_abs = abs(in.world_normal);
                var tang: vec3<f32>;
                var bitang: vec3<f32>;
                if n_abs.y > 0.5 {
                    tang = vec3<f32>(1.0, 0.0, 0.0);
                    bitang = vec3<f32>(0.0, 0.0, 1.0);
                } else if n_abs.x > 0.5 {
                    tang = vec3<f32>(0.0, 0.0, 1.0);
                    bitang = vec3<f32>(0.0, -1.0, 0.0);
                } else {
                    tang = vec3<f32>(1.0, 0.0, 0.0);
                    bitang = vec3<f32>(0.0, -1.0, 0.0);
                }
                let n_tex = textureSampleGrad(
                    normal_height_atlas,
                    normal_height_sampler,
                    atlas_uv,
                    grad_ddx,
                    grad_ddy,
                ).xyz * 2.0 - vec3<f32>(1.0);
                let fade = 1.0 - smoothstep(16.0, 48.0, cam_dist);
                let bumped = normalize(
                    normalize(pbr_input.N) * max(n_tex.z, 0.05) + (tang * n_tex.x + bitang * n_tex.y) * fade
                );
                pbr_input.N = bumped;
                pbr_input.world_normal = bumped;
            }

            if effect_enabled(23u) && (pbr_input.N.y > 0.7 || is_vegetation) {
                let wnoise = world_noise_xz(wp);
                base.g = base.g * (1.0 + wnoise * 0.04);
                base.r = base.r * (1.0 - wnoise * 0.02);
            }
            @if(VERTEX_UVS_B) {
                if effect_enabled(12u) && in.uv_b.y > 3.5 {
                    let breeze = sin(t * 1.65 + wp.x * 0.45 + wp.z * 0.40 + wp.y * 0.25);
                    base *= 1.0 + breeze * 0.032;
                }
            }

            // Attenuate ambient sky/IBL and sun shadowing inside caves without
            // dimming material albedo so dynamic PointLights (held torch) illuminate
            // underground stone at full fidelity.
            let gi = hemisphere_gi(
                pbr_input.N,
                shader_cfg.sun_factor,
                shader_cfg.hemisphere_intensity * ambient_mul,
            );
            pbr_input.diffuse_occlusion *=
                vec3<f32>(sky_curve) * (vec3<f32>(0.78 + 0.22 * ambient_mul) + gi);
            var spec_gate = sky_curve;
            if effect_enabled(4u) && !is_vegetation && pbr_input.material.perceptual_roughness > 0.65 && pbr_input.material.metallic < 0.05 {
                spec_gate *= mix(0.18, 0.65, shader_cfg.sun_factor);
            } else if is_vegetation {
                spec_gate *= mix(0.12, 0.45, shader_cfg.sun_factor);
            }
            pbr_input.specular_occlusion *= spec_gate;
            pbr_input.directional_shadow_factor *= smoothstep(0.02, 0.25, sky_light);

            pbr_input.material.base_color = vec4<f32>(base, pbr_input.material.base_color.a);
        }
    } else {
        pbr_input.material.reflectance = vec3<f32>(0.06);
        pbr_input.diffuse_occlusion *= vec3<f32>(sky_curve * (0.78 + 0.22 * ambient_mul));
        pbr_input.specular_occlusion *= sky_curve * mix(0.25, 0.70, shader_cfg.sun_factor);
        pbr_input.directional_shadow_factor *= smoothstep(0.02, 0.25, sky_light);
    }

    var out: FragmentOutput;
    if (pbr_input.material.flags & STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u {
        out.color = apply_pbr_lighting(pbr_input);
    } else {
        out.color = pbr_input.material.base_color;
    }

    // Soft, warm voxel torch illumination with contact AO, surface-normal
    // micro-relief, and gentle attenuation in bright outdoor daylight.
    if effect_enabled(14u) && torch_glow > 0.0001 {
        let warm_far = vec3<f32>(0.98, 0.83, 0.66);
        let warm_near = vec3<f32>(1.00, 0.72, 0.42);
        let torch_tint = mix(warm_far, warm_near, smoothstep(0.08, 0.85, torch_glow));

        let day_sky = sky_curve * shader_cfg.sun_factor;
        let ambient_mask = clamp(1.0 - day_sky * 0.76, 0.20, 1.0);

        let relief_n = normalize(pbr_input.N);
        let relief = clamp(
            0.92 + relief_n.y * 0.14 + (relief_n.x + relief_n.z) * 0.06,
            0.78,
            1.16,
        );

        let surf_albedo = albedo * contact_ao;
        var torch_contrib = surf_albedo * torch_tint * (torch_glow * 0.44 * ambient_mask * relief);
        if shader_cfg.is_water != 0u {
            torch_contrib *= 0.65;
        }
        out.color = vec4<f32>(out.color.rgb + torch_contrib, out.color.a);
    }

    // Analytic sky environment, filtered toward hemispheric average by roughness.
    if effect_enabled(7u) && shader_cfg.enabled != 0u && shader_cfg.is_water == 0u {
        let reflected = reflect(-pbr_input.V, pbr_input.N);
        let horizon = mix(vec3<f32>(0.012, 0.02, 0.045), vec3<f32>(0.38, 0.58, 0.82), shader_cfg.sun_factor);
        let zenith = mix(vec3<f32>(0.005, 0.009, 0.025), vec3<f32>(0.08, 0.22, 0.55), shader_cfg.sun_factor);
        let env = mix(horizon, zenith, clamp(reflected.y, 0.0, 1.0));
        let roughness = pbr_input.material.perceptual_roughness;
        let filtered = mix(env, (horizon + zenith) * 0.5, roughness * roughness);
        let f0 = mix(0.16 * pbr_input.material.reflectance * pbr_input.material.reflectance,
            albedo, pbr_input.material.metallic);
        let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - max(dot(pbr_input.N, pbr_input.V), 0.0), 5.0);
        out.color = vec4<f32>(out.color.rgb + filtered * fresnel * sky_curve * contact_ao * (1.0 - 0.65 * roughness), out.color.a);
    }
    if shader_cfg.enabled != 0u && shader_cfg.is_water != 0u {
        out.color = vec4<f32>(mix(out.color.rgb, water_reflection.rgb, water_reflection.a),
            mix(mix(out.color.a, 1.0, water_reflection.a), 0.10, water_depth_factor));
    }
    if effect_enabled(11u) && touches_water && shader_cfg.enabled != 0u && shader_cfg.is_water == 0u && cam_dist < 72.0 && sky_light > 0.35 && shader_cfg.sun_factor > 0.01 {
        let p = (wp.xz + wp.y * vec2<f32>(0.29, -0.17)) * 1.45;
        let lattice_a = caustic_cells(p, globals.time * shader_cfg.caustics_speed * 0.85);
        let lattice_b = caustic_cells(p.yx * 1.37 + vec2<f32>(9.6, 4.2), -globals.time * shader_cfg.caustics_speed * 0.63);
        let illumination = smoothstep(0.35, 0.95, sky_light) * shader_cfg.sun_factor
            * (1.0 - smoothstep(30.0, 72.0, cam_dist));
        let modulation = 0.35 + 0.65 * lattice_b;
        let intensity = lattice_a * modulation * illumination;
        let dispersion = vec2<f32>(0.10, -0.065) * smoothstep(0.04, 0.55, intensity);
        var red = lattice_a;
        var blue = lattice_a;
        if intensity > 0.06 {
            let fringe = smoothstep(0.06, 0.13, intensity);
            red = mix(lattice_a, caustic_cells(p - dispersion, globals.time * shader_cfg.caustics_speed * 0.85), fringe);
            blue = mix(lattice_a, caustic_cells(p + dispersion, globals.time * shader_cfg.caustics_speed * 0.85), fringe);
        }
        let caustics = vec3<f32>(red, lattice_a, blue) * illumination * modulation;
        out.color = vec4<f32>(out.color.rgb + albedo * vec3<f32>(0.58, 0.93, 1.0) * caustics * shader_cfg.caustics_brightness, out.color.a);
    }
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);

    if effect_enabled(13u) && shader_cfg.enabled != 0u {
        var rgb = adjust_saturation(out.color.rgb, shader_cfg.saturation);
        rgb = color_grade(rgb, shader_cfg.warmth, shader_cfg.sun_factor, shader_cfg.shadow_boost);
        out.color = vec4<f32>(max(rgb, vec3<f32>(0.0)), out.color.a);
    }

    return out;
}
