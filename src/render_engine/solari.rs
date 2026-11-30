use bevy::{
    anti_alias::taa::TemporalAntiAliasing,
    prelude::*,
    solari::prelude::{RaytracingMesh3d, SolariLighting},
};
use crate::{
    settings::RenderEngineMode,
    shader_pack::VoxelMaterial,
    world::{ChunkMesh, ChunkRtSourceMesh, ChunkWaterMesh},
    ChunkRenderAssets,
};

#[derive(Resource)]
pub struct RtMaterials {
    pub solari_deferred: Handle<StandardMaterial>,
    pub bvh_opaque_proxy: Handle<StandardMaterial>,
    pub bvh_water_proxy: Handle<StandardMaterial>,
    pub torch_emitter_mat: Handle<StandardMaterial>,
    pub lava_emitter_mat: Handle<StandardMaterial>,
    pub torch_emitter_mesh: Handle<Mesh>,
    pub lava_emitter_mesh: Handle<Mesh>,
    pub revision: u64,
}

#[derive(Component)]
pub struct TorchRtLight;

#[derive(Component)]
pub struct RtBvhProxy;

pub fn solari_lighting_for(mode: RenderEngineMode) -> SolariLighting {
    match mode {
        RenderEngineMode::Pathtracing => SolariLighting {
            reset: true,
            restir: true,
            confidence_weight_cap: 18.0,
            primary_di_samples: 8,
            secondary_di_samples: 4,
            max_bounces: 5,
            world_cache_max_temporal_samples: 48.0,
            world_cache_direct_light_sample_count: 32,
            world_cache_max_gi_ray_distance: 96.0,
            world_cache_cell_updates_soft_target: 48_000,
            ..default()
        },
        _ => SolariLighting {
            reset: true,
            restir: true,
            confidence_weight_cap: 8.0,
            primary_di_samples: 4,
            secondary_di_samples: 2,
            max_bounces: 2,
            world_cache_max_temporal_samples: 24.0,
            world_cache_direct_light_sample_count: 16,
            world_cache_max_gi_ray_distance: 40.0,
            world_cache_cell_updates_soft_target: 24_000,
            ..default()
        },
    }
}

fn build_rt_standard_material(source: &VoxelMaterial, deferred: bool) -> StandardMaterial {
    let mut material = source.base.clone();
    material.opaque_render_method = if deferred {
        bevy::material::OpaqueRendererMethod::Deferred
    } else {
        bevy::material::OpaqueRendererMethod::Forward
    };
    material.normal_map_texture = source.extension.normal_height_atlas.clone();
    if let Some(orm) = source.extension.orm_atlas.clone() {
        material.metallic_roughness_texture = Some(orm);
        material.perceptual_roughness = 1.0;
        material.metallic = 1.0;
    }
    material
}

fn build_emitter_box_mesh(size: Vec3) -> Mesh {
    let mut mesh = Mesh::from(Cuboid::new(size.x, size.y, size.z));
    if let Some(bevy::mesh::Indices::U16(idx16)) = mesh.indices().cloned() {
        let idx32: Vec<u32> = idx16.into_iter().map(u32::from).collect();
        mesh.insert_indices(bevy::mesh::Indices::U32(idx32));
    }
    let mut mesh = mesh
        .with_generated_tangents()
        .expect("Cuboid UVs always support MikkTSpace tangents");
    mesh.enable_raytracing = true;
    mesh
}

