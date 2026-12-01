use bevy::{
    anti_alias::taa::TemporalAntiAliasing,
    light::EnvironmentMapLight,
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
            secondary_di_samples: 4,
            max_bounces: 3,
            world_cache_max_temporal_samples: 32.0,
            world_cache_direct_light_sample_count: 24,
            world_cache_max_gi_ray_distance: 96.0,
            world_cache_cell_updates_soft_target: 24_000,
            ..default()
        },
    }
}

fn build_rt_standard_material(source: &VoxelMaterial) -> StandardMaterial {
    let mut material = source.base.clone();
    material.opaque_render_method = bevy::material::OpaqueRendererMethod::Deferred;
    material.normal_map_texture = source.extension.normal_height_atlas.clone();
    if let Some(orm) = source.extension.orm_atlas.clone() {
        // ORM texture = (roughness, metalness) channels; keep the painted
        // roughness but leave metalness at 0 so terrain never renders as a
        // dark mirror under the ray-traced lighting.
        material.metallic_roughness_texture = Some(orm);
        material.perceptual_roughness = 1.0;
        material.metallic = 0.0;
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
/// - Raster-invisible `RtBvhProxy` water children so glass/water surfaces can appear in BVH reflections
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
        water_proxy_mat,
        torch_emit_mat,
        lava_emit_mat,
        torch_emit_mesh,
        lava_emit_mesh,
    ) = match cached.as_deref_mut() {
        Some(rt_mats) if rt_mats.revision == assets.texture_layout_revision => (
            rt_mats.solari_deferred.clone(),
            rt_mats.bvh_water_proxy.clone(),
            rt_mats.torch_emitter_mat.clone(),
            rt_mats.lava_emitter_mat.clone(),
            rt_mats.torch_emitter_mesh.clone(),
            rt_mats.lava_emitter_mesh.clone(),
        ),
        Some(rt_mats) => {
            if let Some(mut m) = materials.get_mut(&rt_mats.solari_deferred) {
                *m = build_rt_standard_material(source);
            }
            rt_mats.revision = assets.texture_layout_revision;
            (
                rt_mats.solari_deferred.clone(),
                rt_mats.bvh_water_proxy.clone(),
                rt_mats.torch_emitter_mat.clone(),
                rt_mats.lava_emitter_mat.clone(),
                rt_mats.torch_emitter_mesh.clone(),
                rt_mats.lava_emitter_mesh.clone(),
            )
        }
        None => {
            let solari_deferred = materials.add(build_rt_standard_material(source));
            let bvh_water_proxy = materials.add(StandardMaterial {
                base_color: Color::srgb(0.10, 0.38, 0.72),
                perceptual_roughness: 0.02,
                metallic: 0.0,
                reflectance: 0.92,
                ..default()
            });
            let torch_emitter_mat = materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.78, 0.42),
                // Solari emissive radiance is absolute (cd/m^2): the Bevy solari
                // example pairs a 100k-lux sun with ~1M-radiance lamps. Scaled to
                // our 8k-lux sun that lands near 80k, which puts a warm ~1-2klux
                // pool at 1m - MC-torch strong at night, still visible by day.
                emissive: LinearRgba::rgb(85_000.0, 47_000.0, 14_000.0),
                perceptual_roughness: 0.9,
                opaque_render_method: bevy::material::OpaqueRendererMethod::Deferred,
                ..default()
            });
            let lava_emitter_mat = materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.42, 0.08),
                // Big emissive plane (0.92x0.92m), so lower per-area radiance
                // than the torch still throws strong cave light.
                emissive: LinearRgba::rgb(16_000.0, 5_500.0, 1_100.0),
                perceptual_roughness: 0.85,
                opaque_render_method: bevy::material::OpaqueRendererMethod::Deferred,
                ..default()
            });
            let torch_emitter_mesh = meshes.add(build_emitter_box_mesh(Vec3::new(0.14, 0.16, 0.14)));
            let lava_emitter_mesh = meshes.add(build_emitter_box_mesh(Vec3::new(0.92, 0.06, 0.92)));
            commands.insert_resource(RtMaterials {
                solari_deferred: solari_deferred.clone(),
                bvh_water_proxy: bvh_water_proxy.clone(),
                torch_emitter_mat: torch_emitter_mat.clone(),
                lava_emitter_mat: lava_emitter_mat.clone(),
                torch_emitter_mesh: torch_emitter_mesh.clone(),
                lava_emitter_mesh: lava_emitter_mesh.clone(),
                revision: assets.texture_layout_revision,
            });
            (
                solari_deferred,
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

/// Sky-fill intensity per lux of key-light illuminance. Tuned so shadowed
/// surfaces land at roughly 20–30% of sun-lit brightness instead of pure
/// black (Solari fills indirect light only from the environment map).
const SKY_ENV_INTENSITY_PER_LUX: f32 = 0.18;

/// Keeps a hemispherical sky-gradient `EnvironmentMapLight` on the Solari
/// camera. Solari GI rays that miss geometry sample this map — without it the
/// world has no sky ambient at all and shadowed block edges render tar-black.
/// The gradient follows `sky::sky_colors`, with a soft blue fill in the menu.
pub fn update_sky_environment_light(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    time: Res<Time>,
    day_time: Res<crate::DayTime>,
    session: Res<crate::GameSession>,
    lights: Query<&DirectionalLight>,
    solari_cameras: Query<Entity, (With<Camera3d>, With<SolariLighting>)>,
    env_cameras: Query<Entity, (With<Camera3d>, With<EnvironmentMapLight>)>,
    mut last_refresh: Local<Option<(f32, bool, f32)>>,
) {
    let in_menu = session.screen != crate::AppScreen::Playing;

    if !super::rt_active() {
        for cam in &env_cameras {
            commands.entity(cam).remove::<EnvironmentMapLight>();
        }
        *last_refresh = None;
        return;
    }

    let day_t = if in_menu { 1080.0 } else { day_time.0 };
    let sun_factor = crate::lighting::day_factor(day_t, crate::lighting::DAY_LENGTH_SECS);
    let now = time.elapsed_secs();
    let needs_refresh = match *last_refresh {
        Some((factor, menu, at)) => {
            menu != in_menu || (factor - sun_factor).abs() > 0.01 || (now - at) > 1.0
        }
        None => true,
    };
    if !needs_refresh {
        return;
    }
    *last_refresh = Some((sun_factor, in_menu, now));

    let (horizon, zenith) = crate::sky::sky_colors(sun_factor);
    let (horizon, zenith) = if in_menu {
        (
            Color::srgb(0.20, 0.28, 0.46),
            Color::srgb(0.10, 0.18, 0.42),
        )
    } else {
        (horizon, zenith)
    };
    let ground_lin = horizon.to_linear();
    let ground = Color::linear_rgb(
        ground_lin.red * 0.30,
        ground_lin.green * 0.30,
        ground_lin.blue * 0.34,
    );

    let key_illuminance = lights.iter().map(|l| l.illuminance).fold(0.0_f32, f32::max);
    let intensity = (key_illuminance * SKY_ENV_INTENSITY_PER_LUX).clamp(2.0, 4000.0);

    let env = EnvironmentMapLight::hemispherical_gradient(&mut images, zenith, horizon, ground)
        .with_intensity(intensity);
    for cam in &solari_cameras {
        commands.entity(cam).insert(env.clone());
    }
}
