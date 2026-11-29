use bevy::{
    anti_alias::taa::TemporalAntiAliasing,
    prelude::*,
    solari::prelude::{RaytracingMesh3d, SolariLighting},
};
use crate::{shader_pack::VoxelMaterial, world::ChunkMesh, ChunkRenderAssets};

#[derive(Resource)]
pub struct RtMaterial(Handle<StandardMaterial>);

#[derive(Component)]
pub struct TorchRtLight;

/// All spawn / edit / neighbour-rebuild routes change Mesh3d. Synchronizing
/// here also updates the BLAS handle after edits; despawning the entity removes RT.
pub fn sync_chunks(
    mut commands: Commands,
    assets: Res<ChunkRenderAssets>,
    sources: Res<Assets<VoxelMaterial>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    cached: Option<Res<RtMaterial>>,
    chunks: Query<(Entity, &Mesh3d, &ChunkMesh, Option<&Children>), Changed<Mesh3d>>,
    torch_lights: Query<(), With<TorchRtLight>>,
    world: Res<crate::WorldState>,
    mut lights: Query<&mut DirectionalLight>,
) {
    if !super::rt_active() { return; }
    let material = if let Some(cached) = cached { cached.0.clone() } else {
        let Some(source) = sources.get(&assets.material) else { return; };
        let mut material = source.base.clone();
        material.opaque_render_method = bevy::pbr::OpaqueRendererMethod::Deferred;
        // Ray-hit and primary-hit geometry use the same conventional atlas UVs.
        let handle = materials.add(material);
        commands.insert_resource(RtMaterial(handle.clone()));
        handle
    };
    for (entity, mesh, chunk, children) in &chunks {
        commands.entity(entity)
            .remove::<MeshMaterial3d<VoxelMaterial>>()
            .insert((MeshMaterial3d(material.clone()), RaytracingMesh3d(mesh.0.clone())));
        if let Some(children) = children {
            for child in children.iter() {
                if torch_lights.contains(child) { commands.entity(child).despawn(); }
            }
        }
        // The custom fragment shader's torch glow does not exist in StandardMaterial.
        // Represent torches as real lights for direct / indirect Solari lighting.
        if let Some(data) = world.0.loaded.get(&(chunk.cx, chunk.cz)) {
            let mut count = 0;
            'scan: for y in 0..crate::world::H as i32 {
                for z in 0..crate::world::D as i32 {
                    for x in 0..crate::world::W as i32 {
                        if data.get(x, y, z) != crate::world::Block::TORCH { continue; }
                        commands.spawn((
                            PointLight { color: Color::srgb(1.0, 0.60, 0.26),
                                intensity: 700.0, range: 14.0, radius: 0.08, ..default() },
                            Transform::from_xyz(x as f32 + 0.5, y as f32 + 0.8, z as f32 + 0.5),
                            ChildOf(entity), TorchRtLight,
                        ));
                        count += 1;
                        if count >= 32 { break 'scan; }
                    }
                }
            }
        }
    }
    // Keep raster shadow maps: forward-rendered water and fog still need them.
    for mut light in &mut lights {
        if !light.shadow_maps_enabled { light.shadow_maps_enabled = true; }
    }
}

/// Reset after world changes or teleports, not after every streamed chunk.
/// Per-frame resets would prevent temporal lighting from converging.
pub fn reset_camera_history(
    session: Res<crate::GameSession>,
    mut last_world: Local<Option<String>>,
    mut last_position: Local<Option<Vec3>>,
    mut cameras: Query<(&Transform, &mut SolariLighting, Option<&mut TemporalAntiAliasing>)>,
) {
    let world = session.active_world.as_ref().map(|w| w.id.clone());
    let changed = *last_world != world;
    for (transform, mut solari, taa) in &mut cameras {
        let jumped = last_position.is_some_and(|p| p.distance_squared(transform.translation) > 64.0);
        if changed || jumped {
            solari.reset = true;
            if let Some(mut taa) = taa { taa.reset = true; }
        }
        *last_position = Some(transform.translation);
    }
    *last_world = world;
}
