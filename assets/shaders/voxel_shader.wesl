import bevy_pbr::render::pbr_types;
import bevy_pbr::render::pbr_bindings;
import bevy_pbr::render::pbr_functions::alpha_discard;
import bevy_pbr::render::pbr_fragment::pbr_input_from_standard_material;
import bevy_pbr::render::forward_io::{VertexOutput, FragmentOutput};
import bevy_pbr::render::pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing};
import bevy_pbr::render::pbr_types::STANDARD_MATERIAL_FLAGS_UNLIT_BIT;
import bevy_pbr::render::mesh_view_bindings::view;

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

// Minecraft-like light curve: maps a normalized light level (0..1, i.e.
// level/15) to perceived brightness. Minecraft's light table is roughly
// linear with slightly lifted mid levels (level 7/15 ~= 50% bright).
// The old code used pow(x, 2.2) for torch light and pow(x, 1.6) for sky
// light, which crushed mid levels (7/15 -> 19% / 30%) and made torches
// useless beyond 2-3 blocks. pow(x, 0.75) approximates the vanilla curve.
fn minecraft_brightness(level: f32) -> f32 {
    return pow(clamp(level, 0.0, 1.0), 0.75);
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
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let wp = in.world_position.xyz;
    let cam_dist = distance(wp, view.world_position);

    var atlas_uv = in.uv;
    var grad_ddx = dpdx(in.uv);
    var grad_ddy = dpdy(in.uv);

    if in.uv.x >= 5.0 {
        let tile = floor(in.uv - vec2<f32>(10.0));
        let cols = 8.0;
        let tile_span = 1.0 / cols;
        let inset = 0.004;
        let n = abs(in.world_normal);
        var deriv_pos: vec2<f32>;
        if n.y > 0.5 {
            deriv_pos = wp.xz;
        } else if n.x > 0.5 {
            deriv_pos = vec2<f32>(wp.z, -wp.y);
        } else {
            deriv_pos = vec2<f32>(wp.x, -wp.y);
        }
        let local_uv = fract(deriv_pos);
        let uv_min = tile * tile_span + vec2<f32>(inset);
        let uv_size = tile_span - 2.0 * inset;
        grad_ddx = dpdx(deriv_pos) * uv_size;
        grad_ddy = dpdy(deriv_pos) * uv_size;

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
    var block_light = 0.0;
    var is_vegetation = false;
    @if(VERTEX_UVS_B) {
        sky_light = clamp(in.uv_b.x, 0.0, 1.0);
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

    // Voxel light (Minecraft-style): sky and torch light are combined by max().
    // Computed outside the `enabled` check so torches still light the world
    // when the shader pack is disabled.
    let sky_brightness = minecraft_brightness(sky_light);
    let torch_brightness = minecraft_brightness(block_light);
    let combined_brightness = max(sky_brightness, torch_brightness);
    // Scale sky brightness by sun_factor so torches placed outdoors still glow at night.
    let effective_sky = sky_brightness * clamp(shader_cfg.sun_factor, 0.08, 1.0);
    let torch_excess = clamp(torch_brightness - effective_sky, 0.0, 1.0);
    // Albedo (texture colour) saved before base_color is overwritten below.
    let albedo = pbr_input.material.base_color.rgb;

    if shader_cfg.enabled != 0u {
        let t = shader_cfg.time;

        if shader_cfg.is_water != 0u {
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
            var water_rgb = mix(pbr_input.material.base_color.rgb, sky_tint, fresnel * 0.60)
                + vec3<f32>(crest);
            // Voxel light (sky/torch) so water goes dark in caves and glows near torches.
            water_rgb = water_rgb * max(combined_brightness, 0.10);
            pbr_input.material.base_color = vec4<f32>(water_rgb, pbr_input.material.base_color.a);
            pbr_input.material.perceptual_roughness = 0.06;
        } else {
            var base = albedo;

            let orm = textureSampleGrad(orm_atlas, orm_sampler, atlas_uv, grad_ddx, grad_ddy);
            base = base * mix(1.0, orm.r, 0.45 * shader_cfg.ao_strength);
            if !is_vegetation {
                pbr_input.material.perceptual_roughness = mix(orm.g, 0.25, orm.b);
            }

            if shader_cfg.profile_level >= 2u && !is_vegetation && cam_dist < 48.0 {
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
                    normalize(pbr_input.N) + (tang * n_tex.x + bitang * n_tex.y) * (0.45 * fade)
                );
                pbr_input.N = bumped;
                pbr_input.world_normal = bumped;
            }

            let wnoise = world_noise_xz(wp);
            if pbr_input.N.y > 0.7 || is_vegetation {
                base.g = base.g * (1.0 + wnoise * 0.04);
                base.r = base.r * (1.0 - wnoise * 0.02);
            }
            @if(VERTEX_UVS_B) {
                if in.uv_b.y > 3.5 {
                    let breeze = sin(t * 1.65 + wp.x * 0.45 + wp.z * 0.40 + wp.y * 0.25);
                    base *= 1.0 + breeze * 0.032;
                }
            }

            // Sky light with the Minecraft-like curve (was pow(x, 1.6), too dark).
            let sky_curve = mix(0.10, 1.0, sky_brightness);
            let gi = hemisphere_gi(pbr_input.N, shader_cfg.sun_factor, shader_cfg.hemisphere_intensity);
            base = base * sky_curve + gi * sky_curve * 0.20;

            // Warm tint baked into the albedo where torch light dominates.
            // (The actual torch brightness is added after PBR lighting below,
            // so it is not dimmed by sun/ambient at night.)
            base = base * mix(vec3<f32>(1.0), vec3<f32>(1.18, 0.92, 0.68), torch_excess * 0.6);

            pbr_input.material.base_color = vec4<f32>(base, pbr_input.material.base_color.a);
        }
    }

    var out: FragmentOutput;
    if (pbr_input.material.flags & STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u {
        out.color = apply_pbr_lighting(pbr_input);
    } else {
        out.color = pbr_input.material.base_color;
    }

    // Torch glow is added AFTER PBR lighting (emissive-like), so it is not
    // multiplied by sun/ambient and stays visible at night / in caves.
    // It fills the gap between sky brightness and torch brightness, like
    // Minecraft's max(sky, block) light combine. Runs even when the shader
    // pack is disabled so torches always work.
    if torch_excess > 0.01 {
        let torch_color = vec3<f32>(1.0, 0.60, 0.26);
        out.color = vec4<f32>(
            out.color.rgb + albedo * torch_color * torch_excess * 1.15,
            out.color.a,
        );
    }

    out.color = main_pass_post_lighting_processing(pbr_input, out.color);

    if shader_cfg.enabled != 0u {
        var rgb = adjust_saturation(out.color.rgb, shader_cfg.saturation);
        rgb = color_grade(rgb, shader_cfg.warmth, shader_cfg.sun_factor, shader_cfg.shadow_boost);
        out.color = vec4<f32>(max(rgb, vec3<f32>(0.0)), out.color.a);
    }

    return out;
}
