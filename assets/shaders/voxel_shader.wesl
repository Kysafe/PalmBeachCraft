import bevy_pbr::render::pbr_types;
import bevy_pbr::render::pbr_bindings;
import bevy_pbr::render::pbr_functions::alpha_discard;
import bevy_pbr::render::pbr_fragment::pbr_input_from_standard_material;
import bevy_pbr::render::forward_io::{VertexOutput, FragmentOutput};
import bevy_pbr::render::pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing};
import bevy_pbr::render::pbr_types::STANDARD_MATERIAL_FLAGS_UNLIT_BIT;
import bevy_pbr::render::mesh_view_bindings as view_bindings;
import super::voxel_common::{VoxelShaderUniform, animated_frame_tiles};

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
@group(constants::MATERIAL_BIND_GROUP) @binding(106)
var specular_atlas: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(107)
var specular_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(108)
var water_normal: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(109)
var water_normal_sampler: sampler;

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

// Analytic sky environment reflection filtered by surface roughness.
fn sky_environment(reflect_dir: vec3<f32>, roughness: f32, sun_factor: f32) -> vec3<f32> {
    let golden = clamp(1.0 - abs(sun_factor - 0.55) * 3.5, 0.0, 1.0);
    let horizon = mix(
        mix(vec3<f32>(0.015, 0.025, 0.065), vec3<f32>(0.42, 0.62, 0.88), sun_factor),
        vec3<f32>(0.82, 0.36, 0.14),
        golden * 0.5,
    );
    let zenith = mix(vec3<f32>(0.005, 0.01, 0.03), vec3<f32>(0.08, 0.24, 0.68), sun_factor);
    let ground = mix(vec3<f32>(0.008, 0.01, 0.02), vec3<f32>(0.08, 0.075, 0.06), sun_factor);
    let blur = roughness * roughness;
    let y = mix(reflect_dir.y, 0.18, blur * 0.75);
    let dome = mix(horizon, zenith, pow(clamp(y, 0.0, 1.0), 0.55));
    return mix(dome, ground, 1.0 - smoothstep(-0.32, 0.02, y));
}

fn water_projection(p: vec3<f32>, top_weight: f32) -> vec2<f32> {
    return mix(vec2<f32>(p.x + p.z, -p.y * 1.4), p.xz, top_weight);
}

fn water_normal_map(wp: vec3<f32>, wp_ddx: vec3<f32>, wp_ddy: vec3<f32>, face_normal: vec3<f32>, t: f32) -> vec3<f32> {
    let normal = normalize(face_normal);
    let scale = select(1.0, 0.72, shader_cfg.profile_level >= 2u);
    let uv = water_projection(wp, abs(normal.y)) * scale;
    let dx = water_projection(wp_ddx, abs(normal.y)) * scale;
    let dy = water_projection(wp_ddy, abs(normal.y)) * scale;
    let n1 = textureSampleGrad(water_normal, water_normal_sampler, uv * 0.21 + vec2<f32>(t * 0.032, t * 0.019), dx * 0.21, dy * 0.21).xyz * 2.0 - vec3<f32>(1.0);
    let n2 = textureSampleGrad(water_normal, water_normal_sampler, uv.yx * 0.37 + vec2<f32>(-t * 0.024, t * 0.029), dx.yx * 0.37, dy.yx * 0.37).xyz * 2.0 - vec3<f32>(1.0);
    var tangent = normalize(n1 + vec3<f32>(n2.xy * 0.8, n2.z));
    // W fototrybie fale łagodniejsze (mniej choppy) — woda jak lustro do zdjęć
    let wave_amp = select(shader_cfg.water_wave_strength * 2.2, shader_cfg.water_wave_strength * 1.2, shader_cfg.profile_level >= 2u);
    tangent = vec3<f32>(tangent.xy * (0.35 + wave_amp), tangent.z);
    return normalize(voxel_tbn(normal) * normalize(tangent));
}

