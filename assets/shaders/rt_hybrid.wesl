// PalmBeach Engine — Hardware Ray-Query (VK_KHR_ray_query) Hybrid Compute Pass
// 1. Ray-Traced Contact-Hardening Sun Shadows (RT Shadows Shader Mode)
// 2. Experimental Hardware Ray-Traced Water & Glossy PBR Reflections

import bevy_render::view::View;
import bevy_solari::scene::bindings::{
    trace_ray,
    resolve_ray_hit_full,
    materials,
    material_ids,
    textures,
    samplers,
};

enable wgpu_ray_query;

struct RtHybridUniform {
    // xyz = sun_dir (pointing toward light), w = sun_factor (0..1)
    sun_dir_and_factor: vec4<f32>,
    // rgb = linear sun/moon radiance tint, w = sun_shadow_strength (0..1)
    sun_color_and_strength: vec4<f32>,
    // rgb = linear sky zenith tint, w = elapsed_time
    sky_zenith_and_time: vec4<f32>,
    // rgb = linear sky horizon/fog tint, w = fog_end_distance
    sky_horizon_and_fog_end: vec4<f32>,
    // x = rt_shadows_enabled, y = rt_reflections_enabled, z = solari_gi_active, w = frame_index
    flags: vec4<u32>,
}

@group(1) @binding(0) var color_input: texture_2d<f32>;
@group(1) @binding(1) var color_output: texture_storage_2d<rgba16float, write>;
@group(1) @binding(2) var depth_buffer: texture_depth_2d;
@group(1) @binding(3) var<uniform> view: View;
@group(1) @binding(4) var<uniform> rt_cfg: RtHybridUniform;

const PI: f32 = 3.14159265359;
const WATER_ROUGHNESS_CUTOFF: f32 = 0.01;

fn ign_noise(px: vec2<u32>, frame: u32, salt: u32) -> vec2<f32> {
    let f = f32((frame * 59u + salt * 17u) & 1023u);
    let p = vec2<f32>(px) + vec2<f32>(f * 5.588238, f * 3.22141);
    let n1 = fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
    let n2 = fract(52.9829189 * fract(dot(p + vec2<f32>(19.19, 47.73), vec2<f32>(0.06711056, 0.00583715))));
    return vec2<f32>(n1, n2);
}

fn build_orthonormal_basis(n: vec3<f32>) -> mat2x3<f32> {
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.92);
    let t = normalize(cross(up, n));
    let b = cross(n, t);
    return mat2x3<f32>(t, b);
}

fn sample_disk(u: vec2<f32>) -> vec2<f32> {
    let r = sqrt(max(u.x, 0.0));
    let phi = 2.0 * PI * u.y;
    return vec2<f32>(r * cos(phi), r * sin(phi));
}

fn reconstruct_world_pos(px: vec2<u32>, depth: f32, view_size: vec2<f32>, world_from_clip: mat4x4<f32>) -> vec3<f32> {
    let uv = (vec2<f32>(px) + 0.5) / view_size;
    let xy_ndc = (uv - vec2<f32>(0.5)) * vec2<f32>(2.0, -2.0);
    let wp = world_from_clip * vec4<f32>(xy_ndc, depth, 1.0);
    return wp.xyz / wp.w;
}

fn safe_pow(base: f32, exp_val: f32) -> f32 {
    return pow(max(base, 1e-5), exp_val);
}

fn pow5(x: f32) -> f32 {
    let c = clamp(x, 0.0, 1.0);
    let c2 = c * c;
    return c2 * c2 * c;
}

fn eval_sky_radiance(
    dir: vec3<f32>,
    sun_dir: vec3<f32>,
    sun_factor: f32,
    sun_color: vec3<f32>,
    zenith: vec3<f32>,
    horizon: vec3<f32>,
) -> vec3<f32> {
    let up_t = safe_pow(clamp(dir.y * 0.85 + 0.15, 0.0, 1.0), 0.65);
    var sky = mix(horizon, zenith, up_t);
    let sun_cos = max(dot(dir, sun_dir), 0.0);
    // Atmospheric Mie halo + crisp solar specular disc
    let halo = safe_pow(sun_cos, 12.0) * (0.28 * sun_factor + 0.04);
    let disc = smoothstep(0.9992, 0.99985, sun_cos) * (4.5 * sun_factor + 0.25);
    sky += sun_color * (halo + disc);
    if dir.y < 0.0 {
        sky *= mix(1.0, 0.42, clamp(-dir.y * 3.0, 0.0, 1.0));
    }
    return max(sky, vec3<f32>(0.004));
}

