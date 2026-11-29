import bevy_pbr::render::mesh_bindings::mesh;
import bevy_pbr::render::mesh_functions;
import bevy_pbr::render::mesh_view_bindings::globals;
import bevy_pbr::render::forward_io::{Vertex, VertexOutput};
import bevy_pbr::render::view_transformations::position_world_to_clip;

@vertex
fn vertex(vertex_no_morph: Vertex) -> VertexOutput {
    var out: VertexOutput;
    var vertex = vertex_no_morph;

    var world_from_local = mesh_functions::get_world_from_local(vertex_no_morph.instance_index);

    @if(VERTEX_NORMALS) {
        out.world_normal = mesh_functions::mesh_normal_local_to_world(
            vertex.normal,
            vertex_no_morph.instance_index
        );
    }

    @if(VERTEX_POSITIONS) {
        let world_pos = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0));
        var swayed_pos = world_pos;

        @if(VERTEX_UVS_B) {
            if vertex.uv_b.y > 3.5 {
                // Tree canopy leaves: continuous world-space 3D breeze so adjacent
                // greedy-merged quads stay watertight and textures stay locked to out.world_position.
                let t = globals.time;
                let phase = world_pos.x * 0.45 + world_pos.y * 0.35 + world_pos.z * 0.40;
                let sway_x = sin(t * 1.45 + phase) * 0.045 + cos(t * 2.5 + phase * 1.2) * 0.018;
                let sway_y = sin(t * 1.85 + phase * 1.1) * 0.022;
                let sway_z = cos(t * 1.30 + phase * 0.85) * 0.040;
                swayed_pos.x += sway_x;
                swayed_pos.y += sway_y;
                swayed_pos.z += sway_z;
            } else if vertex.uv_b.y > 1.5 {
                // Cross-quad vegetation encodes (uv_b.y > 1.5). Only sway upper vertices (fract(y) > 0.1).
                let local_h = fract(vertex.position.y);
                if local_h > 0.1 {
                    let t = globals.time;
                    let phase = world_pos.x * 0.65 + world_pos.z * 0.55;
                    let sway_x = sin(t * 1.7 + phase) * 0.065 + cos(t * 2.9 + phase * 1.3) * 0.025;
                    let sway_z = cos(t * 1.4 + phase * 0.9) * 0.055;
                    swayed_pos.x += sway_x * local_h;
                    swayed_pos.z += sway_z * local_h;
                }
            }
        }

        out.world_position = world_pos;
        out.position = position_world_to_clip(swayed_pos.xyz);
    }

    @if(VERTEX_UVS_A) {
        out.uv = vertex.uv;
    }
    @if(VERTEX_UVS_B) {
        out.uv_b = vertex.uv_b;
    }

    @if(VERTEX_TANGENTS) {
        out.world_tangent = mesh_functions::mesh_tangent_local_to_world(
            world_from_local,
            vertex.tangent,
            vertex_no_morph.instance_index
        );
    }

    @if(VERTEX_COLORS) {
        out.color = vertex.color;
    }

    @if(VERTEX_OUTPUT_INSTANCE_INDEX) {
        out.instance_index = vertex_no_morph.instance_index;
    }

    @if(VISIBILITY_RANGE_DITHER) {
        out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(
            vertex_no_morph.instance_index, world_from_local[3]);
    }

    return out;
}