fn water_ssr(origin: vec3<f32>, reflect_dir: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    @if(DEPTH_PREPASS) {
        let tex_limit = max(vec2<i32>(textureDimensions(view_bindings::depth_prepass_texture)) - vec2<i32>(1), vec2<i32>(0));
        let depth_origin = view_bindings::view.main_pass_viewport.xy;
        let depth_size = max(view_bindings::view.main_pass_viewport.zw, vec2<f32>(1.0));
        var hit = false;
        var prev_t = 0.25;
        var hit_t = 0.25;
        var hit_uv = vec2<f32>(0.5);
        let rt_mode = shader_cfg.rt_mode != 0u;
        let max_steps = select(20, 32, rt_mode);
        for (var i = 0; i < 32; i = i + 1) {
            if i >= max_steps { break; }
            let step_i = f32(i);
            let ray_t = select(
                0.25 + f32(i + 1) * (0.55 + step_i * 0.14),
                0.20 + f32(i + 1) * (0.42 + step_i * 0.10),
                rt_mode,
            );
            let sample_pos = origin + reflect_dir * ray_t;
            let clip = view_bindings::view.clip_from_world * vec4<f32>(sample_pos, 1.0);
            if clip.w <= 0.05 { break; }
            let uv = clip.xy / clip.w * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
            if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) { break; }
            let ray_depth = clip.z / clip.w;
            if ray_depth <= 0.0 || ray_depth >= 1.0 { break; }
            let pixel = clamp(vec2<i32>(depth_origin + uv * depth_size), vec2<i32>(0), tex_limit);
            let raw_depth = textureLoad(view_bindings::depth_prepass_texture, pixel, 0);
            if raw_depth > 0.00001 && raw_depth >= ray_depth {
                let scene_ndc = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), raw_depth, 1.0);
                let scene_world = view_bindings::view.world_from_clip * scene_ndc;
                let thickness = distance(scene_world.xyz / scene_world.w, sample_pos);
                if thickness < 1.4 + ray_t * 0.09 {
                    hit = true;
                    hit_t = ray_t;
                    hit_uv = uv;
                    break;
                }
            }
            prev_t = ray_t;
        }
        if !hit { return fallback; }
        var low = prev_t;
        var high = hit_t;
        for (var j = 0; j < 4; j = j + 1) {
            let mid = (low + high) * 0.5;
            let clip = view_bindings::view.clip_from_world * vec4<f32>(origin + reflect_dir * mid, 1.0);
            let uv = clip.xy / clip.w * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
            let pixel = clamp(vec2<i32>(depth_origin + uv * depth_size), vec2<i32>(0), tex_limit);
            let raw_depth = textureLoad(view_bindings::depth_prepass_texture, pixel, 0);
            if raw_depth >= clip.z / clip.w {
                high = mid;
                hit_uv = uv;
            } else {
                low = mid;
            }
        }
        let edge = min(min(hit_uv.x, 1.0 - hit_uv.x), min(hit_uv.y, 1.0 - hit_uv.y));
        let fade_far = select(62.0, 110.0, rt_mode);
        let fade = smoothstep(0.0, 0.09, edge) * (1.0 - smoothstep(26.0, fade_far, high));
        @if(VIEW_TRANSMISSION_TEXTURE) {
            let tx_dims = max(vec2<f32>(textureDimensions(view_bindings::view_transmission_texture)), vec2<f32>(1.0));
            let color = textureSampleLevel(
                view_bindings::view_transmission_texture,
                view_bindings::view_transmission_sampler,
                (depth_origin + hit_uv * depth_size) / tx_dims,
                0.0,
            ).rgb;
            return mix(fallback, color, fade * 0.88);
        }
    }
    return fallback;
}

fn caustic_hash(cell: vec2<f32>) -> vec2<f32> {
    return fract(sin(vec2<f32>(
        dot(cell, vec2<f32>(127.1, 311.7)),
        dot(cell, vec2<f32>(269.5, 183.3)),
    )) * 43758.5453);
}

fn caustic_cells(uv: vec2<f32>, t: f32) -> f32 {
    let base = floor(uv);
    let local = fract(uv);
    var nearest = 8.0;
    var second = 8.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let offset = vec2<f32>(f32(x), f32(y));
            let seed = caustic_hash(base + offset);
            let point = offset + vec2<f32>(0.5) + 0.38 * sin(seed * 6.283185 + vec2<f32>(t, t * 1.17));
            let d = length(point - local);
            if d < nearest {
                second = nearest;
                nearest = d;
            } else if d < second {
                second = d;
            }
        }
    }
    return clamp(1.0 - (second - nearest) * 2.15, 0.0, 1.0);
}

