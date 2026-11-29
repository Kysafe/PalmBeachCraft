// PalmBeachFSR — Temporal Super Resolution pass for PalmBeach Engine.
// Reconstructs native-resolution output + temporal history from a sub-native
// MainPassResolutionOverride viewport using depth-dilated motion vectors,
// jitter compensation, 3x3 YCoCg variance clipping, and Catmull-Rom history.

struct FullscreenInput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

struct FsrParams {
    render_size: vec2<f32>,
    target_size: vec2<f32>,
    jitter_px: vec2<f32>,
    scale: f32,
    reset: u32,
    mip_bias_hint: f32,
    rcas_boost: f32,
    _pad0: u32,
    _pad1: u32,
}

@group(0) @binding(0) var view_target: texture_2d<f32>;
@group(0) @binding(1) var history: texture_2d<f32>;
@group(0) @binding(2) var motion_vectors: texture_2d<f32>;
@group(0) @binding(3) var depth: texture_depth_2d;
@group(0) @binding(4) var nearest_sampler: sampler;
@group(0) @binding(5) var linear_sampler: sampler;
@group(0) @binding(6) var<uniform> params: FsrParams;

struct Output {
    @location(0) view_target: vec4<f32>,
    @location(1) history: vec4<f32>,
}

fn rcp(x: f32) -> f32 {
    return 1.0 / x;
}

fn max3(x: vec3<f32>) -> f32 {
    return max(x.r, max(x.g, x.b));
}

fn min3(x: vec3<f32>) -> f32 {
    return min(x.r, min(x.g, x.b));
}

fn tonemap(color: vec3<f32>) -> vec3<f32> {
    let safe = max(color, vec3<f32>(0.0));
    return safe * rcp(max3(safe) + 1.0);
}

fn reverse_tonemap(color: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(color, vec3<f32>(0.0), vec3<f32>(0.9995));
    return clamped * rcp(1.0 - max3(clamped));
}

fn rgb_to_ycocg(rgb: vec3<f32>) -> vec3<f32> {
    let y = (rgb.r * 0.25) + (rgb.g * 0.5) + (rgb.b * 0.25);
    let co = (rgb.r * 0.5) - (rgb.b * 0.5);
    let cg = (-rgb.r * 0.25) + (rgb.g * 0.5) - (rgb.b * 0.25);
    return vec3<f32>(y, co, cg);
}

fn ycocg_to_rgb(ycocg: vec3<f32>) -> vec3<f32> {
    let r = ycocg.x + ycocg.y - ycocg.z;
    let g = ycocg.x + ycocg.z;
    let b = ycocg.x - ycocg.y - ycocg.z;
    return saturate(vec3<f32>(r, g, b));
}

fn clip_towards_aabb_center(
    history_color: vec3<f32>,
    aabb_min: vec3<f32>,
    aabb_max: vec3<f32>,
) -> vec3<f32> {
    let p_clip = 0.5 * (aabb_max + aabb_min);
    let e_clip = 0.5 * (aabb_max - aabb_min) + 1e-6;
    let v_clip = history_color - p_clip;
    let v_unit = v_clip / e_clip;
    let ma_unit = max3(abs(v_unit));
    if ma_unit > 1.0 {
        return p_clip + (v_clip / ma_unit);
    }
    return history_color;
}

fn sample_current_tonemapped(uv: vec2<f32>) -> vec3<f32> {
    return tonemap(textureSampleLevel(view_target, nearest_sampler, uv, 0.0).rgb);
}

fn sample_current_linear_tm(uv: vec2<f32>) -> vec3<f32> {
    return tonemap(textureSampleLevel(view_target, linear_sampler, uv, 0.0).rgb);
}

fn sample_history_tm(u: f32, v: f32) -> vec3<f32> {
    return textureSampleLevel(history, linear_sampler, vec2<f32>(u, v), 0.0).rgb;
}

