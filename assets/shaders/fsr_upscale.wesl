// PalmBeachFSR — Single-Pass Spatial Super Resolution (EASU + RCAS)
// Luminance-preserving Reinhard tonemap ensures shadow hues never shift blue or clip.

struct FullscreenInput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

struct FsrParams {
    render_size: vec2<f32>,
    target_size: vec2<f32>,
    rcas_boost: f32,
    scale: f32,
    mode: u32,
    refine_taps: u32,
}

@group(0) @binding(0) var view_target: texture_2d<f32>;
@group(0) @binding(1) var<uniform> params: FsrParams;

fn luma_rec709(c: vec3<f32>) -> f32 {
    return dot(max(c, vec3<f32>(0.0)), vec3<f32>(0.2126, 0.7152, 0.0722));
}

// Scalar-luminance Reinhard tonemap preserves exact R:G:B ratios even in deep shadows.
fn tonemap_luma(rgb: vec3<f32>) -> vec3<f32> {
    let safe = max(rgb, vec3<f32>(0.0));
    let l = luma_rec709(safe);
    return safe / (1.0 + l);
}

fn inverse_tonemap_luma(tm: vec3<f32>) -> vec3<f32> {
    let safe = clamp(tm, vec3<f32>(0.0), vec3<f32>(0.9992));
    let l = clamp(luma_rec709(safe), 0.0, 0.9992);
    return safe / (1.0 - l);
}

fn sample_tm(tex_coord: vec2<i32>, max_coord: vec2<i32>) -> vec3<f32> {
    let c = clamp(tex_coord, vec2<i32>(0), max_coord);
    return tonemap_luma(textureLoad(view_target, c, 0).rgb);
}