/// Synchronizes hardware raytracing BLAS/TLAS components across:
/// - Full Solari RT / PT modes (`RaytracingMesh3d` + deferred `StandardMaterial` + emissive area-light torches/lava)
/// - Hybrid forward modes (`RtShadows` & `Experimental RT Reflections` via raster-invisible `RtBvhProxy` children)
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_chunks(
    mut commands: Commands,
    assets: Res<ChunkRenderAssets>,
    sources: Res<Assets<VoxelMaterial>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut cached: Option<ResMut<RtMaterials>>,
    solari_chunks: Query<
        (
            Entity,
            &Mesh3d,
            &ChunkMesh,
            Option<&Children>,
            Option<&ChunkRtSourceMesh>,
        ),
        Or<(Changed<Mesh3d>, Without<RaytracingMesh3d>)>,
    >,
    hybrid_opaque_chunks: Query<
        (Entity, &ChunkRtSourceMesh, Option<&Children>),
        (With<ChunkMesh>, Changed<ChunkRtSourceMesh>),
    >,
    water_rt_chunks: Query<
        (Entity, &ChunkRtSourceMesh, Option<&Children>),
        (With<ChunkWaterMesh>, Changed<ChunkRtSourceMesh>),
    >,
    stale_solari_chunks: Query<Entity, (With<ChunkMesh>, With<RaytracingMesh3d>)>,
    torch_lights: Query<Entity, With<TorchRtLight>>,
    bvh_proxies: Query<Entity, With<RtBvhProxy>>,
    mut proxy_meshes: Query<&mut RaytracingMesh3d, (With<RtBvhProxy>, Without<ChunkMesh>)>,
    world: Res<crate::WorldState>,
) {
    if !super::rt_bvh_active() {
        for entity in &stale_solari_chunks {
            commands
                .entity(entity)
                .remove::<(RaytracingMesh3d, MeshMaterial3d<StandardMaterial>)>()
                .insert(MeshMaterial3d(assets.material.clone()));
        }
        for proxy in &bvh_proxies {
            commands.entity(proxy).despawn();
        }
        for light in &torch_lights {
            commands.entity(light).despawn();
        }
        return;
    }

    let Some(source) = sources.get(&assets.material) else {
        return;
    };

    let (
        solari_mat,
        opaque_proxy_mat,
        water_proxy_mat,
        torch_emit_mat,
        lava_emit_mat,
        torch_emit_mesh,
        lava_emit_mesh,
    ) = match cached.as_deref_mut() {
        Some(rt_mats) if rt_mats.revision == assets.texture_layout_revision => (
            rt_mats.solari_deferred.clone(),
            rt_mats.bvh_opaque_proxy.clone(),
            rt_mats.bvh_water_proxy.clone(),
            rt_mats.torch_emitter_mat.clone(),
            rt_mats.lava_emitter_mat.clone(),
            rt_mats.torch_emitter_mesh.clone(),
            rt_mats.lava_emitter_mesh.clone(),
        ),
        Some(rt_mats) => {
            if let Some(mut m) = materials.get_mut(&rt_mats.solari_deferred) {
                *m = build_rt_standard_material(source, true);
            }
            if let Some(mut m) = materials.get_mut(&rt_mats.bvh_opaque_proxy) {
                *m = build_rt_standard_material(source, false);
            }
            rt_mats.revision = assets.texture_layout_revision;
            (
                rt_mats.solari_deferred.clone(),
                rt_mats.bvh_opaque_proxy.clone(),
                rt_mats.bvh_water_proxy.clone(),
                rt_mats.torch_emitter_mat.clone(),
                rt_mats.lava_emitter_mat.clone(),
                rt_mats.torch_emitter_mesh.clone(),
                rt_mats.lava_emitter_mesh.clone(),
            )
        }
        None => {
            let solari_deferred = materials.add(build_rt_standard_material(source, true));
            let bvh_opaque_proxy = materials.add(build_rt_standard_material(source, false));
            let bvh_water_proxy = materials.add(StandardMaterial {
                base_color: Color::srgb(0.10, 0.38, 0.72),
                perceptual_roughness: 0.02,
                metallic: 0.0,
                reflectance: 0.92,
                ..default()
            });
            let torch_emitter_mat = materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.78, 0.42),
                emissive: LinearRgba::rgb(260.0, 145.0, 48.0),
                perceptual_roughness: 0.9,
                opaque_render_method: bevy::material::OpaqueRendererMethod::Deferred,
                ..default()
            });
            let lava_emitter_mat = materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.42, 0.08),
                emissive: LinearRgba::rgb(85.0, 24.0, 3.5),
                perceptual_roughness: 0.85,
                opaque_render_method: bevy::material::OpaqueRendererMethod::Deferred,
                ..default()
            });
            let torch_emitter_mesh = meshes.add(build_emitter_box_mesh(Vec3::new(0.14, 0.16, 0.14)));
            let lava_emitter_mesh = meshes.add(build_emitter_box_mesh(Vec3::new(0.92, 0.06, 0.92)));
            commands.insert_resource(RtMaterials {
                solari_deferred: solari_deferred.clone(),
                bvh_opaque_proxy: bvh_opaque_proxy.clone(),
                bvh_water_proxy: bvh_water_proxy.clone(),
                torch_emitter_mat: torch_emitter_mat.clone(),
                lava_emitter_mat: lava_emitter_mat.clone(),
                torch_emitter_mesh: torch_emitter_mesh.clone(),
                lava_emitter_mesh: lava_emitter_mesh.clone(),
                revision: assets.texture_layout_revision,
            });
            (
                solari_deferred,
                bvh_opaque_proxy,
                bvh_water_proxy,
                torch_emitter_mat,
                lava_emitter_mat,
                torch_emitter_mesh,
                lava_emitter_mesh,
            )
        }
    };

    if super::rt_active() {
        for (entity, mesh, chunk, children, rt_src) in &solari_chunks {
            // Prefer the transparent-filtered BLAS proxy when the chunk has
            // one so glass does not block sun shadows or GI rays; otherwise the
            // raster mesh is already the full geometry.
            let blas = rt_src
                .map(|src| src.0.clone())
                .unwrap_or_else(|| mesh.0.clone());
            commands
                .entity(entity)
                .remove::<MeshMaterial3d<VoxelMaterial>>()
                .insert((
                    MeshMaterial3d(solari_mat.clone()),
                    RaytracingMesh3d(blas),
                ));

            if let Some(children) = children {
                for child in children.iter() {
                    if torch_lights.contains(child) || bvh_proxies.contains(child) {
                        commands.entity(child).despawn();
                    }
                }
            }

            if let Some(data) = world.0.loaded.get(&(chunk.cx, chunk.cz)) {
                let mut count = 0usize;
                'scan: for y in 0..crate::world::H as i32 {
                    for z in 0..crate::world::D as i32 {
                        for x in 0..crate::world::W as i32 {
                            let block = data.get(x, y, z);
                            if block == crate::world::Block::TORCH {
                                commands.spawn((
                                    // Mesh3d is required: it is what syncs the entity into
                                    // the render world (and allocates the mesh) so Solari can
                                    // register the emissive box as a light source.
                                    Mesh3d(torch_emit_mesh.clone()),
                                    RaytracingMesh3d(torch_emit_mesh.clone()),
                                    MeshMaterial3d(torch_emit_mat.clone()),
                                    Transform::from_xyz(
                                        x as f32 + 0.5,
                                        y as f32 + 0.68,
                                        z as f32 + 0.5,
                                    ),
                                    ChildOf(entity),
                                    TorchRtLight,
                                ));
                                count += 1;
                            } else if block == crate::world::Block::LAVA
                                && data.get(x, y + 1, z) == crate::world::Block::AIR
                                && ((x + z) & 1) == 0
                            {
                                commands.spawn((
                                    // See the torch branch: Mesh3d syncs the emitter so
                                    // Solari can register it as an emissive light.
                                    Mesh3d(lava_emit_mesh.clone()),
                                    RaytracingMesh3d(lava_emit_mesh.clone()),
                                    MeshMaterial3d(lava_emit_mat.clone()),
                                    Transform::from_xyz(
                                        x as f32 + 0.5,
                                        y as f32 + 0.90,
                                        z as f32 + 0.5,
                                    ),
                                    ChildOf(entity),
                                    TorchRtLight,
                                ));
                                count += 1;
                            }
                            if count >= 40 {
                                break 'scan;
                            }
                        }
                    }
                }
            }
        }
    } else {
        for entity in &stale_solari_chunks {
            commands
                .entity(entity)
                .remove::<(RaytracingMesh3d, MeshMaterial3d<StandardMaterial>)>()
                .insert(MeshMaterial3d(assets.material.clone()));
        }
        for light in &torch_lights {
            commands.entity(light).despawn();
        }
        // Hybrid forward mode (`RtShadows` and/or `Experimental RT Reflections`):
        // Keep `VoxelMaterial` on the main chunk entity and maintain a raster-invisible BVH child proxy.
        for (entity, rt_src, children) in &hybrid_opaque_chunks {
            let mut updated_existing = false;
            if let Some(children) = children {
                for child in children.iter() {
                    if let Ok(mut rt_mesh) = proxy_meshes.get_mut(child) {
                        if !updated_existing {
                            rt_mesh.0 = rt_src.0.clone();
                            updated_existing = true;
                        } else {
                            commands.entity(child).despawn();
                        }
                    }
                }
            }
            if !updated_existing {
                commands.spawn((
                    RtBvhProxy,
                    RaytracingMesh3d(rt_src.0.clone()),
                    MeshMaterial3d(opaque_proxy_mat.clone()),
                    Transform::IDENTITY,
                    ChildOf(entity),
                ));
            }
        }
    }

    // Water BVH proxies for hardware ray-traced water reflections & underwater aqua shadow tinting
    for (entity, rt_src, children) in &water_rt_chunks {
        let mut updated_existing = false;
        if let Some(children) = children {
            for child in children.iter() {
                if let Ok(mut rt_mesh) = proxy_meshes.get_mut(child) {
                    if !updated_existing {
                        rt_mesh.0 = rt_src.0.clone();
                        updated_existing = true;
                    } else {
                        commands.entity(child).despawn();
                    }
                }
            }
        }
        if !updated_existing {
            commands.spawn((
                RtBvhProxy,
                RaytracingMesh3d(rt_src.0.clone()),
                MeshMaterial3d(water_proxy_mat.clone()),
                Transform::IDENTITY,
                ChildOf(entity),
            ));
        }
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
            if let Some(mut taa) = taa {
                taa.reset = true;
            }
        }
        *last_position = Some(transform.translation);
    }
    *last_world = world;
}
