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

@group(0) @binding(1) var<uniform> prepass_globals: Globals;

@if(BINDLESS)
import bevy_pbr::render::pbr_bindings::material_indices;
@if(BINDLESS)
import bevy_render::bindless::{bindless_samplers_filtering, bindless_textures_2d};
@if(DEFERRED_PREPASS)
import bevy_pbr::render::rgb9e5;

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

@vertex
fn vertex(vertex_no_morph: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(vertex_no_morph, vertex_no_morph.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vertex_no_morph.instance_index);

    var world_pos = mesh_functions::mesh_position_local_to_world(
        world_from_local,
        vec4<f32>(vertex.position, 1.0),
    );

    @if(VERTEX_UVS_B) {
        if vertex.uv_b.y > 1.5 && vertex.uv_b.y < 3.5 {
            world_pos = sway_plant_pos(world_pos, vertex.position.y, prepass_globals.time);
        }
    }

    out.world_position = world_pos;
    out.position = position_world_to_clip(world_pos.xyz);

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
            if vertex.uv_b.y > 1.5 && vertex.uv_b.y < 3.5 {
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

        @if(VERTEX_UVS_A) {
            // Greedy-meshed quads encode tile coordinates as `10.0 + tile_xy` (>= 5.0).
            // All greedy-meshed blocks and tree leaves are solid-alpha (255), whereas
            // cross-quad flora and torches use direct atlas UVs (< 5.0) and need alpha cutout.
            // Sampling mip level 0 stabilizes vegetation shadow cutouts against shimmer.
            var sample_uv = in.uv;
            if in.uv.x >= 5.0 {
                sample_uv = vec2<f32>(0.0625, 0.0625);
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
                output_color = output_color * textureSampleLevel(
                    texture,
                    sampler_,
                    sample_uv,
                    0.0,
                );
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