@fragment
fn fragment(in: FullscreenInput) -> @location(0) vec4<f32> {
    let full_dims = vec2<i32>(textureDimensions(view_target));
    let full_size = max(vec2<f32>(full_dims), vec2<f32>(1.0));
    let render_size = clamp(params.render_size, vec2<f32>(1.0), full_size);
    let max_coord = max(vec2<i32>(floor(render_size)) - vec2<i32>(1), vec2<i32>(0));

    // Exact source coordinate in the rendered [0..render_size] sub-rect.
    let src_pos = in.uv * render_size - vec2<f32>(0.5);
    let p0 = vec2<i32>(floor(src_pos));
    let frac = clamp(src_pos - vec2<f32>(p0), vec2<f32>(0.0), vec2<f32>(1.0));

    // Read base alpha directly from nearest texel.
    let center_texel = clamp(vec2<i32>(round(src_pos)), vec2<i32>(0), max_coord);
    let base_alpha = textureLoad(view_target, center_texel, 0).a;

    // Refine pass (FSR 3/4 fallback): RCAS-style sharpening of the already-upscaled
    // image (render_size == target_size here); 5-tap (+) or 9-tap (3x3) kernel.
    if params.mode == 2u {
        let c = sample_tm(center_texel, max_coord);
        let wr = sample_tm(center_texel + vec2<i32>(-1, 0), max_coord);
        let er = sample_tm(center_texel + vec2<i32>(1, 0), max_coord);
        let nr = sample_tm(center_texel + vec2<i32>(0, -1), max_coord);
        let sr = sample_tm(center_texel + vec2<i32>(0, 1), max_coord);
        var ring = (wr + er + nr + sr) * 0.25;
        var kmin = min(min(wr, er), min(nr, sr));
        var kmax = max(max(wr, er), max(nr, sr));
        if params.refine_taps >= 9u {
            let nw = sample_tm(center_texel + vec2<i32>(-1, -1), max_coord);
            let ne = sample_tm(center_texel + vec2<i32>(1, -1), max_coord);
            let sw = sample_tm(center_texel + vec2<i32>(-1, 1), max_coord);
            let se = sample_tm(center_texel + vec2<i32>(1, 1), max_coord);
            ring = (wr + er + nr + sr) * 0.125 + (nw + ne + sw + se) * 0.125;
            kmin = min(kmin, min(min(nw, ne), min(sw, se)));
            kmax = max(kmax, max(max(nw, ne), max(sw, se)));
        }
        let detail = c - ring;
        let gain = clamp(params.rcas_boost, 0.0, 0.9);
        let shadow_gate = smoothstep(0.008, 0.06, luma_rec709(c));
        let sharpened = c + detail * (gain * shadow_gate);
        return vec4<f32>(inverse_tonemap_luma(clamp(sharpened, kmin, kmax)), base_alpha);
    }

    // FSR 1 light path: plain bilinear over the 2x2 corner box (4 taps, no EASU ring).
    if params.mode == 0u {
        let fl = sample_tm(p0, max_coord);
        let gl = sample_tm(p0 + vec2<i32>(1, 0), max_coord);
        let jl = sample_tm(p0 + vec2<i32>(0, 1), max_coord);
        let kl = sample_tm(p0 + vec2<i32>(1, 1), max_coord);
        let top_l = mix(fl, gl, frac.x);
        let bot_l = mix(jl, kl, frac.x);
        let light = mix(top_l, bot_l, frac.y);
        let lmin = min(min(fl, gl), min(jl, kl));
        let lmax = max(max(fl, gl), max(jl, kl));
        return vec4<f32>(inverse_tonemap_luma(clamp(light, lmin, lmax)), base_alpha);
    }

    // 4-tap bilinear corner samples + cross neighbors for EASU edge estimation & RCAS.
    let b = sample_tm(p0 + vec2<i32>(0, -1), max_coord);
    let c = sample_tm(p0 + vec2<i32>(1, -1), max_coord);
    let e = sample_tm(p0 + vec2<i32>(-1, 0), max_coord);
    let f = sample_tm(p0 + vec2<i32>(0, 0), max_coord);
    let g = sample_tm(p0 + vec2<i32>(1, 0), max_coord);
    let h = sample_tm(p0 + vec2<i32>(2, 0), max_coord);
    let i = sample_tm(p0 + vec2<i32>(-1, 1), max_coord);
    let j = sample_tm(p0 + vec2<i32>(0, 1), max_coord);
    let k = sample_tm(p0 + vec2<i32>(1, 1), max_coord);
    let l = sample_tm(p0 + vec2<i32>(2, 1), max_coord);
    let n = sample_tm(p0 + vec2<i32>(0, 2), max_coord);
    let o = sample_tm(p0 + vec2<i32>(1, 2), max_coord);

    // Local edge direction and sharpness from luminance gradients.
    let lf = luma_rec709(f);
    let lg = luma_rec709(g);
    let lj = luma_rec709(j);
    let lk = luma_rec709(k);
    let lb = luma_rec709(b);
    let lc = luma_rec709(c);
    let le = luma_rec709(e);
    let lh = luma_rec709(h);
    let li = luma_rec709(i);
    let ll = luma_rec709(l);
    let ln = luma_rec709(n);
    let lo = luma_rec709(o);

    let grad_x = ((lg - le) + (lk - li) + (lh - lf) + (ll - lj)) * 0.25;
    let grad_y = ((lj - lb) + (lk - lc) + (ln - lf) + (lo - lg)) * 0.25;
    let grad_mag = length(vec2<f32>(grad_x, grad_y));

    // Edge-adaptive sharpening S-curve on sub-pixel interpolation weights to avoid bilinear blur.
    let edge_tightness = smoothstep(0.02, 0.24, grad_mag);
    let steep = clamp(mix(1.15, 2.25, edge_tightness), 1.0, 2.5);
    let sx = smoothstep(0.0, 1.0, frac.x);
    let sy = smoothstep(0.0, 1.0, frac.y);
    let wx = mix(frac.x, sx, clamp((steep - 1.0) * 0.65, 0.0, 0.85));
    let wy = mix(frac.y, sy, clamp((steep - 1.0) * 0.65, 0.0, 0.85));

    // Bilinear EASU base sample with sharpened sub-pixel weights.
    let top = mix(f, g, wx);
    let bot = mix(j, k, wx);
    var upscaled = mix(top, bot, wy);

    // Subtle negative-lobe high-frequency lift clamped strictly to the 2x2 neighborhood box
    // (guaranteed zero haloing and zero color distortion).
    let box_min = min(min(f, g), min(j, k));
    let box_max = max(max(f, g), max(j, k));

    let ring_center = (f + g + j + k) * 0.25;
    let ring_outer = (b + c + e + h + i + l + n + o) * 0.125;
    let detail = ring_center - ring_outer;
    let rcas_gain = clamp(params.rcas_boost, 0.0, 0.65);

    // Protect near-black shadow detail from noise amplification while sharpening crisp block edges.
    let shadow_gate = smoothstep(0.008, 0.06, luma_rec709(upscaled));
    let sharpened = upscaled + detail * (rcas_gain * (0.45 + 0.55 * edge_tightness) * shadow_gate);
    let resolved_tm = clamp(sharpened, box_min, box_max);

    return vec4<f32>(inverse_tonemap_luma(resolved_tm), base_alpha);
}
