#import bevy_pbr::{
    pbr_types,
    pbr_bindings,
    pbr_functions::alpha_discard,
    pbr_fragment::pbr_input_from_standard_material,
    forward_io::{VertexOutput, FragmentOutput},
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
    pbr_types::STANDARD_MATERIAL_FLAGS_UNLIT_BIT,
    mesh_view_bindings::view,
}

struct VoxelShaderUniform {
    time: f32,
    enabled: u32,
    is_water: u32,
    sun_factor: f32,
    water_wave_strength: f32,
    warmth: f32,
    saturation: f32,
    shadow_boost: f32,
    ao_strength: f32,
    hemisphere_intensity: f32,
    wind_strength: f32,
    profile_level: u32,
}

@group(2) @binding(100)
var<uniform> shader_cfg: VoxelShaderUniform;
@group(2) @binding(101)
var normal_height_atlas: texture_2d<f32>;
@group(2) @binding(102)
var normal_height_sampler: sampler;
@group(2) @binding(103)
var orm_atlas: texture_2d<f32>;
@group(2) @binding(104)
var orm_sampler: sampler;
@group(2) @binding(105)
var animation_metadata_atlas: texture_2d<f32>;

struct AtlasFrameSelection {
    current: vec2<f32>,
    next: vec2<f32>,
    blend: f32,
}

fn atlas_animation_frames(base_tile: vec2<f32>, time_seconds: f32) -> AtlasFrameSelection {
    var selection = AtlasFrameSelection(base_tile, base_tile, 0.0);
    let descriptor = vec4<u32>(round(
        textureLoad(animation_metadata_atlas, vec2<i32>(base_tile), 0) * 255.0,
    ));
    if (descriptor.b == 0u) {
        return selection;
    }
    let first_frame = descriptor.r + (descriptor.g << 8u);
    let frame_count = descriptor.b;
    var total_ticks = 0u;
    for (var frame_scan = 0u; frame_scan < frame_count; frame_scan = frame_scan + 1u) {
        let frame_slot = first_frame + frame_scan;
        let frame_time = vec4<u32>(round(textureLoad(
            animation_metadata_atlas,
            vec2<i32>(i32(frame_slot % 42u), i32(frame_slot / 42u + 42u)),
            0,
        ) * 255.0));
        total_ticks += max(frame_time.r + (frame_time.g << 8u), 1u);
    }
    let cycle_ticks = max(total_ticks, 1u);
    let elapsed_ticks = max(time_seconds, 0.0) * 20.0;
    var frame_elapsed = elapsed_ticks
        - floor(elapsed_ticks / f32(cycle_ticks)) * f32(cycle_ticks);
    var frame_index = 0u;
    var frame_duration = 1u;
    for (var frame_scan = 0u; frame_scan < frame_count; frame_scan = frame_scan + 1u) {
        let frame_slot = first_frame + frame_scan;
        let frame_time = vec4<u32>(round(textureLoad(
            animation_metadata_atlas,
            vec2<i32>(i32(frame_slot % 42u), i32(frame_slot / 42u + 42u)),
            0,
        ) * 255.0));
        let duration = max(frame_time.r + (frame_time.g << 8u), 1u);
        if (frame_elapsed < f32(duration)) {
            frame_index = frame_scan;
            frame_duration = duration;
            break;
        }
        frame_elapsed -= f32(duration);
    }
    let current_frame = first_frame + frame_index;
    let next_frame = first_frame + ((frame_index + 1u) % frame_count);
    selection.current = vec2<f32>(f32(current_frame % 42u), f32(current_frame / 42u));
    selection.next = vec2<f32>(f32(next_frame % 42u), f32(next_frame / 42u));
    if (descriptor.a > 0u) {
        selection.blend = clamp(frame_elapsed / f32(frame_duration), 0.0, 1.0);
    }
    return selection;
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

    c = pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.03));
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
    let sky_day = vec3<f32>(0.48, 0.68, 0.96);
    let sky_night = vec3<f32>(0.05, 0.07, 0.14);
    let sky_col = mix(sky_night, sky_day, sun_factor);
    let ground_col = vec3<f32>(0.20, 0.18, 0.13);
    let sky_weight = clamp(normal.y * 0.5 + 0.5, 0.0, 1.0);
    return mix(ground_col, sky_col, sky_weight) * intensity;
}