// Alpha of the occluder texel at a ray hit. Cutout blocks (leaves, flowers,
// grates, panes) and transparent blocks must shape shadows like their textures
// instead of casting full squares.
fn occluder_alpha(ray_hit: RayIntersection, uv: vec2<f32>) -> f32 {
    let material = materials[material_ids[ray_hit.instance_custom_data]];
    if material.base_color_texture_id == 0xFFFFFFFFu {
        return 1.0;
    }
    return textureSampleLevel(
        textures[material.base_color_texture_id],
        samplers[material.base_color_texture_id],
        uv,
        0.0,
    ).a;
}

fn trace_sun_transmittance(
    origin: vec3<f32>,
    geom_normal: vec3<f32>,
    ray_dir: vec3<f32>,
) -> vec3<f32> {
    var cur_origin = origin + geom_normal * 0.028;
    var transmittance = vec3<f32>(1.0);
    for (var step = 0u; step < 3u; step = step + 1u) {
        let hit = trace_ray(cur_origin, ray_dir, 0.015, 220.0, RAY_FLAG_NONE);
        if hit.kind == RAY_QUERY_INTERSECTION_NONE {
            return transmittance;
        }
        let resolved = resolve_ray_hit_full(hit);
        if resolved.material.roughness < WATER_ROUGHNESS_CUTOFF {
            // Translucent water surface: tint underwater sunlight cool aqua and continue testing terrain above!
            transmittance *= vec3<f32>(0.74, 0.91, 1.0) * 0.84;
            cur_origin = resolved.world_position + ray_dir * 0.045;
            continue;
        }
        if occluder_alpha(hit, resolved.uv) < 0.5 {
            // Cutout texel (leaf hole, flower gaps, grate holes): sunlight
            // passes through, shaping the shadow like the texture.
            cur_origin = resolved.world_position + ray_dir * 0.045;
            continue;
        }
        return vec3<f32>(0.0);
    }
    return transmittance;
}

fn shade_reflected_hit(
    ray_hit: RayIntersection,
    refl_dir: vec3<f32>,
    travel_before: f32,
    sun_dir: vec3<f32>,
    sun_factor: f32,
    sun_color: vec3<f32>,
    zenith: vec3<f32>,
    horizon: vec3<f32>,
    fog_end: f32,
) -> vec3<f32> {
    let hit = resolve_ray_hit_full(ray_hit);
    var n = hit.world_normal;
    if dot(n, -refl_dir) < 0.0 {
        n = -n;
    }

    let ndotl = max(dot(n, sun_dir), 0.0);
    var sun_vis = 0.0;
    if ndotl > 0.01 && sun_factor > 0.02 {
        var shadow_origin = hit.world_position + hit.geometric_world_normal * 0.035;
        sun_vis = 1.0;
        for (var step = 0u; step < 3u; step = step + 1u) {
            let sh = trace_ray(shadow_origin, sun_dir, 0.02, 160.0, RAY_FLAG_NONE);
            if sh.kind == RAY_QUERY_INTERSECTION_NONE {
                break;
            }
            let sh_resolved = resolve_ray_hit_full(sh);
            if sh_resolved.material.roughness < WATER_ROUGHNESS_CUTOFF
                || occluder_alpha(sh, sh_resolved.uv) < 0.5
            {
                shadow_origin = sh_resolved.world_position + sun_dir * 0.045;
                continue;
            }
            sun_vis = 0.0;
            break;
        }
    }

    let hemi = mix(horizon * 0.45, zenith * 0.85 + vec3<f32>(0.04), clamp(n.y * 0.5 + 0.5, 0.0, 1.0));
    let ambient = hemi * mix(0.22, 0.52, sun_factor) + vec3<f32>(0.018);
    let direct = sun_color * (ndotl * sun_vis * (1.55 * sun_factor + 0.08));
    var radiance = hit.material.base_color * (ambient + direct) + hit.material.emissive * 2.4;

    let total_dist = travel_before + ray_hit.t;
    let fog_start = max(fog_end * 0.55, 28.0);
    let fog_t = clamp((total_dist - fog_start) / max(fog_end - fog_start, 1.0), 0.0, 1.0);
    radiance = mix(radiance, horizon, fog_t);
    return max(radiance, vec3<f32>(0.0));
}

