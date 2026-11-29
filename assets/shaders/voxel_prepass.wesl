import bevy_pbr::prepass::io::{Vertex, VertexOutput, FragmentOutput, decompress_vertex};
import bevy_pbr::render::{
    mesh_bindings::mesh,
    mesh_functions,
    mesh_view_bindings::view,
    pbr_bindings,
    pbr_functions,
    pbr_prepass_functions,
    pbr_types,
    view_transformations::position_world_to_clip,
};
import bevy_render::globals::Globals;

@if(BINDLESS)
import bevy_pbr::render::pbr_bindings::material_indices;
@if(BINDLESS)
import bevy_render::bindless::{bindless_samplers_filtering, bindless_textures_2d};
@if(DEFERRED_PREPASS)
import bevy_pbr::render::rgb9e5;

@group(constants::MATERIAL_BIND_GROUP) @binding(105)
var animation_metadata_atlas: texture_2d<f32>;

struct PrepassFrameSelection {
    current: vec2<f32>,
    next: vec2<f32>,
    blend: f32,
}

fn animated_frame_tiles(base_tile: vec2<f32>, time_seconds: f32) -> PrepassFrameSelection {
    var selection = PrepassFrameSelection(base_tile, base_tile, 0.0);
    let descriptor = vec4<u32>(round(
        textureLoad(animation_metadata_atlas, vec2<i32>(base_tile), 0) * 255.0,
    ));
    if descriptor.b == 0u {
        return selection;
    }
    let first_frame = descriptor.r + (descriptor.g << 8u);
    let frame_count = descriptor.b;
    var total_ticks = 0u;
    for (var frame_scan = 0u; frame_scan < frame_count; frame_scan = frame_scan + 1u) {
        let frame_slot = first_frame + frame_scan;
        let frame_time = vec4<u32>(round(textureLoad(
            animation_metadata_atlas,
            vec2<i32>(i32(frame_slot % 44u), i32(frame_slot / 44u + 44u)),
            0,
        ) * 255.0));
        total_ticks = total_ticks + max(frame_time.r + (frame_time.g << 8u), 1u);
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
    let current_frame = first_frame + frame_index;
    let next_frame = first_frame + ((frame_index + 1u) % frame_count);
    selection.current = vec2<f32>(f32(current_frame % 44u), f32(current_frame / 44u));
    selection.next = vec2<f32>(f32(next_frame % 44u), f32(next_frame / 44u));
    if descriptor.a > 0u {
        selection.blend = clamp(frame_elapsed / f32(frame_duration), 0.0, 1.0);
    }
    return selection;
}

@group(0) @binding(1) var<uniform> prepass_globals: Globals;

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
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> shader_cfg: VoxelShaderUniform;

fn sway_plant_pos(world_pos: vec4<f32>, local_y: f32, t: f32) -> vec4<f32> {
    var out = world_pos;
    let local_h = fract(local_y);
    if local_h > 0.1 {
        let phase = world_pos.x * 0.65 + world_pos.z * 0.55;
        let sway_x = sin(t * 1.7 + phase) * 0.038 + cos(t * 2.9 + phase * 1.3) * 0.015;
        let sway_z = cos(t * 1.4 + phase * 0.9) * 0.032;
        out.x += sway_x * local_h;
        out.z += sway_z * local_h;
    }
    return out;
}

fn sway_leaves_pos(world_pos: vec4<f32>, t: f32) -> vec4<f32> {
    var out = world_pos;
    let px = world_pos.x * 0.72 + world_pos.y * 0.43 + world_pos.z * 0.58;
    let pz = world_pos.z * 0.69 + world_pos.y * 0.37 - world_pos.x * 0.49;
    out.x += sin(t * 1.45 + px) * 0.045 + cos(t * 2.55 + world_pos.x * 1.31 - world_pos.z * 0.94) * 0.018;
    out.y += sin(t * 1.90 + world_pos.x * 0.53 + world_pos.z * 0.67 + world_pos.y * 0.41) * 0.024;
    out.z += cos(t * 1.35 + pz) * 0.040;
    return out;
}

@vertex
fn vertex(vertex_no_morph: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(vertex_no_morph, vertex_no_morph.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vertex_no_morph.instance_index);

    let world_pos = mesh_functions::mesh_position_local_to_world(
        world_from_local,
        vec4<f32>(vertex.position, 1.0),
    );
    var swayed_pos = world_pos;
    let sway = shader_cfg.freeze_geometry < 0.5 && (shader_cfg.effects & (1u << 12u)) != 0u;

    @if(VERTEX_UVS_B) {
        if sway && vertex.uv_b.y > 3.5 {
            swayed_pos = sway_leaves_pos(world_pos, prepass_globals.time);
        } else if sway && vertex.uv_b.y > 1.5 {
            swayed_pos = sway_plant_pos(world_pos, vertex.position.y, prepass_globals.time);
        }
    }

    @if(MOTION_VECTOR_PREPASS) {
        out.world_position = swayed_pos;
    }
    @else {
        out.world_position = world_pos;
    }
    out.position = position_world_to_clip(swayed_pos.xyz);

    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION) {
        out.unclipped_depth = out.position.z;
        out.position.z = min(out.position.z, 1.0);
    }

    @if(VERTEX_UVS_A) {
        out.uv = vertex.uv;
    }
    @if(VERTEX_UVS_B) {
        out.uv_b = vertex.uv_b;
    }

    @if(NORMAL_PREPASS_OR_DEFERRED_PREPASS && VERTEX_NORMALS) {
        out.world_normal = mesh_functions::mesh_normal_local_to_world(
            vertex.normal,
            vertex_no_morph.instance_index,
        );
    }
    @if(NORMAL_PREPASS_OR_DEFERRED_PREPASS && VERTEX_TANGENTS) {
        out.world_tangent = mesh_functions::mesh_tangent_local_to_world(
            world_from_local,
            vertex.tangent,
            vertex_no_morph.instance_index,
        );
    }

    @if(VERTEX_COLORS) {
        out.color = vertex.color;
    }

    @if(MOTION_VECTOR_PREPASS) {
        let prev_model = mesh_functions::get_previous_world_from_local(vertex_no_morph.instance_index);
        var prev_world = mesh_functions::mesh_position_local_to_world(
            prev_model,
            vec4<f32>(vertex.position, 1.0),
        );
        @if(VERTEX_UVS_B) {
            if sway && vertex.uv_b.y > 3.5 {
                prev_world = sway_leaves_pos(
                    prev_world,
                    prepass_globals.time - prepass_globals.delta_time,
                );
            } else if sway && vertex.uv_b.y > 1.5 {
                prev_world = sway_plant_pos(
                    prev_world,
                    vertex.position.y,
                    prepass_globals.time - prepass_globals.delta_time,
                );
            }
        }
        out.previous_world_position = prev_world;
    }

    @if(VERTEX_OUTPUT_INSTANCE_INDEX) {
        out.instance_index = vertex_no_morph.instance_index;
    }
    @if(VISIBILITY_RANGE_DITHER) {
        out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(
            vertex_no_morph.instance_index,
            world_from_local[3],
        );
    }

    return out;
}