// Smooth sky-light attenuation curve: keeps deep caves genuinely dim (5%
// ambient floor) while preserving clear gradients at cave entrances.
fn smooth_sky_curve(level: f32) -> f32 {
    let l = clamp(level, 0.0, 1.0);
    return mix(0.05, 1.0, pow(l, 1.15));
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
    if (an.x <= an.y && an.x <= an.z) {
        up = vec3<f32>(1.0, 0.0, 0.0);
    } else if (an.y <= an.x && an.y <= an.z) {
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
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let wp = in.world_position.xyz;
    let cam_dist = distance(wp, view.world_position);

    var atlas_uv = in.uv;
    var grad_ddx = dpdx(in.uv);
    var grad_ddy = dpdy(in.uv);

    if (in.uv.x >= 5.0) {
        let source_uv = in.uv;
        let source_uv_ddx = dpdx(source_uv);
        let source_uv_ddy = dpdy(source_uv);
        let uv_is_explicit = dot(source_uv_ddx, source_uv_ddx)
            + dot(source_uv_ddy, source_uv_ddy) > 0.000001;
        let base_tile = floor(source_uv - vec2<f32>(10.0));
        let selection = atlas_animation_frames(base_tile, shader_cfg.time);
        let cols = 42.0;
        let tile_span = 1.0 / cols;
        let inset = tile_span * 0.02;
        var local_uv: vec2<f32>;
        var deriv_ddx: vec2<f32>;
        var deriv_ddy: vec2<f32>;
        if (uv_is_explicit) {
            local_uv = fract(source_uv - vec2<f32>(10.0));
            deriv_ddx = source_uv_ddx;
            deriv_ddy = source_uv_ddy;
        } else {
            let n = abs(in.world_normal);
            var deriv_pos: vec2<f32>;
            if (n.y > 0.5) {
                deriv_pos = wp.xz;
            } else if (n.x > 0.5) {
                deriv_pos = vec2<f32>(wp.z, -wp.y);
            } else {
                deriv_pos = vec2<f32>(wp.x, -wp.y);
            }
            local_uv = fract(deriv_pos);
            deriv_ddx = dpdx(deriv_pos);
            deriv_ddy = dpdy(deriv_pos);
        }
        let uv_size = tile_span - 2.0 * inset;
        grad_ddx = deriv_ddx * uv_size;
        grad_ddy = deriv_ddy * uv_size;
        let uv_min = selection.current * tile_span + vec2<f32>(inset);
        atlas_uv = uv_min + local_uv * uv_size;
        var tex_color = textureSampleGrad(
            pbr_bindings::base_color_texture,
            pbr_bindings::base_color_sampler,
            atlas_uv,
            grad_ddx,
            grad_ddy,
        );
        if (selection.blend > 0.0) {
            let next_uv = selection.next * tile_span + vec2<f32>(inset) + local_uv * uv_size;
            let next_color = textureSampleGrad(
                pbr_bindings::base_color_texture,
                pbr_bindings::base_color_sampler,
                next_uv,
                grad_ddx,
                grad_ddy,
            );
            tex_color = mix(tex_color, next_color, selection.blend);
        }
        pbr_input.material.base_color = tex_color * in.color;
    }

    pbr_input.material.base_color = alpha_discard(pbr_input.material, pbr_input.material.base_color);

    var sky_light = 1.0;
    var block_light = 0.0;
    var is_vegetation = false;
#ifdef VERTEX_UVS_B
    sky_light = clamp(in.uv_b.x, 0.0, 1.0);
    if (in.uv_b.y > 3.5) {
        is_vegetation = true;
        block_light = clamp(in.uv_b.y - 4.0, 0.0, 1.0);
    } else if (in.uv_b.y > 1.5) {
        is_vegetation = true;
        block_light = clamp(in.uv_b.y - 2.0, 0.0, 1.0);
    } else {
        block_light = clamp(in.uv_b.y, 0.0, 1.0);
    }
#endif

    let sky_curve = smooth_sky_curve(sky_light);
    let torch_glow = smooth_torch_falloff(block_light);
    // Albedo (texture colour + vertex AO) saved before base_color is adjusted below.
    let albedo = pbr_input.material.base_color.rgb;
    var contact_ao = 1.0;

    if (shader_cfg.enabled != 0u) {
        let t = shader_cfg.time;

        if (shader_cfg.is_water != 0u) {
            let w1 = sin(wp.x * 2.3 + t * 1.9 + wp.z * 0.7);
            let w2 = cos(wp.z * 2.9 - t * 1.5 + wp.x * 0.9);
            let wave = (w1 + w2) * 0.5 * shader_cfg.water_wave_strength;

            let perturbed_n = normalize(vec3<f32>(
                pbr_input.N.x + wave * 0.45,
                pbr_input.N.y,
                pbr_input.N.z + (w1 - w2) * 0.25 * shader_cfg.water_wave_strength,
            ));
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
            let water_rgb = mix(pbr_input.material.base_color.rgb, reflected_sky, fresnel * 0.60)
                + vec3<f32>(crest * sky_curve);
            pbr_input.material.base_color = vec4<f32>(water_rgb, pbr_input.material.base_color.a);
            pbr_input.material.perceptual_roughness = 0.06;
            pbr_input.diffuse_occlusion *= vec3<f32>(sky_curve);
            pbr_input.specular_occlusion *= sky_curve;
            pbr_input.directional_shadow_factor *= smoothstep(0.02, 0.25, sky_light);
        } else {
            var base = albedo;

            let orm = textureSampleGrad(orm_atlas, orm_sampler, atlas_uv, grad_ddx, grad_ddy);
            contact_ao = mix(1.0, orm.r, 0.45 * shader_cfg.ao_strength);
            base = base * contact_ao;
            if (!is_vegetation) {
                pbr_input.material.perceptual_roughness = mix(orm.g, 0.25, orm.b);
            }

            if (shader_cfg.profile_level >= 2u && !is_vegetation && cam_dist < 48.0) {
                let n_abs = abs(in.world_normal);
                var tang: vec3<f32>;
                var bitang: vec3<f32>;
                if (n_abs.y > 0.5) {
                    tang = vec3<f32>(1.0, 0.0, 0.0);
                    bitang = vec3<f32>(0.0, 0.0, 1.0);
                } else if (n_abs.x > 0.5) {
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
                    normalize(pbr_input.N) + (tang * n_tex.x + bitang * n_tex.y) * (0.45 * fade)
                );
                pbr_input.N = bumped;
                pbr_input.world_normal = bumped;
            }

            let wnoise = world_noise_xz(wp);
            if (pbr_input.N.y > 0.7 || is_vegetation) {
                base.g = base.g * (1.0 + wnoise * 0.04);
                base.r = base.r * (1.0 - wnoise * 0.02);
            }

            // Attenuate ambient sky/IBL and sun shadowing inside caves without
            // dimming material albedo so dynamic PointLights (held torch) illuminate
            // underground stone at full fidelity.
            let gi = hemisphere_gi(pbr_input.N, shader_cfg.sun_factor, shader_cfg.hemisphere_intensity);
            pbr_input.diffuse_occlusion *= vec3<f32>(sky_curve) * (vec3<f32>(1.0) + gi * 0.85);
            pbr_input.specular_occlusion *= sky_curve;
            pbr_input.directional_shadow_factor *= smoothstep(0.02, 0.25, sky_light);

            pbr_input.material.base_color = vec4<f32>(base, pbr_input.material.base_color.a);
        }
    } else {
        pbr_input.diffuse_occlusion *= vec3<f32>(sky_curve);
        pbr_input.specular_occlusion *= sky_curve;
        pbr_input.directional_shadow_factor *= smoothstep(0.02, 0.25, sky_light);
    }

    var out: FragmentOutput;
    if ((pbr_input.material.flags & STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u) {
        out.color = apply_pbr_lighting(pbr_input);
    } else {
        out.color = pbr_input.material.base_color;
    }

    // Soft, warm voxel torch illumination with contact AO, surface-normal
    // micro-relief, and gentle attenuation in bright outdoor daylight.
    if (torch_glow > 0.0001) {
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
        if (shader_cfg.is_water != 0u) {
            torch_contrib *= 0.65;
        }
        out.color = vec4<f32>(out.color.rgb + torch_contrib, out.color.a);
    }

    out.color = main_pass_post_lighting_processing(pbr_input, out.color);

    if (shader_cfg.enabled != 0u) {
        var rgb = adjust_saturation(out.color.rgb, shader_cfg.saturation);
        rgb = color_grade(rgb, shader_cfg.warmth, shader_cfg.sun_factor, shader_cfg.shadow_boost);
        out.color = vec4<f32>(max(rgb, vec3<f32>(0.0)), out.color.a);
    }

    return out;
}