@fragment
fn fragment(in: FullscreenInput) -> Output {
    let full_tex_size = max(vec2<f32>(textureDimensions(view_target)), vec2<f32>(1.0));
    let inv_full = 1.0 / full_tex_size;
    let render_size = max(params.render_size, vec2<f32>(1.0));
    let sub_scale = render_size * inv_full;

    // MainPassResolutionOverride renders into the top-left [0..render_size] sub-rect.
    let min_sub_uv = 0.5 * inv_full;
    let max_sub_uv = (render_size - vec2<f32>(0.5)) * inv_full;
    let base_in_uv = clamp(in.uv * sub_scale, min_sub_uv, max_sub_uv);

    // Base alpha and spatial Catmull-Rom 5-tap reconstruction of current jittered frame.
    let raw_center = textureSampleLevel(view_target, nearest_sampler, base_in_uv, 0.0);
    let render_pos = in.uv * render_size - params.jitter_px;
    let texel_center = floor(render_pos - 0.5) + 0.5;
    let f = clamp(render_pos - texel_center, vec2<f32>(0.0), vec2<f32>(1.0));
    let cw0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let cw1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let cw2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let cw3 = f * f * (-0.5 + 0.5 * f);
    let cw12 = cw1 + cw2;
    let safe_cw12 = max(abs(cw12), vec2<f32>(1e-4)) * sign(cw12 + vec2<f32>(1e-6));

    let cur_p0 = clamp((texel_center - 1.0) * inv_full, min_sub_uv, max_sub_uv);
    let cur_p3 = clamp((texel_center + 2.0) * inv_full, min_sub_uv, max_sub_uv);
    let cur_p12 = clamp((texel_center + cw2 / safe_cw12) * inv_full, min_sub_uv, max_sub_uv);

    let cr_weight_sum = (cw12.x * cw0.y) + (cw0.x * cw12.y) + (cw12.x * cw12.y) + (cw3.x * cw12.y) + (cw12.x * cw3.y);
    var spatial_current =
        sample_current_linear_tm(vec2<f32>(cur_p12.x, cur_p0.y)) * (cw12.x * cw0.y) +
        sample_current_linear_tm(vec2<f32>(cur_p0.x, cur_p12.y)) * (cw0.x * cw12.y) +
        sample_current_linear_tm(vec2<f32>(cur_p12.x, cur_p12.y)) * (cw12.x * cw12.y) +
        sample_current_linear_tm(vec2<f32>(cur_p3.x, cur_p12.y)) * (cw3.x * cw12.y) +
        sample_current_linear_tm(vec2<f32>(cur_p12.x, cur_p3.y)) * (cw12.x * cw3.y);
    spatial_current /= max(cr_weight_sum, 1e-4);

    // 3x3 neighborhood at render resolution for both deringing and temporal YCoCg variance clipping.
    let s_tl = sample_current_tonemapped(clamp(base_in_uv + vec2<f32>(-inv_full.x,  inv_full.y), min_sub_uv, max_sub_uv));
    let s_tm = sample_current_tonemapped(clamp(base_in_uv + vec2<f32>( 0.0,         inv_full.y), min_sub_uv, max_sub_uv));
    let s_tr = sample_current_tonemapped(clamp(base_in_uv + vec2<f32>( inv_full.x,  inv_full.y), min_sub_uv, max_sub_uv));
    let s_ml = sample_current_tonemapped(clamp(base_in_uv + vec2<f32>(-inv_full.x,  0.0),        min_sub_uv, max_sub_uv));
    let s_mm = tonemap(raw_center.rgb);
    let s_mr = sample_current_tonemapped(clamp(base_in_uv + vec2<f32>( inv_full.x,  0.0),        min_sub_uv, max_sub_uv));
    let s_bl = sample_current_tonemapped(clamp(base_in_uv + vec2<f32>(-inv_full.x, -inv_full.y), min_sub_uv, max_sub_uv));
    let s_bm = sample_current_tonemapped(clamp(base_in_uv + vec2<f32>( 0.0,        -inv_full.y), min_sub_uv, max_sub_uv));
    let s_br = sample_current_tonemapped(clamp(base_in_uv + vec2<f32>( inv_full.x, -inv_full.y), min_sub_uv, max_sub_uv));

    // Dering the Catmull-Rom spatial sample against the local 3x3 RGB box.
    let rgb_min = min(min(min(s_tm, s_bm), min(s_ml, s_mr)), s_mm);
    let rgb_max = max(max(max(s_tm, s_bm), max(s_ml, s_mr)), s_mm);
    let current_tm = clamp(spatial_current, rgb_min, rgb_max);

    // 5-tap depth dilation in reversed-Z (largest depth = closest geometry).
    let d_off = inv_full * 2.0;
    let d_uv_tl = clamp(base_in_uv + vec2<f32>(-d_off.x,  d_off.y), min_sub_uv, max_sub_uv);
    let d_uv_tr = clamp(base_in_uv + vec2<f32>( d_off.x,  d_off.y), min_sub_uv, max_sub_uv);
    let d_uv_bl = clamp(base_in_uv + vec2<f32>(-d_off.x, -d_off.y), min_sub_uv, max_sub_uv);
    let d_uv_br = clamp(base_in_uv + vec2<f32>( d_off.x, -d_off.y), min_sub_uv, max_sub_uv);

    var closest_uv = base_in_uv;
    var closest_depth = textureSample(depth, nearest_sampler, base_in_uv);
    let d_tl = textureSample(depth, nearest_sampler, d_uv_tl);
    let d_tr = textureSample(depth, nearest_sampler, d_uv_tr);
    let d_bl = textureSample(depth, nearest_sampler, d_uv_bl);
    let d_br = textureSample(depth, nearest_sampler, d_uv_br);
    if d_tl > closest_depth {
        closest_uv = d_uv_tl;
        closest_depth = d_tl;
    }
    if d_tr > closest_depth {
        closest_uv = d_uv_tr;
        closest_depth = d_tr;
    }
    if d_bl > closest_depth {
        closest_uv = d_uv_bl;
        closest_depth = d_bl;
    }
    if d_br > closest_depth {
        closest_uv = d_uv_br;
    }

    let motion_uv = textureSampleLevel(motion_vectors, nearest_sampler, closest_uv, 0.0).rg;
    let history_uv = in.uv - motion_uv;

    // 5-tap Catmull-Rom reprojection from native-resolution history texture.
    let hist_size = max(vec2<f32>(textureDimensions(history)), vec2<f32>(1.0));
    let inv_hist = 1.0 / hist_size;
    let safe_hist_uv = saturate(history_uv);
    let hist_pos = safe_hist_uv * hist_size;
    let h_center = floor(hist_pos - 0.5) + 0.5;
    let hf = hist_pos - h_center;
    let hw0 = hf * (-0.5 + hf * (1.0 - 0.5 * hf));
    let hw1 = 1.0 + hf * hf * (-2.5 + 1.5 * hf);
    let hw2 = hf * (0.5 + hf * (2.0 - 1.5 * hf));
    let hw3 = hf * hf * (-0.5 + 0.5 * hf);
    let hw12 = hw1 + hw2;
    let h_p0 = (h_center - 1.0) * inv_hist;
    let h_p3 = (h_center + 2.0) * inv_hist;
    let h_p12 = (h_center + (hw2 / max(abs(hw12), vec2<f32>(1e-4)))) * inv_hist;

    let hr_weight_sum =
        (hw12.x * hw0.y) + (hw0.x * hw12.y) + (hw12.x * hw12.y) + (hw3.x * hw12.y) + (hw12.x * hw3.y);
    var history_tm =
        sample_history_tm(h_p12.x, h_p0.y) * (hw12.x * hw0.y) +
        sample_history_tm(h_p0.x, h_p12.y) * (hw0.x * hw12.y) +
        sample_history_tm(h_p12.x, h_p12.y) * (hw12.x * hw12.y) +
        sample_history_tm(h_p3.x, h_p12.y) * (hw3.x * hw12.y) +
        sample_history_tm(h_p12.x, h_p3.y) * (hw12.x * hw3.y);
    history_tm /= max(hr_weight_sum, 1e-4);

    // 3x3 YCoCg variance clipping against the low-resolution neighborhood.
    let y_tl = rgb_to_ycocg(s_tl);
    let y_tm = rgb_to_ycocg(s_tm);
    let y_tr = rgb_to_ycocg(s_tr);
    let y_ml = rgb_to_ycocg(s_ml);
    let y_mm = rgb_to_ycocg(s_mm);
    let y_mr = rgb_to_ycocg(s_mr);
    let y_bl = rgb_to_ycocg(s_bl);
    let y_bm = rgb_to_ycocg(s_bm);
    let y_br = rgb_to_ycocg(s_br);
    let m1 = y_tl + y_tm + y_tr + y_ml + y_mm + y_mr + y_bl + y_bm + y_br;
    let m2 =
        (y_tl * y_tl) + (y_tm * y_tm) + (y_tr * y_tr) +
        (y_ml * y_ml) + (y_mm * y_mm) + (y_mr * y_mr) +
        (y_bl * y_bl) + (y_bm * y_bm) + (y_br * y_br);
    let mean = m1 / 9.0;
    let variance = max((m2 / 9.0) - (mean * mean), vec3<f32>(0.0));
    let std_dev = sqrt(variance);

    let pixel_motion = length(motion_uv * hist_size);
    let clip_gamma = mix(1.30, 0.85, saturate(pixel_motion * 0.12));
    var history_ycocg = rgb_to_ycocg(history_tm);
    history_ycocg = clip_towards_aabb_center(
        history_ycocg,
        mean - std_dev * clip_gamma,
        mean + std_dev * clip_gamma,
    );
    history_tm = ycocg_to_rgb(history_ycocg);

    // Accumulate history sample count scaled by 1 / scale^2 (per FSR 2 jitter phase).
    let max_samples = clamp(8.0 / max(params.scale * params.scale, 0.25), 8.0, 36.0);
    var history_confidence = textureSampleLevel(history, nearest_sampler, safe_hist_uv, 0.0).a;
    if pixel_motion < 0.05 {
        history_confidence = min(history_confidence + 1.0, max_samples);
    } else if pixel_motion < 1.5 {
        history_confidence = clamp(history_confidence * 0.75 + 0.5, 1.0, max_samples * 0.65);
    } else {
        history_confidence = 2.0;
    }

    var current_weight = clamp(1.0 / max(history_confidence, 1.0), 1.0 / max_samples, 0.28);
    if params.reset != 0u || any(saturate(history_uv) != history_uv) {
        current_weight = 1.0;
        history_confidence = 1.0;
    }

    let resolved_tm = mix(history_tm, current_tm, current_weight);

    var out: Output;
    out.history = vec4<f32>(resolved_tm, history_confidence);
    out.view_target = vec4<f32>(reverse_tonemap(resolved_tm), raw_center.a);
    return out;
}
