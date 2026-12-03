// Common material layout and animated atlas selection for forward and cutout passes.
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
    lightweight: u32,
    overdrive_wetness: f32,
    rain_intensity: f32,
    rt_colored_glass: u32,
    rt_mode: u32,
    lightning: f32,
}

// UV1.y encodes block light plus a material band: plants +2, leaves +4,
// ice +8 and glass +12. Limit sway to the two vegetation bands only.
fn voxel_is_plant_band(value: f32) -> bool {
    return value > 1.5 && value < 3.5;
}

fn voxel_is_leaf_band(value: f32) -> bool {
    return value > 3.5 && value < 7.5;
}

@group(constants::MATERIAL_BIND_GROUP) @binding(105)
var animation_metadata_atlas: texture_2d<f32>;

struct AtlasFrameSelection {
    current: vec2<f32>,
    next: vec2<f32>,
    blend: f32,
}

fn animated_frame_tiles(base_tile: vec2<f32>, time_seconds: f32) -> AtlasFrameSelection {
    var selection = AtlasFrameSelection(base_tile, base_tile, 0.0);
    let descriptor = vec4<u32>(round(
        textureLoad(animation_metadata_atlas, vec2<i32>(base_tile), 0) * 255.0,
    ));
    if descriptor.b == 0u {
        return selection;
    }
    let first_frame = descriptor.r + (descriptor.g << 8u);
    let frame_count = descriptor.b;
    // The CPU stores cycle length in a third strip. Equal-duration animations
    // can select their frame directly, with no per-frame metadata scans.
    let summary = vec4<u32>(round(textureLoad(
        animation_metadata_atlas, vec2<i32>(base_tile) + vec2<i32>(0, 88), 0,
    ) * 255.0));
    let cycle_ticks = max(summary.r | (summary.g << 8u) | (summary.b << 16u), 1u);
    let elapsed_ticks = max(time_seconds, 0.0) * 20.0;
    var frame_elapsed = elapsed_ticks
        - floor(elapsed_ticks / f32(cycle_ticks)) * f32(cycle_ticks);
    var frame_index = 0u;
    var frame_duration = 1u;
    if summary.a != 0u {
        frame_duration = max(cycle_ticks / frame_count, 1u);
        frame_index = min(u32(max(frame_elapsed, 0.0)) / frame_duration, frame_count - 1u);
        frame_elapsed -= f32(frame_index * frame_duration);
    } else {
        for (var frame_scan = 0u; frame_scan < frame_count; frame_scan = frame_scan + 1u) {
            let frame_slot = first_frame + frame_scan;
            let frame_time = vec4<u32>(round(textureLoad(
                animation_metadata_atlas,
                vec2<i32>(i32(frame_slot % 44u), i32(frame_slot / 44u + 44u)),
                0,
            ) * 255.0));
            let duration = max(frame_time.r + (frame_time.g << 8u), 1u);
            if frame_elapsed < f32(duration) {
                frame_index = frame_scan;
                frame_duration = duration;
                break;
            }
            frame_elapsed = frame_elapsed - f32(duration);
        }
    }
    let current_frame = first_frame + frame_index;
    let next_frame = first_frame + ((frame_index + 1u) % frame_count);
    selection.current = vec2<f32>(f32(current_frame % 44u), f32(current_frame / 44u));
    selection.next = vec2<f32>(f32(next_frame % 44u), f32(next_frame / 44u));
    if descriptor.a > 0u {
        selection.blend = clamp(frame_elapsed / f32(frame_duration), 0.0, 1.0);
    }
    return selection;
}
