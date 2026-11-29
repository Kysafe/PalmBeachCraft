import bevy_pbr::render::mesh_bindings::mesh;
import bevy_pbr::render::mesh_functions;
import bevy_pbr::render::mesh_view_bindings::globals;
import bevy_pbr::render::forward_io::{Vertex, VertexOutput};
import bevy_pbr::render::view_transformations::position_world_to_clip;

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
                swayed_pos = sway_leaves_pos(world_pos, globals.time);
            } else if vertex.uv_b.y > 1.5 {
                let local_h = fract(vertex.position.y);
                if local_h > 0.1 {
                    let t = globals.time;
                    let phase = world_pos.x * 0.65 + world_pos.z * 0.55;
                    let sway_x = sin(t * 1.7 + phase) * 0.038 + cos(t * 2.9 + phase * 1.3) * 0.015;
                    let sway_z = cos(t * 1.4 + phase * 0.9) * 0.032;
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
