fn hash21(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn noise3(p: vec3<f32>) -> f32 {
    let layer = floor(p.y);
    let f = fract(p.y);
    return mix(value_noise(p.xz + layer * vec2<f32>(13.7, 29.3)),
        value_noise(p.xz + (layer + 1.0) * vec2<f32>(13.7, 29.3)), f * f * (3.0 - 2.0 * f));
}
fn perlin_corner(cell: vec2<f32>, offset: vec2<f32>) -> f32 {
    let angle = hash21(cell) * 6.2831853;
    return dot(vec2<f32>(cos(angle), sin(angle)), offset);
}

fn perlin_coverage(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    let f = fract(p);
    let w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let a = perlin_corner(cell, f);
    let b = perlin_corner(cell + vec2<f32>(1.0, 0.0), f - vec2<f32>(1.0, 0.0));
    let c = perlin_corner(cell + vec2<f32>(0.0, 1.0), f - vec2<f32>(0.0, 1.0));
    let d = perlin_corner(cell + 1.0, f - 1.0);
    return 0.5 + 0.65 * mix(mix(a, b, w.x), mix(c, d, w.x), w.y);
}

fn inverted_voronoi_cloud(p: vec3<f32>, radius: f32, density: f32) -> f32 {
    let base = floor(p - 0.5);
    var nearest = 4.0;
    // With jitter <= 0.15 and support <= 0.84, the other seeds cannot contribute.
    for (var i = 0u; i < 8u; i++) {
        let cell = base + vec3<f32>(f32(i & 1u), f32((i >> 1u) & 1u), f32(i >> 2u));
        let key = cell.xz + cell.y * vec2<f32>(19.7, 47.3);
        let jitter = vec3<f32>(hash21(key), hash21(key + 31.7), hash21(key + 73.1)) - 0.5;
        let delta = p - (cell + 0.5 + jitter * 0.30);
        nearest = min(nearest, dot(delta, delta));
    }
    let inner = radius * mix(0.24, 0.67, density);
    let outer = mix(radius, 0.84, density);
    let core = 1.0 - smoothstep(inner, outer, sqrt(nearest));
    return mix(core, 1.0, density * density * 0.45);
}

// Controls: Voronoi weight, Perlin detail, density multiplier, density threshold.
fn cloud_density_layer(p: vec3<f32>, time: f32, controls: vec4<f32>, base_y: f32, top_y: f32, wind_speed: f32) -> f32 {
    let h = (p.y - base_y) / max(top_y - base_y, 16.0);
    let envelope = smoothstep(0.0, 0.18, h) * (1.0 - smoothstep(0.65, 1.0, h));
    let q = (p + vec3<f32>(time * 1.2 * wind_speed, 0.0, time * 0.45 * wind_speed)) * 0.012;
    let scaled = q * vec3<f32>(2.0, 1.0, 2.0);
    let shape = noise3(scaled) * 0.65 + noise3(scaled * 2.07) * 0.25 + noise3(scaled * 4.1) * 0.10;
    let threshold_shift = controls.w - 0.48;
    let original_layer = smoothstep(controls.w, controls.w + 0.24, shape) * envelope * 0.55;

    // A broad Perlin field controls where towers form and how high they rise.
    let footprint = scaled.xz * 0.32;
    let broad = perlin_coverage(footprint);
    let detail = perlin_coverage(footprint * 2.07 + vec2<f32>(8.4, -3.6));
    let coverage = clamp(broad + (detail - 0.5) * controls.y - threshold_shift, 0.0, 1.0);
    let tower_height = mix(0.26, 0.98, smoothstep(0.43, 0.73, coverage));
    let relative_height = h / tower_height;
    let base_cut = smoothstep(0.0, 0.045, h);
    let taper = 1.0 - smoothstep(0.24, 1.0, relative_height);
    let clustering = smoothstep(0.44 + max(h, 0.0) * 0.16, 0.76, coverage);
    if clustering * taper * base_cut <= 0.001 {
        return original_layer * controls.z;
    }

    // Rotate the seed lattice and warp its horizontal coordinates coherently.
    let horizontal = scaled.xz * 2.1;
    let rotated = vec2<f32>(
        dot(horizontal, vec2<f32>(0.819, -0.574)),
        dot(horizontal, vec2<f32>(0.574, 0.819)),
    );
    let warp_uv = rotated * 0.37;
    let drift = vec2<f32>(
        value_noise(warp_uv + vec2<f32>(11.3, 4.7)),
        value_noise(warp_uv + vec2<f32>(-7.1, 19.6)),
    );
    let warped = rotated + (drift - 0.5) * 1.8;
    let cells = vec3<f32>(warped.x, 0.52 + h * 2.15, warped.y);
    let radius = mix(0.30, 0.76, taper * clustering);
    let fill = smoothstep(0.20, 0.85, taper * clustering);
    var rolls = 0.0;
    if controls.x > 0.0 { rolls = inverted_voronoi_cloud(cells, radius, fill); }
    let perlin_body = smoothstep(0.43, 0.75, coverage + (shape - 0.5) * 0.30);
    let tower_body = mix(perlin_body, rolls, controls.x);
    return clamp(original_layer + tower_body * clustering * taper * base_cut * 1.35, 0.0, 1.0) * controls.z;
}

fn cloud_density(p: vec3<f32>, time: f32, controls: vec4<f32>) -> f32 {
    return cloud_density_layer(p, time, controls, 160.0, 220.0, 1.0);
}

// Integrate scattering below the cloud base, stopping at the visible surface.
fn cloud_shafts(origin: vec3<f32>, ray: vec3<f32>, surface_distance: f32,
    sun: vec3<f32>, sun_factor: f32, time: f32, samples: u32, controls: vec4<f32>) -> vec3<f32> {
    let moon = sun.y < 0.0;
    let light = select(sun, -sun, moon);
    let alignment = dot(ray, light);
    if light.y <= 0.012 || alignment <= 0.25 || origin.y >= 160.0 {
        return vec3<f32>(0.0);
    }
    var travel = min(surface_distance, 300.0);
    if ray.y > 0.0 {
        travel = min(travel, (160.0 - origin.y) / ray.y);
    }
    if travel <= 1.0 { return vec3<f32>(0.0); }

    let steps = clamp(samples, 4u, 32u);
    let inv_steps = 1.0 / f32(steps);
    let step_length = travel * inv_steps;
    // Keep grazing rays from probing thousands of blocks beyond the cloud field.
    let cloud_slope = 1.0 / max(light.y, 0.11);
    let extinction = 1.25 / max(light.y, 0.38);
    var transmitted = 0.0;
    for (var i = 0u; i < steps; i++) {
        let p = origin + ray * ((f32(i) + 0.5) * step_length);
        let lower_start = p.xz + light.xz * ((174.0 - p.y) * cloud_slope);
        let lower = cloud_density(vec3<f32>(lower_start.x, 174.0, lower_start.y), time, controls);
        let upper_start = lower_start + light.xz * (22.0 * cloud_slope);
        let upper = cloud_density(vec3<f32>(upper_start.x, 196.0, upper_start.y), time, controls);
        transmitted += exp(-(lower + upper) * extinction);
    }
    let phase = smoothstep(0.25, 0.86, alignment);
    let horizon = smoothstep(0.012, 0.14, light.y);
    let color = select(vec3<f32>(1.0, 0.71, 0.39), vec3<f32>(0.39, 0.60, 1.0), moon);
    let strength = select(0.24 * sun_factor, 0.14 * (1.0 - sun_factor), moon);
    return color * strength * horizon * phase * phase * (transmitted * inv_steps)
        * (1.0 - exp(-travel * 0.013));
}