fn caustics(wp: vec3<f32>, normal: vec3<f32>, t: f32) -> vec3<f32> {
    let uv = wp.xz * 1.15 + normal.xz * 0.28 + vec2<f32>(wp.y * 0.22, -wp.y * 0.17);
    let speed = t * 0.42 * shader_cfg.caustics_speed;
    let rot = mat2x2<f32>(0.8, -0.6, 0.6, 0.8);
    let threshold = clamp(shader_cfg.caustics_threshold, 0.1, 0.85);
    var color = vec3<f32>(0.0);
    for (var c = 0; c < 3; c = c + 1) {
        let shift = (f32(c) - 1.0) * vec2<f32>(0.028, -0.021);
        let a = caustic_cells(uv + shift + vec2<f32>(speed * 0.22, speed * 0.13), speed);
        let b = caustic_cells(rot * (uv - shift) * 1.48 - vec2<f32>(speed * 0.16, speed * 0.24), speed * 1.25);
        color[c] = pow(smoothstep(threshold, 0.98, a * 0.56 + b * 0.58), 2.1);
    }
    return color * (0.28 + 1.45 * shader_cfg.caustics_brightness);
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

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    let wp = in.world_position.xyz;
    let wp_ddx = dpdx(wp);
    let wp_ddy = dpdy(wp);

    var atlas_uv = in.uv;
    var grad_ddx = dpdx(in.uv);
    var grad_ddy = dpdy(in.uv);

    var voxel_color = vec4<f32>(1.0);
    let custom_atlas_uv = in.uv.x >= 5.0;
    if custom_atlas_uv {
        let source_uv = in.uv;
        let source_uv_ddx = grad_ddx;
        let source_uv_ddy = grad_ddy;
        let uv_is_explicit = dot(source_uv_ddx, source_uv_ddx)
            + dot(source_uv_ddy, source_uv_ddy) > 0.000001;
        let base_tile = floor(source_uv - vec2<f32>(10.0));
        let cols = 44.0;
        let tile_span = 1.0 / cols;
        let inset = tile_span * 0.02;

        let animation = animated_frame_tiles(base_tile, view_bindings::globals.time);

        var local_uv: vec2<f32>;
        var deriv_ddx: vec2<f32>;
        var deriv_ddy: vec2<f32>;
        if uv_is_explicit {
            local_uv = fract(source_uv - vec2<f32>(10.0));
            deriv_ddx = source_uv_ddx;
            deriv_ddy = source_uv_ddy;
        } else {
            let n = abs(in.world_normal);
            var deriv_pos: vec2<f32>;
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
            local_uv = fract(deriv_pos);
        }
        let uv_min = animation.current * tile_span + vec2<f32>(inset);
        let uv_size = tile_span - 2.0 * inset;
        grad_ddx = deriv_ddx * uv_size;
        grad_ddy = deriv_ddy * uv_size;
        atlas_uv = uv_min + local_uv * uv_size;
        var tex_color = textureSampleGrad(
            pbr_bindings::base_color_texture,
            pbr_bindings::base_color_sampler,
            atlas_uv,
            grad_ddx,
            grad_ddy,
        );
        if animation.blend > 0.0 {
            let next_uv = animation.next * tile_span + vec2<f32>(inset) + local_uv * uv_size;
            let next_color = textureSampleGrad(
                pbr_bindings::base_color_texture,
                pbr_bindings::base_color_sampler,
                next_uv,
                grad_ddx,
                grad_ddy,
            );
            tex_color = mix(tex_color, next_color, animation.blend);
        }
        voxel_color = vec4<f32>(tex_color.rgb * in.color.rgb, tex_color.a);
    }

    var sky_light = 1.0;
    var block_light = 0.0;
    var is_vegetation = false;
    var is_ice = false;
    var is_glass = false;
    var touches_water = false;
    @if(VERTEX_UVS_B) {
        let band = floor((in.uv_b.x + 0.25) * 0.5) * 2.0;
        sky_light = clamp(in.uv_b.x - band, 0.0, 1.0);
        touches_water = band >= 1.5 && band < 3.0;
        if in.uv_b.y > 11.5 {
            is_glass = true;
            block_light = clamp(in.uv_b.y - 12.0, 0.0, 1.0);
        } else if in.uv_b.y > 7.5 {
            is_ice = true;
            block_light = clamp(in.uv_b.y - 8.0, 0.0, 1.0);
        } else if in.uv_b.y > 3.5 {
            is_vegetation = true;
            block_light = clamp(in.uv_b.y - 4.0, 0.0, 1.0);
        } else if in.uv_b.y > 1.5 {
            is_vegetation = true;
            block_light = clamp(in.uv_b.y - 2.0, 0.0, 1.0);
        } else {
            block_light = clamp(in.uv_b.y, 0.0, 1.0);
        }
    }

    // Glass and ice share the blended chunk/material with water. The material
    // flag alone cannot distinguish them: keep their own surface shading path.
    let is_water_surface = shader_cfg.is_water != 0u && !is_glass && !is_ice;
    let water_depth = max(in.color.a * 10.0, 1.0);
    let vertex_alpha = select(in.color.a, 1.0, is_water_surface);
    voxel_color.a *= vertex_alpha;

    // Only enabled on the forward Ultra Performance path. The mesh already
    // supplies face shading and AO in its vertex colors; keep the same atlas
    // animation and alpha mode without building a PbrInput or running Forward+.
    if shader_cfg.lightweight != 0u {
        if !custom_atlas_uv {
            voxel_color = textureSampleGrad(
                pbr_bindings::base_color_texture,
                pbr_bindings::base_color_sampler,
                atlas_uv,
                grad_ddx,
                grad_ddy,
            ) * vec4<f32>(in.color.rgb, vertex_alpha) * pbr_bindings::material.base_color;
        }
        voxel_color = alpha_discard(
            pbr_bindings::material.flags,
            pbr_bindings::material.alpha_cutoff,
            voxel_color,
        );
        let daylight = sky_light * mix(0.13, 1.0, shader_cfg.sun_factor);
        let ambient = 0.07 * clamp(shader_cfg.ambient_light, 0.0, 2.0);
        let torch = vec3<f32>(1.0, 0.78, 0.52) * (block_light * block_light * 0.72);
        var out: FragmentOutput;
        out.color = vec4<f32>(voxel_color.rgb * (vec3<f32>(ambient + daylight) + torch), voxel_color.a);
        return out;
    }

    var pbr_input = pbr_input_from_standard_material(in, is_front);
    if custom_atlas_uv {
        pbr_input.material.base_color = voxel_color;
    }
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );
    let cam_dist = distance(wp, view_bindings::view.world_position);

    let ambient_mul = clamp(shader_cfg.ambient_light, 0.0, 2.0);
    let sky_curve = smooth_sky_curve(sky_light, ambient_mul);
    let torch_glow = smooth_torch_falloff(block_light);
    // Albedo (texture colour + vertex AO) saved before base_color is adjusted below.
    let albedo = pbr_input.material.base_color.rgb;
    let rt_mode = shader_cfg.rt_mode != 0u;
    var contact_ao = 1.0;
    var water_reflection = vec3<f32>(0.0);
    var surface_emissive = vec3<f32>(0.0);
    var glass_reflection = vec3<f32>(0.0);
    var glass_fresnel = 0.0;
    var overdrive_puddle = 0.0;
    var overdrive_puddle_n = pbr_input.N;

    if shader_cfg.enabled != 0u || rt_mode {
        let t = view_bindings::globals.time;

        if is_water_surface {
            let surface_n = normalize(pbr_input.N);
            var perturbed_n = surface_n;
            if effect_enabled(8u) || rt_mode {
                perturbed_n = water_normal_map(wp, wp_ddx, wp_ddy, surface_n, t);
            }
            // Keep world_normal geometric: Bevy uses it for shadow-map bias.
            // Only the BRDF normal should follow the animated water normal map.
            pbr_input.N = perturbed_n;

            let reflection_n = normalize(mix(perturbed_n, surface_n, select(0.0, 0.45, rt_mode)));
            let ndotv = clamp(dot(reflection_n, pbr_input.V), 0.0, 1.0);
            // Fotorealistyczna woda: F0 0.02 (IOR 1.33). W RT zostawiamy
            // fizyczne 0.02, a odbicia obiektów i tak daje SSR.
            let f0_water = select(
                select(0.02, 0.04, shader_cfg.profile_level >= 2u),
                0.02,
                rt_mode,
            );
            let fresnel = f0_water + (1.0 - f0_water) * pow(1.0 - ndotv, 5.0);
            let reflect_dir = reflect(-pbr_input.V, reflection_n);
            let env_rough = select(
                select(0.04, 0.01, shader_cfg.profile_level >= 2u),
                0.12,
                rt_mode,
            );
            var env = sky_environment(reflect_dir, env_rough, shader_cfg.sun_factor) * sky_curve;
            if effect_enabled(10u) && (shader_cfg.profile_level >= 1u || rt_mode) {
                let ssr = water_ssr(wp, reflect_dir, env);
                let mix_factor = select(
                    select(0.88, 0.95, shader_cfg.profile_level >= 2u),
                    0.62,
                    rt_mode,
                );
                env = mix(env, ssr, mix_factor);
            }
            // Piorun odbija się w tafli nawet gdy nie ma go w kadrze.
            env += vec3<f32>(0.55, 0.65, 1.0) * shader_cfg.lightning * 0.8 * sky_curve;
            // Sun specular highlight na wodzie — fotorealistyczny błysk słońca/księżyca
            let sun_dir_ws = normalize(view_bindings::view.world_position - wp + vec3<f32>(200.0, 400.0, 150.0) * shader_cfg.sun_factor);
            let half_dir = normalize(pbr_input.V + sun_dir_ws);
            let sun_spec = pow(
                max(dot(reflection_n, half_dir), 0.0),
                select(select(64.0, 180.0, shader_cfg.profile_level >= 2u), 72.0, rt_mode),
            ) * 0.8 * sky_curve;
            env = env + vec3<f32>(sun_spec);
            let view_path = water_depth / max(abs(pbr_input.V.y), 0.30);
            let depth_factor = select(
                0.45,
                1.0 - exp(-view_path * 0.24),
                effect_enabled(22u) || rt_mode,
            );
            // Fizyczniejsze Beer's law: płytka woda turkusowa, głęboka granatowa + absorbancja
            let shallow = pbr_input.material.base_color.rgb * vec3<f32>(0.28, 0.62, 0.64) * sky_curve;
            let deep = vec3<f32>(0.006, 0.028, 0.055) * sky_curve;
            let absorb = mix(shallow, deep, pow(depth_factor, 0.9));
            let alpha = select(
                pbr_input.material.base_color.a,
                clamp(mix(0.38, 0.88, depth_factor) + fresnel * 0.32, 0.35, 0.98),
                effect_enabled(22u) || rt_mode,
            );
            // W RT woda zawsze odbija (env*fresnel), nawet jeśli Environment off — do zdjęć
            let reflect_enabled = effect_enabled(7u)
                || effect_enabled(10u)
                || shader_cfg.profile_level >= 2u
                || rt_mode;
            water_reflection = select(vec3<f32>(0.0), env * fresnel, reflect_enabled);
            pbr_input.material.base_color = vec4<f32>(absorb * (1.0 - fresnel), alpha);
            pbr_input.material.perceptual_roughness = select(
                select(0.05, 0.02, shader_cfg.profile_level >= 2u),
                0.12,
                rt_mode,
            );
            pbr_input.material.reflectance = vec3<f32>(0.42);
            pbr_input.diffuse_occlusion *= vec3<f32>(sky_curve);
            pbr_input.specular_occlusion *= sky_curve;
            pbr_input.directional_shadow_factor *= smoothstep(0.02, 0.25, sky_light);
        } else {
            var base = albedo;

            let orm = textureSampleGrad(orm_atlas, orm_sampler, atlas_uv, grad_ddx, grad_ddy);
            let spec = textureSampleGrad(specular_atlas, specular_sampler, atlas_uv, grad_ddx, grad_ddy);
            if effect_enabled(6u) {
                contact_ao = mix(1.0, orm.r, 0.28 * shader_cfg.ao_strength);
                base = base * contact_ao;
            }
            if effect_enabled(4u) && !is_vegetation {
                pbr_input.material.perceptual_roughness = clamp(orm.g, 0.045, 1.0);
                pbr_input.material.metallic = orm.b;
                let f0 = max(spec.r, 0.02);
                pbr_input.material.reflectance = vec3<f32>(sqrt(clamp(f0 / 0.16, 0.02, 1.0)));
                surface_emissive = albedo * pow(spec.g, 1.5) * 3.2;
            } else {
                pbr_input.material.perceptual_roughness = 0.98;
                pbr_input.material.reflectance = vec3<f32>(0.02);
            }

            let normals_enabled = select(effect_enabled(5u), effect_enabled(24u), is_ice);
            if normals_enabled && shader_cfg.profile_level >= 1u && !is_vegetation && cam_dist < 72.0 {
                let n_tex = textureSampleGrad(
                    normal_height_atlas,
                    normal_height_sampler,
                    atlas_uv,
                    grad_ddx,
                    grad_ddy,
                ).xyz * 2.0 - vec3<f32>(1.0);
                let fade = 1.0 - smoothstep(28.0, 72.0, cam_dist);
                let strength = select(0.55, 0.85, shader_cfg.profile_level >= 2u) * fade;
                let bumped = normalize(voxel_tbn(in.world_normal) * normalize(vec3<f32>(n_tex.xy * strength, max(n_tex.z, 0.2))));
                // Shadow bias must use the original flat face normal. Feeding
                // the normal-map detail into world_normal causes shadow acne
                // and stripes that follow the texture.
                pbr_input.N = bumped;
            }

            if effect_enabled(23u) {
                let wnoise = world_noise_xz(wp);
                if pbr_input.N.y > 0.7 || is_vegetation {
                    base.g = base.g * (1.0 + wnoise * 0.04);
                    base.r = base.r * (1.0 - wnoise * 0.02);
                }
            }
            // Overdrive kałuże: płytkie kałuże deszczowe generowane w PT Overdrive dla dodatkowych odbić
            // Tylko na płaskim terenie na zewnątrz (sky_light), nie w jaskiniach, nie na liściach
            if shader_cfg.overdrive_wetness > 0.01 && !is_vegetation && pbr_input.N.y > 0.75 && sky_light > 0.35 {
                let wet = shader_cfg.overdrive_wetness;
                // Maska kałuży: szum + płaskość + lekka animacja deszczu (rain_intensity)
                let puddle_noise = world_noise_xz(wp * 0.45) * 0.5 + 0.5;
                let slope_mask = smoothstep(0.75, 0.92, pbr_input.N.y);
                let height_var = fract(sin(dot(wp.xz, vec2<f32>(12.7, 48.3))) * 43758.5);
                let puddle_mask = clamp(puddle_noise * 0.6 + height_var * 0.3 + slope_mask * 0.4 - 0.35, 0.0, 1.0);
                let rain_ripple = sin(wp.x * 4.2 + wp.z * 3.7 + t * 6.0 * shader_cfg.rain_intensity) * 0.03 * shader_cfg.rain_intensity;
                let puddle_factor = clamp(puddle_mask * wet * (0.7 + rain_ripple), 0.0, 0.85);
                if puddle_factor > 0.02 {
                    // Mokra ziemia ciemniejsza, bardziej nasycona
                    base = mix(base, base * vec3<f32>(0.62, 0.68, 0.75), puddle_factor * 0.45);
                    // Gładkość kałuży jak lustro — przebija Cyberpunka w odbiciach
                    let target_rough = mix(pbr_input.material.perceptual_roughness, 0.06, puddle_factor);
                    pbr_input.material.perceptual_roughness = target_rough;
                    pbr_input.material.reflectance = mix(pbr_input.material.reflectance, vec3<f32>(0.35), puddle_factor * 0.6);
                    // Lekkie pofałdowanie tafli deszczem
                    let puddle_n = normalize(pbr_input.N + vec3<f32>(rain_ripple * 2.0, 0.0, rain_ripple * 1.5));
                    pbr_input.N = normalize(mix(pbr_input.N, puddle_n, puddle_factor * 0.3));
                    overdrive_puddle = puddle_factor;
                    overdrive_puddle_n = pbr_input.N;
                } else {
                    overdrive_puddle = 0.0;
                }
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
            let gi = select(vec3<f32>(0.0), hemisphere_gi(
                pbr_input.N,
                shader_cfg.sun_factor,
                shader_cfg.hemisphere_intensity * ambient_mul,
            ), effect_enabled(7u));
            pbr_input.diffuse_occlusion *=
                vec3<f32>(sky_curve) * (vec3<f32>(0.78 + 0.22 * ambient_mul) + gi);
            var spec_gate = sky_curve;
            if !is_vegetation && orm.g > 0.65 && orm.b < 0.05 {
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
    if shader_cfg.enabled != 0u && !is_water_surface && !is_vegetation && effect_enabled(7u) {
        let roughness = pbr_input.material.perceptual_roughness;
        let ndotv = clamp(dot(pbr_input.N, pbr_input.V), 0.0, 1.0);
        let f0 = mix(
            0.16 * pbr_input.material.reflectance * pbr_input.material.reflectance,
            albedo,
            pbr_input.material.metallic,
        );
        let fresnel = f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * pow(1.0 - ndotv, 5.0);
        let env = sky_environment(reflect(-pbr_input.V, pbr_input.N), roughness, shader_cfg.sun_factor);
        let clarity = (1.0 - roughness) * (1.0 - roughness * 0.55);
        out.color = vec4<f32>(out.color.rgb + env * fresnel * clarity * pbr_input.specular_occlusion, out.color.a);
    }
    // Kałuże Overdrive: SSR odbicia mokrej nawierzchni jak w Cyberpunk Overdrive — gracz, pochodnia, budynki w tafli
    if shader_cfg.overdrive_wetness > 0.01 && overdrive_puddle > 0.03 && !is_water_surface {
        let ndotv_p = clamp(dot(overdrive_puddle_n, pbr_input.V), 0.0, 1.0);
        let fresnel_p = 0.04 + 0.96 * pow(1.0 - ndotv_p, 5.0);
        let reflect_dir_p = reflect(-pbr_input.V, overdrive_puddle_n);
        var env_p = sky_environment(reflect_dir_p, 0.06, shader_cfg.sun_factor);
        // W Overdrive SSR zawsze włączony niezależnie od WaterSsr — to efekt fototrybu
        env_p = water_ssr(wp + vec3<f32>(0.0, 0.06, 0.0), reflect_dir_p, env_p);
        let puddle_strength = overdrive_puddle * fresnel_p * 0.72 * pbr_input.specular_occlusion;
        out.color = vec4<f32>(out.color.rgb + env_p * puddle_strength, out.color.a);
    }
    // Szkło i szyby: przeźroczyste bloki raytracing źle łapał, teraz kolorowe szkło jest farbowane kolorem obramówki
    // i daje odbicie RT (gracz, pochodnia, diamenty). Wykrywamy szkło po alfa < 0.98 (stained/clear glass, tinted_glass, pane).
    // SSR dla szkła używa tej samej trasy co woda, żeby odbijać obiekty w kadrze.
    if (shader_cfg.enabled != 0u || rt_mode) && (shader_cfg.is_water == 0u || is_glass) && !is_vegetation && (is_glass || voxel_color.a < 0.98) {
        let ndotv_g = clamp(dot(pbr_input.N, pbr_input.V), 0.0, 1.0);
        // Niska chropowatość szkła — szkło ma być gładkie i częściowo odbijające
        let glass_rough = select(0.08, 0.03, rt_mode);
        let glass_f0 = 0.04 + 0.02 * length(albedo - vec3<f32>(0.5)); // lekki tint F0 od koloru obramówki (barwione szkło)
        let fresnel_g = glass_f0 + (1.0 - glass_f0) * pow(1.0 - ndotv_g, 5.0);
        let reflect_dir_g = reflect(-pbr_input.V, pbr_input.N);
        var env_g = sky_environment(reflect_dir_g, glass_rough, shader_cfg.sun_factor);
        if (effect_enabled(10u) && shader_cfg.profile_level >= 1u) || rt_mode {
            env_g = water_ssr(wp, reflect_dir_g, env_g);
        }
        env_g += vec3<f32>(0.55, 0.65, 1.0) * shader_cfg.lightning * 0.8;
        // Barwienie odbicia kolorem szkła (ramka) + lekka poświata dla kolorowego szkła
        let tint = mix(vec3<f32>(1.0), albedo, 0.22);
        let glass_alpha = clamp(1.0 - voxel_color.a, 0.15, 0.65);
        let reflection_strength = select(0.55, 0.90, rt_mode);
        glass_reflection = env_g * vec3<f32>(fresnel_g) * tint * glass_alpha * reflection_strength * pbr_input.specular_occlusion;
        glass_fresnel = fresnel_g;
        out.color = vec4<f32>(out.color.rgb + env_g * vec3<f32>(fresnel_g) * tint * glass_alpha * reflection_strength * pbr_input.specular_occlusion, out.color.a);
        // Delikatne podbicie emisyjności dla powierzchni szkła przy świetle pochodni — diamenty/pochodnie lepiej się odbijają
        if torch_glow > 0.001 {
            out.color = vec4<f32>(out.color.rgb + tint * torch_glow * 0.06, out.color.a);
        }
    }
    if shader_cfg.enabled != 0u && !is_water_surface && touches_water && effect_enabled(11u) {
        let shadow = clamp(pbr_input.directional_shadow_factor, 0.18, 1.0);
        let sun = (0.14 + 0.86 * shader_cfg.sun_factor) * sky_curve * shadow;
        out.color = vec4<f32>(out.color.rgb + albedo * caustics(wp, in.world_normal, view_bindings::globals.time) * sun, out.color.a);
    }
    out.color = vec4<f32>(out.color.rgb + water_reflection + surface_emissive, out.color.a);

    // Soft, warm voxel torch illumination with contact AO, surface-normal
    // micro-relief, and gentle attenuation in bright outdoor daylight.
    if (shader_cfg.enabled == 0u || effect_enabled(14u)) && torch_glow > 0.0001 {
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
        if is_water_surface {
            torch_contrib *= 0.65;
        }
        out.color = vec4<f32>(out.color.rgb + torch_contrib, out.color.a);
    }

    out.color = main_pass_post_lighting_processing(pbr_input, out.color);

    if shader_cfg.enabled != 0u && effect_enabled(13u) {
        var rgb = adjust_saturation(out.color.rgb, shader_cfg.saturation);
        rgb = color_grade(rgb, shader_cfg.warmth, shader_cfg.sun_factor, shader_cfg.shadow_boost);
        out.color = vec4<f32>(max(rgb, vec3<f32>(0.0)), out.color.a);
    }

    // Solari 0.20 shades TLAS hits as opaque BRDF surfaces. For RT scenes,
    // composite the stained-glass tint over its screen-space transmitted HDR
    // background while the ray-traced lighting supplies that background.
    if is_glass && shader_cfg.rt_colored_glass != 0u {
        @if(VIEW_TRANSMISSION_TEXTURE) {
            let viewport = view_bindings::view.main_pass_viewport;
            let tx_dims = max(vec2<f32>(textureDimensions(view_bindings::view_transmission_texture)), vec2<f32>(1.0));
            let uv = (in.position.xy - viewport.xy) / max(viewport.zw, vec2<f32>(1.0));
            let transmitted = textureSampleLevel(
                view_bindings::view_transmission_texture,
                view_bindings::view_transmission_sampler,
                (viewport.xy + uv * viewport.zw) / tx_dims,
                0.0,
            ).rgb;
            // Stained glass should visibly tint transmitted light instead of
            // washing it toward white. Keep a little neutral floor for detail.
            let glass_tint = mix(
                vec3<f32>(0.35),
                pow(max(albedo, vec3<f32>(0.003)), vec3<f32>(0.72)),
                0.88,
            );
            out.color = vec4<f32>(transmitted * glass_tint * (1.0 - glass_fresnel) + glass_reflection, 1.0);
        }
    }

    if shader_cfg.is_water == 0u {
        // Lossless f16 packing of outdoor sky-gate (4 bits) + PBR ORM smoothness (6 bits)
        // for the hardware ray-query RT Shadows & Experimental RT Reflections pass.
        let sky_gate = clamp(smoothstep(0.02, 0.25, sky_light), 0.0, 1.0);
        let q_sky = floor(sky_gate * 15.0 + 0.5);
        let q_smooth = clamp(1.0 - pbr_input.material.perceptual_roughness, 0.0, 1.0) * 0.9375;
        out.color.a = (q_sky + q_smooth) * 0.0625;
    }

    return out;
}
