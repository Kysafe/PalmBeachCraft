// Adapted from BSL v10.1.8 shaders/program/composite5.glsl by Capt Tatsu.
// https://capttatsu.com — see BSL_PORT.md for provenance and port limitations.
// White path=1, white curve=2, upper/lower curves=1 (original defaults).
struct FullscreenInput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}
struct Settings {
    exposure: f32,
    vignette: f32,
    saturation: f32,
    vibrance: f32,
    gamma: f32,
    underwater: f32,
    lens_flare: f32,
    rain_intensity: f32,
    rain_overdrive: f32,
    rain_time: f32,
    shader_effects: u32,
    _pad3: f32,
}
@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var scene_sampler: sampler;
@group(0) @binding(2) var<uniform> cfg: Settings;

fn bsl_tonemap(hdr: vec3<f32>) -> vec3<f32> {
    // Symmetric matrix: multiplying a column vector matches the original row form.
    let desat = mat3x3<f32>(vec3<f32>(0.96, 0.03, 0.01),
        vec3<f32>(0.03, 0.94, 0.03), vec3<f32>(0.01, 0.03, 0.96));
    // Analytical inverse of the default BSL desaturation matrix.
    let resat = mat3x3<f32>(
        vec3<f32>(1.04279931, -0.03296703, -0.00983227),
        vec3<f32>(-0.03296703, 1.06593407, -0.03296703),
        vec3<f32>(-0.00983227, -0.03296703, 1.04279931));
    // Calibrated for Bevy's physical HDR lighting (~0.35 EV offset instead of +2.0 EV)
    // so sunlit terrain and sky retain color and detail without blowing out.
    let c = min(desat * max(hdr, vec3<f32>(0.0)) * exp2(0.35 + cfg.exposure), vec3<f32>(1e15));
    return clamp(resat * (c * inverseSqrt(c * c + vec3<f32>(1.0))), vec3<f32>(0.0), vec3<f32>(1.0));
}
fn bsl_saturation(c: vec3<f32>) -> vec3<f32> {
    let gray_v = (c.r + c.g + c.b) / 3.0;
    let gray_s = dot(c, vec3<f32>(0.299, 0.587, 0.114));
    let mn = min(c.r, min(c.g, c.b));
    let mx = max(c.r, max(c.g, c.b));
    let sat = (1.0 - (mx - mn)) * (1.0 - mx) * gray_v * 5.0;
    let lightness = vec3<f32>((mn + mx) * 0.5);
    var result = mix(c, mix(c, lightness, 1.0 - cfg.vibrance), sat);
    result = mix(result, lightness, (vec3<f32>(1.0) - lightness) * (2.0 - cfg.vibrance) * 0.5 * abs(cfg.vibrance - 1.0));
    return result * cfg.saturation - vec3<f32>(gray_s * (cfg.saturation - 1.0));
}
fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4)), c / 12.92,
        c <= vec3<f32>(0.04045));
}
fn flare_highlights(uv: vec2<f32>) -> vec3<f32> {
    let edge = min(uv, 1.0 - uv);
    let fade = smoothstep(0.0, 0.045, min(edge.x, edge.y));
    if fade <= 0.0 { return vec3<f32>(0.0); }
    let hdr = textureSampleLevel(scene, scene_sampler, uv, 0.0).rgb;
    let peak = max(hdr.r, max(hdr.g, hdr.b));
    return min(hdr, vec3<f32>(8.0)) * smoothstep(2.4, 4.2, peak) * fade;
}

fn lens_flare(uv: vec2<f32>) -> vec3<f32> {
    let axis = uv - vec2<f32>(0.5);
    let size = vec2<f32>(textureDimensions(scene));
    let blur_scale = min(size.x, size.y) / size;
    var ghosts = vec3<f32>(0.0);
    for (var i = 1; i <= 3; i++) {
        let source_uv = vec2<f32>(0.5) - axis * (0.4 + f32(i) * 0.49);
        let spread = blur_scale * (0.008 + 0.005 * f32(i));
        let dx = vec2<f32>(spread.x, 0.0);
        let dy = vec2<f32>(0.0, spread.y);
        let highlights = flare_highlights(source_uv) * 0.28 + 0.18 * (
            flare_highlights(source_uv + dx) + flare_highlights(source_uv - dx)
            + flare_highlights(source_uv + dy) + flare_highlights(source_uv - dy));
        let tint = mix(vec3<f32>(0.46, 0.72, 1.0), vec3<f32>(1.0, 0.7, 0.42), f32(i) / 3.0);
        ghosts += highlights * tint * (0.042 / f32(i));
    }
    return ghosts * (1.0 - smoothstep(0.3, 0.71, length(axis)));
}

@fragment
fn fragment(in: FullscreenInput) -> @location(0) vec4<f32> {
    let source = textureSample(scene, scene_sampler, in.uv);
    let radius = length(in.uv - vec2<f32>(0.5));
    let vignette = max(0.0, 1.0 - radius * (radius * 0.3535 + 0.75) * cfg.vignette);
    var hdr = source.rgb;
    if cfg.lens_flare > 0.0 {
        hdr += lens_flare(in.uv);
    }
    hdr *= mix(vec3<f32>(1.0), vec3<f32>(0.58, 0.87, 0.96), cfg.underwater);

    let mapped = bsl_tonemap(hdr * vignette);
    // BSL grades after gamma 2.2. Apply user display gamma, then return linear light
    // so Bevy/sRGB output does not apply a second gamma transform.
    var display = clamp(bsl_saturation(pow(max(mapped, vec3<f32>(1e-5)), vec3<f32>(1.0 / 2.2))), vec3<f32>(0.0), vec3<f32>(1.0));
    display = clamp(pow(max(display, vec3<f32>(1e-5)), vec3<f32>(1.0 / clamp(cfg.gamma, 0.25, 3.0))), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(srgb_to_linear(display), source.a);
}
