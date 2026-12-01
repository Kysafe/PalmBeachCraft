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
    _pad2: f32,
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
    return clamp(resat * (c / sqrt(c * c + vec3<f32>(1.0))), vec3<f32>(0.0), vec3<f32>(1.0));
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

fn rain_hash(cell: vec2<f32>) -> f32 {
    return fract(sin(dot(cell, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

// Screen-space streaks keep rain visible in both raster and Solari render modes.
// The scene color is sampled separately in the composite pass so Overdrive rain
// can pick up a restrained tint and highlights from the surfaces/lights behind it.
fn rain_streak_mask(
    pixel: vec2<f32>,
    time_seconds: f32,
    tile_size: vec2<f32>,
    line_width: f32,
    fall_speed: f32,
    wind_speed: f32,
) -> f32 {
    let flow_pixel = pixel - vec2<f32>(time_seconds * wind_speed, time_seconds * fall_speed);
    let cell = floor(flow_pixel / tile_size);
    let local = flow_pixel - cell * tile_size;
    let seed = rain_hash(cell);
    if seed < 0.08 {
        return 0.0;
    }

    let center_x = tile_size.x * (0.16 + fract(seed * 7.13) * 0.68);
    let start_y = tile_size.y * (0.12 + fract(seed * 13.71) * 0.34);
    let length_px = tile_size.y * (0.18 + fract(seed * 31.41) * 0.15);
    let lean = mix(-tile_size.x * 0.045, tile_size.x * 0.045, fract(seed * 53.11));
    let along = clamp((local.y - start_y) / length_px, 0.0, 1.0);
    let closest = vec2<f32>(center_x + lean * along, start_y + length_px * along);
    let distance_to_line = length(local - closest);
    let core = 1.0 - smoothstep(line_width * 0.42, line_width * 1.30, distance_to_line);
    let end_fade = smoothstep(0.0, 0.14, along) * (1.0 - smoothstep(0.84, 1.0, along));
    return core * end_fade;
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

    if cfg.rain_intensity > 0.001 {
        let screen_size = vec2<f32>(textureDimensions(scene));
        let pixel = in.uv * screen_size;
        let fine_streaks = rain_streak_mask(
            pixel,
            cfg.rain_time,
            vec2<f32>(15.0, 82.0),
            1.15,
            250.0,
            15.0,
        );
        let distant_streaks = rain_streak_mask(
            pixel + vec2<f32>(37.0, 19.0),
            cfg.rain_time,
            vec2<f32>(31.0, 132.0),
            1.45,
            195.0,
            9.0,
        );
        let coverage = clamp(fine_streaks * 0.78 + distant_streaks * 0.48, 0.0, 1.0);
        if coverage > 0.001 {
            let texel = vec2<f32>(1.0) / screen_size;
            let streak_sample_uv = clamp(
                in.uv + vec2<f32>(texel.x * 0.7, -texel.y * 7.0),
                vec2<f32>(0.001),
                vec2<f32>(0.999),
            );
            let streak_scene = textureSampleLevel(scene, scene_sampler, streak_sample_uv, 0.0).rgb;
            let scene_tint = clamp(mix(source.rgb, streak_scene, 0.32), vec3<f32>(0.0), vec3<f32>(4.0));
            let white_rain = vec3<f32>(1.08, 1.13, 1.20);
            let colored_rain = mix(white_rain, scene_tint, 0.36)
                + min(max(scene_tint - vec3<f32>(0.75), vec3<f32>(0.0)) * 0.08, vec3<f32>(0.45));
            let streak_color = mix(white_rain, colored_rain, clamp(cfg.rain_overdrive, 0.0, 1.0));
            let rain_alpha = clamp(coverage * cfg.rain_intensity * 0.88, 0.0, 0.90);
            let local_smear = mix(source.rgb, streak_scene, coverage * cfg.rain_intensity * cfg.rain_overdrive * 0.12);
            hdr = mix(local_smear, streak_color, rain_alpha);
        }
    }

    let mapped = bsl_tonemap(hdr * vignette);
    // BSL grades after gamma 2.2. Apply user display gamma, then return linear light
    // so Bevy/sRGB output does not apply a second gamma transform.
    var display = clamp(bsl_saturation(pow(max(mapped, vec3<f32>(1e-5)), vec3<f32>(1.0 / 2.2))), vec3<f32>(0.0), vec3<f32>(1.0));
    display = clamp(pow(max(display, vec3<f32>(1e-5)), vec3<f32>(1.0 / clamp(cfg.gamma, 0.25, 3.0))), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(srgb_to_linear(display), source.a);
}