fn voxel_prepass_alpha_discard(in: VertexOutput) {
    @if(MAY_DISCARD) {
        @if(BINDLESS) {
            let slot = mesh[in.instance_index].material_and_lightmap_bind_group_slot & 0xffffu;
            var output_color: vec4<f32> = pbr_bindings::material_array[material_indices[slot].material].base_color;
            let flags = pbr_bindings::material_array[material_indices[slot].material].flags;
            let alpha_cutoff = pbr_bindings::material_array[material_indices[slot].material].alpha_cutoff;
        }
        @else {
            var output_color: vec4<f32> = pbr_bindings::material.base_color;
            let flags = pbr_bindings::material.flags;
            let alpha_cutoff = pbr_bindings::material.alpha_cutoff;
        }

        let wp = in.world_position.xyz;
        let wp_ddx = dpdx(wp);
        let wp_ddy = dpdy(wp);

        @if(VERTEX_UVS_A) {
            // The atlas is alpha-masked in the main material, so shadow silhouettes must
            // sample the same tile. This covers foliage, panes, doors, and generated sprites;
            // frame interpolation blends alpha here and full color in the main pass.
            var sample_uv = in.uv;
            var next_sample_uv = in.uv;
            var animation_blend = 0.0;
            if in.uv.x >= 5.0 {
                let source_uv_ddx = dpdx(in.uv);
                let source_uv_ddy = dpdy(in.uv);
                let uv_is_explicit = dot(source_uv_ddx, source_uv_ddx)
                    + dot(source_uv_ddy, source_uv_ddy) > 0.000001;
                let base_tile = floor(in.uv - vec2<f32>(10.0));
                let selection = animated_frame_tiles(base_tile, prepass_globals.time);
                animation_blend = selection.blend;
                let cols = 44.0;
                let tile_span = 1.0 / cols;
                let inset = tile_span * 0.02;
                var local_uv: vec2<f32>;
                if uv_is_explicit {
                    local_uv = fract(in.uv - vec2<f32>(10.0));
                } else {
                    let face_n = abs(cross(wp_ddx, wp_ddy));
                    var deriv_pos: vec2<f32>;
                    if face_n.y >= face_n.x && face_n.y >= face_n.z {
                        deriv_pos = wp.xz;
                    } else if face_n.x >= face_n.z {
                        deriv_pos = vec2<f32>(wp.z, -wp.y);
                    } else {
                        deriv_pos = vec2<f32>(wp.x, -wp.y);
                    }
                    local_uv = fract(deriv_pos);
                }
                let uv_size = tile_span - 2.0 * inset;
                sample_uv = selection.current * tile_span + vec2<f32>(inset) + local_uv * uv_size;
                next_sample_uv = selection.next * tile_span + vec2<f32>(inset) + local_uv * uv_size;
            }
            if (flags & pbr_types::STANDARD_MATERIAL_FLAGS_BASE_COLOR_TEXTURE_BIT) != 0u {
                @if(BINDLESS)
                let texture = bindless_textures_2d[material_indices[slot].base_color_texture];
                @else
                let texture = pbr_bindings::base_color_texture;
                @if(BINDLESS)
                let sampler_ = bindless_samplers_filtering[material_indices[slot].base_color_sampler];
                @else
                let sampler_ = pbr_bindings::base_color_sampler;
                var atlas_color = textureSampleLevel(
                    texture,
                    sampler_,
                    sample_uv,
                    0.0,
                );
                if animation_blend > 0.0 {
                    let next_color = textureSampleLevel(
                        texture,
                        sampler_,
                        next_sample_uv,
                        0.0,
                    );
                    atlas_color = mix(atlas_color, next_color, animation_blend);
                }
                output_color = output_color * atlas_color;
            }
        }

        pbr_prepass_functions::prepass_alpha_discard(flags, alpha_cutoff, output_color);
    }
}