@compute @workgroup_size(8, 8, 1)
fn rt_hybrid_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let vp_size = vec2<u32>(max(vec2<f32>(1.0), view.main_pass_viewport.zw));
    let px = gid.xy;
    if px.x >= vp_size.x || px.y >= vp_size.y {
        return;
    }

    let src_rgba = textureLoad(color_input, px, 0);
    let rt_shadows_on = rt_cfg.flags.x != 0u;
    let rt_refl_on = rt_cfg.flags.y != 0u;
    let solari_gi_on = rt_cfg.flags.z != 0u;
    let frame_idx = rt_cfg.flags.w;

    if !rt_shadows_on && !rt_refl_on {
        textureStore(color_output, px, vec4<f32>(src_rgba.rgb, 1.0));
        return;
    }

    let view_size = vec2<f32>(vp_size);
    let max_px = vp_size - vec2<u32>(1u, 1u);
    let d_c = textureLoad(depth_buffer, px, 0);
    let has_opaque = d_c >= 1e-6;

    let sun_dir = normalize(rt_cfg.sun_dir_and_factor.xyz);
    let sun_factor = rt_cfg.sun_dir_and_factor.w;
    let sun_color = rt_cfg.sun_color_and_strength.xyz;
    let sun_strength = rt_cfg.sun_color_and_strength.w;
    let sky_zenith = rt_cfg.sky_zenith_and_time.xyz;
    let t = rt_cfg.sky_zenith_and_time.w;
    let sky_horizon = rt_cfg.sky_horizon_and_fog_end.xyz;
    let fog_end = rt_cfg.sky_horizon_and_fog_end.w;

    var rgb = src_rgba.rgb;

    var p_opaque = vec3<f32>(0.0);
    var primary_dir = vec3<f32>(0.0, 0.0, -1.0);
    var dist_to_opaque = 320.0;

    if has_opaque {
        p_opaque = reconstruct_world_pos(px, d_c, view_size, view.world_from_clip);
        let to_surf = p_opaque - view.world_position;
        dist_to_opaque = length(to_surf);
        primary_dir = to_surf / max(dist_to_opaque, 1e-4);
    } else {
        let p_far = reconstruct_world_pos(px, 1e-4, view_size, view.world_from_clip);
        primary_dir = normalize(p_far - view.world_position);
    }

    // -------------------------------------------------------------------------
    // Check if primary camera ray intersects a transparent water surface before opaque terrain
    // -------------------------------------------------------------------------
    var hit_water = false;
    var water_pos = vec3<f32>(0.0);
    var water_geom_n = vec3<f32>(0.0, 1.0, 0.0);
    var water_dist = 0.0;

    if rt_refl_on && dist_to_opaque > 0.12 {
        var cur_t_min = 0.08;
        let max_t = min(dist_to_opaque - 0.035, 260.0);
        if max_t > cur_t_min {
            for (var ws = 0u; ws < 2u; ws = ws + 1u) {
                let phit = trace_ray(view.world_position, primary_dir, cur_t_min, max_t, RAY_FLAG_NONE);
                if phit.kind == RAY_QUERY_INTERSECTION_NONE {
                    break;
                }
                let psurf = resolve_ray_hit_full(phit);
                if psurf.material.roughness < WATER_ROUGHNESS_CUTOFF {
                    hit_water = true;
                    water_pos = psurf.world_position;
                    water_geom_n = psurf.geometric_world_normal;
                    if dot(water_geom_n, -primary_dir) < 0.0 {
                        water_geom_n = -water_geom_n;
                    }
                    water_dist = phit.t;
                    break;
                }
                cur_t_min = phit.t + 0.05;
                if cur_t_min >= max_t {
                    break;
                }
            }
        }
    }

    // Reconstruct silhouette-safe geometric normal on opaque voxel geometry when needed
    var n_geom = vec3<f32>(0.0, 1.0, 0.0);
    if has_opaque && (rt_shadows_on || (rt_refl_on && !hit_water)) {
        let px_r = min(px + vec2<u32>(1u, 0u), max_px);
        let px_l = vec2<u32>(select(0u, px.x - 1u, px.x > 0u), px.y);
        let px_d = min(px + vec2<u32>(0u, 1u), max_px);
        let px_u = vec2<u32>(px.x, select(0u, px.y - 1u, px.y > 0u));

        let d_r = textureLoad(depth_buffer, px_r, 0);
        let d_l = textureLoad(depth_buffer, px_l, 0);
        let d_d = textureLoad(depth_buffer, px_d, 0);
        let d_u = textureLoad(depth_buffer, px_u, 0);

        let use_r = abs(d_r - d_c) < abs(d_l - d_c) && px.x < max_px.x;
        let use_d = abs(d_d - d_c) < abs(d_u - d_c) && px.y < max_px.y;

        let dx_pos = select(
            p_opaque - reconstruct_world_pos(px_l, d_l, view_size, view.world_from_clip),
            reconstruct_world_pos(px_r, d_r, view_size, view.world_from_clip) - p_opaque,
            use_r,
        );
        let dy_pos = select(
            p_opaque - reconstruct_world_pos(px_u, d_u, view_size, view.world_from_clip),
            reconstruct_world_pos(px_d, d_d, view_size, view.world_from_clip) - p_opaque,
            use_d,
        );

        let raw_n = cross(dy_pos, dx_pos);
        let n_len = length(raw_n);
        if n_len > 1e-8 {
            n_geom = raw_n / n_len;
            if dot(n_geom, -primary_dir) < 0.0 {
                n_geom = -n_geom;
            }
        }
    }

    // Unpack sky_gate + block_smoothness encoded by voxel_shader.wesl on non-water opaque pixels
    var sky_gate = 1.0;
    var block_smoothness = 0.18;
    if !solari_gi_on && !hit_water && has_opaque {
        let packed = clamp(src_rgba.a, 0.0, 0.999) * 16.0;
        sky_gate = clamp(floor(packed) / 15.0, 0.0, 1.0);
        block_smoothness = clamp(fract(packed) / 0.9375, 0.0, 1.0);
    }

    // =========================================================================
    // 1. HARDWARE RAY-TRACED SUN SHADOWS (RT Shadows-Only Shader Mode)
    // =========================================================================
    if rt_shadows_on && has_opaque && sun_strength > 0.01 && sky_gate > 0.01 && dist_to_opaque < 240.0 {
        let ndotl = clamp((dot(n_geom, sun_dir) + 0.08) / 1.08, 0.0, 1.0);
        if ndotl > 0.005 {
            let sun_basis = build_orthonormal_basis(sun_dir);
            let sun_cone_radius = 0.0165;

            let u0 = ign_noise(px, frame_idx, 0u);
            let d0 = sample_disk(u0) * sun_cone_radius;
            let ray0 = normalize(sun_dir + sun_basis[0] * d0.x + sun_basis[1] * d0.y);
            let vis0 = trace_sun_transmittance(p_opaque, n_geom, ray0);

            let u1 = ign_noise(px, frame_idx, 1u);
            let d1 = sample_disk(u1) * sun_cone_radius;
            let ray1 = normalize(sun_dir + sun_basis[0] * d1.x + sun_basis[1] * d1.y);
            let vis1 = trace_sun_transmittance(p_opaque, n_geom, ray1);

            let vis = (vis0 + vis1) * 0.5;
            // Cool atmospheric sky-fill in shadows; untouched (1.0) in full sunlight
            let shadow_floor = vec3<f32>(0.21, 0.26, 0.35);
            let atten = mix(shadow_floor, vec3<f32>(1.0), vis);
            let weight = clamp(ndotl * 1.25, 0.0, 1.0) * sun_strength * sky_gate;
            let dist_fade = 1.0 - smoothstep(190.0, 240.0, dist_to_opaque);
            rgb *= mix(vec3<f32>(1.0), atten, weight * dist_fade);
        }
    }

    // =========================================================================
    // 2. EXPERIMENTAL HARDWARE RAY-TRACED REFLECTIONS (Water + Glossy PBR)
    // =========================================================================
    if rt_refl_on {
        if hit_water {
            // Animated wave normal matching voxel_shader.wesl
            let wave1 = sin(water_pos.x * 2.3 + t * 1.9 + water_pos.z * 0.7);
            let wave2 = cos(water_pos.z * 2.9 - t * 1.5 + water_pos.x * 0.9);
            let wave3 = sin((water_pos.x + water_pos.z) * 4.7 - t * 2.6) * 0.35;
            let dist_calm = 1.0 - smoothstep(24.0, 140.0, water_dist) * 0.65;
            let wave_amp = 0.055 * dist_calm;

            var n_water = normalize(
                water_geom_n + vec3<f32>((wave1 + wave3) * wave_amp, 0.0, (wave2 - wave3) * wave_amp)
            );
            if dot(n_water, -primary_dir) < 0.02 {
                n_water = water_geom_n;
            }

            var refl_dir = reflect(primary_dir, n_water);
            // Prevent shallow wave troughs from reflecting back down through the water plane
            let plane_dot = dot(refl_dir, water_geom_n);
            if plane_dot < 0.02 {
                refl_dir = normalize(refl_dir + water_geom_n * (0.04 - plane_dot));
            }

            let ndotv = clamp(dot(n_water, -primary_dir), 0.0, 1.0);
            let fresnel = clamp(0.055 + 0.89 * safe_pow(1.0 - ndotv, 4.2), 0.055, 0.92);

            var r_origin = water_pos + water_geom_n * 0.045;
            var r_color = eval_sky_radiance(refl_dir, sun_dir, sun_factor, sun_color, sky_zenith, sky_horizon);

            for (var rs = 0u; rs < 2u; rs = rs + 1u) {
                let rhit = trace_ray(r_origin, refl_dir, 0.05, 260.0, RAY_FLAG_NONE);
                if rhit.kind == RAY_QUERY_INTERSECTION_NONE {
                    break;
                }
                let rsurf = resolve_ray_hit_full(rhit);
                if rsurf.material.roughness < WATER_ROUGHNESS_CUTOFF {
                    // Skimmed a neighboring water quad; step past it once
                    r_origin = rsurf.world_position + refl_dir * 0.08;
                    continue;
                }
                r_color = shade_reflected_hit(
                    rhit,
                    refl_dir,
                    water_dist,
                    sun_dir,
                    sun_factor,
                    sun_color,
                    sky_zenith,
                    sky_horizon,
                    fog_end,
                );
                break;
            }

            let water_fog = 1.0 - smoothstep(fog_end * 0.65, fog_end, water_dist);
            let blend_w = clamp(fresnel * water_fog, 0.0, 0.88);
            // Replace approximate sky reflection with genuine hardware BVH reflection
            rgb = mix(rgb * (1.0 - blend_w * 0.35), r_color, blend_w);
        } else if has_opaque && dist_to_opaque < 96.0 && block_smoothness > 0.24 {
            // Glossy / metallic / icy / polished block reflections & grazing Fresnel
            let ndotv = clamp(dot(n_geom, -primary_dir), 0.0, 1.0);
            let smooth_factor = smoothstep(0.24, 0.88, block_smoothness);
            let f0 = mix(0.02, 0.55, smooth_factor * smooth_factor);
            let fresnel = f0 + (1.0 - f0) * pow5(1.0 - ndotv);
            let dist_fade = 1.0 - smoothstep(48.0, 96.0, dist_to_opaque);
            let refl_weight = clamp(fresnel * smooth_factor * dist_fade * 0.72, 0.0, 0.62);

            if refl_weight > 0.025 {
                let rough_lin = 1.0 - block_smoothness;
                let cone_rough = rough_lin * rough_lin * 0.16;
                let u_refl = ign_noise(px, frame_idx, 2u);
                let basis = build_orthonormal_basis(n_geom);
                let jitter = sample_disk(u_refl) * cone_rough;
                let n_micro = normalize(n_geom + basis[0] * jitter.x + basis[1] * jitter.y);
                var refl_dir = reflect(primary_dir, n_micro);
                if dot(refl_dir, n_geom) < 0.02 {
                    refl_dir = reflect(primary_dir, n_geom);
                }

                let rhit = trace_ray(p_opaque + n_geom * 0.04, refl_dir, 0.04, 96.0, RAY_FLAG_NONE);
                var r_color: vec3<f32>;
                if rhit.kind == RAY_QUERY_INTERSECTION_NONE {
                    r_color = eval_sky_radiance(refl_dir, sun_dir, sun_factor, sun_color, sky_zenith, sky_horizon) * sky_gate;
                } else {
                    r_color = shade_reflected_hit(
                        rhit,
                        refl_dir,
                        dist_to_opaque,
                        sun_dir,
                        sun_factor,
                        sun_color,
                        sky_zenith,
                        sky_horizon,
                        fog_end,
                    );
                }
                rgb = mix(rgb, rgb * (1.0 - refl_weight * 0.5) + r_color * refl_weight, 1.0);
            }
        }
    }

    textureStore(color_output, px, vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(64.0)), 1.0));
}