@if(PREPASS_FRAGMENT)
@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    @if(VISIBILITY_RANGE_DITHER)
    pbr_functions::visibility_range_dither(in.position, in.visibility_range_dither);

    voxel_prepass_alpha_discard(in);

    var out: FragmentOutput;

    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    out.frag_depth = in.unclipped_depth;

    @if(NORMAL_PREPASS) {
        @if(BINDLESS)
        let flags = pbr_bindings::material_array[material_indices[mesh[in.instance_index].material_and_lightmap_bind_group_slot & 0xffffu].material].flags;
        @else
        let flags = pbr_bindings::material.flags;
        let double_sided = (flags & pbr_types::STANDARD_MATERIAL_FLAGS_DOUBLE_SIDED_BIT) != 0u;
        let mesh_flags = mesh[in.instance_index].flags;
        let is_logically_front = pbr_functions::winding_corrected_front_facing(mesh_flags, is_front);
        let normal = pbr_functions::prepare_world_normal(in.world_normal, double_sided, is_logically_front);
        out.normal = vec4(normal * 0.5 + vec3(0.5), 1.0);
    }

    @if(MOTION_VECTOR_PREPASS)
    out.motion_vector = pbr_prepass_functions::calculate_motion_vector(
        in.world_position,
        in.previous_world_position,
    );

    @if(DEFERRED_PREPASS) {
        out.deferred = vec4(0u, rgb9e5::vec3_to_rgb9e5_(vec3(1.0, 0.0, 1.0)), 0u, 0u);
        out.deferred_lighting_pass_id = 1u;
    }

    return out;
}
@else
@fragment
fn fragment(in: VertexOutput) {
    voxel_prepass_alpha_discard(in);
}
