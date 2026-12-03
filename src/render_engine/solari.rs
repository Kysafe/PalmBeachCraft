use crate::{
    settings::RenderEngineMode,
    shader_pack::VoxelMaterial,
    world::{
        build_emissive_block_mesh, Block, BlockTextureLayout, ChunkMesh, ChunkRtSourceMesh,
        ChunkWaterMesh, GENERATED_BLOCKS, GENERATED_BLOCK_START_ID,
    },
    ChunkRenderAssets,
};
use bevy::platform::collections::HashMap;
use bevy::{
    anti_alias::taa::TemporalAntiAliasing,
    light::EnvironmentMapLight,
    prelude::*,
    solari::prelude::{RaytracingMesh3d, SolariLighting},
};

#[derive(Resource, Clone)]
pub struct RtMaterials {
    pub solari_deferred: Handle<StandardMaterial>,
    pub bvh_water_proxy: Handle<StandardMaterial>,
    pub torch_emitter_mat: Handle<StandardMaterial>,
    pub lava_emitter_mat: Handle<StandardMaterial>,
    pub glow_mats: Vec<Handle<StandardMaterial>>,
    pub torch_emitter_mesh: Handle<Mesh>,
    pub lava_emitter_mesh: Handle<Mesh>,
    pub glow_meshes: HashMap<u16, Handle<Mesh>>,
    pub revision: u64,
}

// Keep the emitter entirely above the torch mesh (which ends at 10/16 block).
// A buried emitter is shadowed by the torch itself in the ray-traced scene.
const TORCH_RT_EMITTER_HEIGHT: f32 = 0.73;
const TORCH_RT_EMITTER_SIZE_Y: f32 = 0.16;
const HELD_RT_STRENGTH_MULTIPLIER: f32 = 4.0;
// Placed emitters are small area lights. More radiance increases their useful
// reach without changing the held light or adding an unshadowed ambient term.
const PLACED_TORCH_RT_STRENGTH_MULTIPLIER: f32 = 12.0;

#[derive(Component)]
pub struct TorchRtLight;

#[derive(Component)]
pub struct RtBvhProxy;

/// Invisible raster proxy, but a real emissive area light in Solari's TLAS.
#[derive(Component)]
pub(super) struct HeldRtEmitter;

pub(super) struct HeldRtAssets {
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
    profile: Option<(u8, [f32; 3])>,
}

/// Solari samples emissive meshes and directional lights, not Bevy PointLight.
/// Keep a small emissive mesh at the held light's world position for RT GI.
pub(super) fn sync_held_rt_light(
    mut commands: Commands,
    inventory: Res<crate::InventoryState>,
    held_light: Query<(&PointLight, &Transform), (With<crate::player::HeldTorchLight>, Without<HeldRtEmitter>)>,
    mut emitter: Query<(Entity, &mut Transform), (With<HeldRtEmitter>, Without<crate::player::HeldTorchLight>)>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut assets: Local<Option<HeldRtAssets>>,
) {
    let active = super::rt_active()
        && held_light.single().is_ok_and(|(light, _)| light.intensity > 0.0);
    let profile = inventory.inventory.selected_item()
        .and_then(|item| crate::lighting::held_light_profile(&item.id));
    let Some(profile) = profile.filter(|_| active) else {
        for (entity, _) in &mut emitter {
            commands.entity(entity).despawn();
        }
        return;
    };
    let Ok((_, held_transform)) = held_light.single() else { return; };
    let assets = assets.get_or_insert_with(|| HeldRtAssets {
        mesh: meshes.add(build_emitter_box_mesh(Vec3::splat(0.14))),
        material: materials.add(StandardMaterial::default()),
        profile: None,
    });
    if assets.profile != Some(profile) {
        let (level, color) = profile;
        let rgb = Color::srgb(color[0], color[1], color[2]).to_linear();
        let strength = 85_000.0 * HELD_RT_STRENGTH_MULTIPLIER * (f32::from(level) / 14.0).powi(2);
        if let Some(mut material) = materials.get_mut(&assets.material) {
            material.base_color = Color::WHITE;
            material.emissive = LinearRgba::rgb(rgb.red * strength, rgb.green * strength, rgb.blue * strength);
            material.perceptual_roughness = 0.9;
        }
        assets.profile = Some(profile);
    }
    if let Ok((_, mut transform)) = emitter.single_mut() {
        if transform.translation != held_transform.translation {
            transform.translation = held_transform.translation;
        }
    } else {
        commands.spawn((
            HeldRtEmitter,
            Mesh3d(assets.mesh.clone()),
            RaytracingMesh3d(assets.mesh.clone()),
            MeshMaterial3d(assets.material.clone()),
            Transform::from_translation(held_transform.translation),
            Visibility::Hidden,
        ));
    }
}

pub fn solari_lighting_for(
    mode: RenderEngineMode,
    quality: crate::settings::SolariQuality,
) -> SolariLighting {
    // Silniki: Future+ / Compatibility / Solari RT — Max preset to Pathtracing Overdrive (7 odbić, 12 próbek, 96k, 255m)
    // Overdrive jako preset Max (legacy Overdrive engine też tu wpada dla migracji)
    let use_overdrive = mode == RenderEngineMode::Overdrive
        || (mode == RenderEngineMode::Raytracing && quality.preset == 3)
        || (mode == RenderEngineMode::Pathtracing && quality.preset == 3);
    let use_pt_base = !use_overdrive && mode == RenderEngineMode::Pathtracing;
    let mut lighting = if use_overdrive {
        SolariLighting {
            reset: true,
            restir: true,
            confidence_weight_cap: 28.0,
            primary_di_samples: 12,
            secondary_di_samples: 8,
            max_bounces: 7,
            world_cache_max_temporal_samples: 96.0,
            world_cache_direct_light_sample_count: 64,
            world_cache_max_gi_ray_distance: 144.0,
            world_cache_cell_updates_soft_target: 96_000,
            ..default()
        }
    } else if use_pt_base {
        SolariLighting {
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
        }
    } else {
        SolariLighting {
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
        }
    };
    // Overdrive pozwala 12 próbek i 7 odbić żeby przebić Cyberpunka — cap wyżej
    let cap_samples = if use_overdrive { 16 } else { 8 };
    let cap_bounces = if use_overdrive { 7 } else { 5 };
    if quality.primary > 0 { lighting.primary_di_samples = u32::from(quality.primary.min(cap_samples)); }
    if quality.secondary > 0 { lighting.secondary_di_samples = u32::from(quality.secondary.min(cap_samples)); }
    if quality.bounces > 0 { lighting.max_bounces = u32::from(quality.bounces.min(cap_bounces)); }
    match quality.restir {
        1 => lighting.restir = true,
        2 => lighting.restir = false,
        _ => {}
    }
    match quality.world_cache {
        1 => {
            lighting.confidence_weight_cap = 4.0;
            lighting.world_cache_max_temporal_samples = 16.0;
            lighting.world_cache_direct_light_sample_count = 12;
            lighting.world_cache_cell_updates_soft_target = 12_000;
        }
        2 => {
            lighting.confidence_weight_cap = 8.0;
            lighting.world_cache_max_temporal_samples = 32.0;
            lighting.world_cache_direct_light_sample_count = 24;
            lighting.world_cache_cell_updates_soft_target = 24_000;
        }
        3 => {
            lighting.confidence_weight_cap = 16.0;
            lighting.world_cache_max_temporal_samples = 48.0;
            lighting.world_cache_direct_light_sample_count = 32;
            lighting.world_cache_cell_updates_soft_target = 48_000;
        }
        4 => {
            lighting.confidence_weight_cap = 24.0;
            lighting.world_cache_max_temporal_samples = 64.0;
            lighting.world_cache_direct_light_sample_count = 48;
            lighting.world_cache_cell_updates_soft_target = 64_000;
        }
        5 => {
            // Overdrive world cache 5 = 96k + 96 temporal — przebija Cyberpunka w odbiciach/kaustyce
            lighting.confidence_weight_cap = 32.0;
            lighting.world_cache_max_temporal_samples = 96.0;
            lighting.world_cache_direct_light_sample_count = 64;
            lighting.world_cache_cell_updates_soft_target = 96_000;
        }
        _ => {}
    }
    if quality.gi_distance > 0 {
        let max_dist = if use_overdrive { 255 } else { 192 }; // 256m → u8::MAX 255 (Overdrive)
        lighting.world_cache_max_gi_ray_distance = f32::from(quality.gi_distance.clamp(24, max_dist));
    }
    if !quality.rt_shadows {
        lighting.primary_di_samples = 0;
    }
    match quality.denoiser {
        1 => {
            lighting.restir = true;
            lighting.confidence_weight_cap = lighting.confidence_weight_cap.max(12.0);
            lighting.world_cache_max_temporal_samples = lighting.world_cache_max_temporal_samples.max(32.0);
        }
        2 => {
            lighting.restir = true;
            lighting.confidence_weight_cap = lighting.confidence_weight_cap.max(24.0);
            lighting.world_cache_max_temporal_samples = lighting.world_cache_max_temporal_samples.max(64.0);
        }
        3 => {
            lighting.confidence_weight_cap = 1.0;
            lighting.world_cache_max_temporal_samples = 1.0;
        }
        _ => {}
    }
    lighting
}

fn build_rt_standard_material(source: &VoxelMaterial) -> StandardMaterial {
    let mut material = source.base.clone();
    material.opaque_render_method = bevy::material::OpaqueRendererMethod::Deferred;
    material.normal_map_texture = source.extension.normal_height_atlas.clone();
    if let Some(orm) = source.extension.orm_atlas.clone() {
        // ORM texture = (roughness, metalness) channels. Keep the painted
        // roughness; metalness is scaled to 0.7 so iron & co. keep their
        // polished metallic look (ORM B = 1 on solid metals, 0 on terrain)
        // while keeping 30% diffuse so shadowed metal never goes pitch black.
        material.metallic_roughness_texture = Some(orm);
        material.perceptual_roughness = 1.0;
        material.metallic = 0.7;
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

/// Emissive stand-ins for luminous blocks in Solari modes (the raster
/// `light_uvs` lightmap is invisible to `StandardMaterial`): linear glow
/// color plus the vanilla light level, which drives the emitted radiance.
#[derive(Clone, Copy)]
struct GlowStyle {
    color: [f32; 3],
    level: u8,
}

const GLOW_STYLES: &[GlowStyle] = &[
    // Warm: glowstone, jack o'lantern, lanterns, campfires, froglights, end rods.
    GlowStyle {
        color: [1.00, 0.72, 0.34],
        level: 15,
    },
    // Hot: shroomlight.
    GlowStyle {
        color: [1.00, 0.42, 0.12],
        level: 15,
    },
    // Magma: faint smolder.
    GlowStyle {
        color: [1.00, 0.36, 0.08],
        level: 3,
    },
    // Aqua: sea lanterns, verdant froglights, beacons.
    GlowStyle {
        color: [0.45, 0.92, 0.82],
        level: 15,
    },
    // Pearlescent froglight.
    GlowStyle {
        color: [0.88, 0.55, 0.94],
        level: 15,
    },
    // Soul fire: blue.
    GlowStyle {
        color: [0.22, 0.55, 1.00],
        level: 10,
    },
    // Crying obsidian: violet.
    GlowStyle {
        color: [0.45, 0.20, 1.00],
        level: 10,
    },
    // Glow lichen: faint green.
    GlowStyle {
        color: [0.55, 0.85, 0.28],
        level: 7,
    },
];

fn glow_style(b: crate::world::Block) -> Option<usize> {
    let id = b.generated_info()?.item_id;
    Some(match id {
        "glowstone" | "jack_o_lantern" | "lantern" | "campfire" | "end_rod" => 0,
        "shroomlight" => 1,
        "magma_block" => 2,
        "sea_lantern" | "beacon" => 3,
        "soul_lantern" | "soul_campfire" => 5,
        "crying_obsidian" => 6,
        "glow_lichen" => 7,
        id if id.ends_with("_lantern") => 0,
        id if id.ends_with("_froglight") => match id {
            "verdant_froglight" => 3,
            "pearlescent_froglight" => 4,
            _ => 0,
        },
        _ => return None,
    })
}

fn glow_material(style: &GlowStyle, source: &VoxelMaterial) -> StandardMaterial {
    // Absolute radiance calibrated like the torch emitter: a level-15 full
    // block lands near 2.6k cd/m^2 per face (~2-3klux at 1m), scaled by
    // light level so magma/lichen stay subtle.
    let s = 2600.0 * (f32::from(style.level) / 15.0).powf(1.5);
    let [r, g, b] = style.color;
    let texture = source.base.base_color_texture.clone();
    let mut material = source.base.clone();
    material.base_color = Color::WHITE;
    material.emissive_texture = texture;
    material.emissive = LinearRgba::rgb(r * s, g * s, b * s);
    material.perceptual_roughness = 0.9;
    material.opaque_render_method = bevy::material::OpaqueRendererMethod::Deferred;
    material
}

fn build_glow_meshes(
    texture_layout: &BlockTextureLayout,
    meshes: &mut Assets<Mesh>,
) -> HashMap<u16, Handle<Mesh>> {
    GENERATED_BLOCKS
        .iter()
        .enumerate()
        .filter_map(|(index, info)| {
            let block = Block(GENERATED_BLOCK_START_ID + index as u16);
            glow_style(block)?;
            let size = if info.decoration { 0.42 } else { 1.002 };
            Some((
                block.0,
                meshes.add(build_emissive_block_mesh(block, size, texture_layout)),
            ))
        })
        .collect()
}

fn build_rt_materials(
    source: &VoxelMaterial,
    texture_layout: &BlockTextureLayout,
    materials: &mut Assets<StandardMaterial>,
    meshes: &mut Assets<Mesh>,
) -> RtMaterials {
    RtMaterials {
        solari_deferred: materials.add(build_rt_standard_material(source)),
        bvh_water_proxy: materials.add(StandardMaterial {
            // Woda w TLAS: ciemna, gładka, z fizycznym F0 ~0.02 i transmisją.
            // Solari shadinguje to jako powierzchnię BRDF; zbyt jasne base_color
            // dawało wcześniej "mleczne" odbicia zamiast tafli.
            base_color: Color::srgb(0.035, 0.16, 0.26),
            perceptual_roughness: 0.035,
            metallic: 0.0,
            reflectance: 0.5,
            specular_transmission: 0.90,
            diffuse_transmission: 0.15,
            attenuation_color: Color::srgb(0.45, 0.80, 0.95),
            attenuation_distance: 3.0,
            ior: 1.333,
            ..default()
        }),
        torch_emitter_mat: materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.78, 0.42),
            // Increase emitted radiance, keeping the warm color and physical
            // distance falloff. The separate emitter is above the torch mesh.
            emissive: LinearRgba::rgb(
                85_000.0 * PLACED_TORCH_RT_STRENGTH_MULTIPLIER,
                47_000.0 * PLACED_TORCH_RT_STRENGTH_MULTIPLIER,
                14_000.0 * PLACED_TORCH_RT_STRENGTH_MULTIPLIER,
            ),
            perceptual_roughness: 0.9,
            opaque_render_method: bevy::material::OpaqueRendererMethod::Deferred,
            ..default()
        }),
        lava_emitter_mat: materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.42, 0.08),
            // Big emissive plane (0.92x0.92m), so lower per-area radiance
            // than the torch still throws strong cave light.
            emissive: LinearRgba::rgb(16_000.0, 5_500.0, 1_100.0),
            perceptual_roughness: 0.85,
            opaque_render_method: bevy::material::OpaqueRendererMethod::Deferred,
            ..default()
        }),
        glow_mats: GLOW_STYLES
            .iter()
            .map(|s| materials.add(glow_material(s, source)))
            .collect(),
        torch_emitter_mesh: meshes.add(build_emitter_box_mesh(Vec3::new(0.14, TORCH_RT_EMITTER_SIZE_Y, 0.14))),
        lava_emitter_mesh: meshes.add(build_emitter_box_mesh(Vec3::new(0.92, 0.06, 0.92))),
        glow_meshes: build_glow_meshes(texture_layout, meshes),
        revision: 0,
    }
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

    let rt_mats = match cached.as_deref_mut() {
        Some(rt_mats) if rt_mats.revision == assets.texture_layout_revision => rt_mats.clone(),
        Some(rt_mats) => {
            if let Some(mut m) = materials.get_mut(&rt_mats.solari_deferred) {
                *m = build_rt_standard_material(source);
            }
            for (style, handle) in GLOW_STYLES.iter().zip(&rt_mats.glow_mats) {
                if let Some(mut material) = materials.get_mut(handle) {
                    *material = glow_material(style, source);
                }
            }
            rt_mats.glow_meshes =
                build_glow_meshes(assets.texture_layout.as_ref(), &mut meshes);
            rt_mats.revision = assets.texture_layout_revision;
            rt_mats.clone()
        }
        None => {
            let mut built = build_rt_materials(
                source,
                assets.texture_layout.as_ref(),
                &mut materials,
                &mut meshes,
            );
            built.revision = assets.texture_layout_revision;
            commands.insert_resource(built.clone());
            built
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
                    MeshMaterial3d(rt_mats.solari_deferred.clone()),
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
                                    Mesh3d(rt_mats.torch_emitter_mesh.clone()),
                                    RaytracingMesh3d(rt_mats.torch_emitter_mesh.clone()),
                                    MeshMaterial3d(rt_mats.torch_emitter_mat.clone()),
                                    Transform::from_xyz(
                                        x as f32 + 0.5,
                                        y as f32 + TORCH_RT_EMITTER_HEIGHT,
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
                                    Mesh3d(rt_mats.lava_emitter_mesh.clone()),
                                    RaytracingMesh3d(rt_mats.lava_emitter_mesh.clone()),
                                    MeshMaterial3d(rt_mats.lava_emitter_mat.clone()),
                                    Transform::from_xyz(
                                        x as f32 + 0.5,
                                        y as f32 + 0.90,
                                        z as f32 + 0.5,
                                    ),
                                    ChildOf(entity),
                                    TorchRtLight,
                                ));
                                count += 1;
                            } else if let Some(style) = glow_style(block) {
                                // Other luminous blocks (glowstone, sea lanterns,
                                // froglights, ...): an emissive atlas-mapped mesh
                                // preserves each block's normal face textures.
                                let mesh = rt_mats
                                    .glow_meshes
                                    .get(&block.0)
                                    .expect("glowing generated blocks have a prepared mesh")
                                    .clone();
                                commands.spawn((
                                    Mesh3d(mesh.clone()),
                                    RaytracingMesh3d(mesh),
                                    MeshMaterial3d(rt_mats.glow_mats[style].clone()),
                                    Transform::from_xyz(
                                        x as f32 + 0.5,
                                        y as f32 + 0.5,
                                        z as f32 + 0.5,
                                    ),
                                    ChildOf(entity),
                                    TorchRtLight,
                                ));
                                count += 1;
                            }
                            if count >= 64 {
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
                MeshMaterial3d(rt_mats.bvh_water_proxy.clone()),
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
    mut last_mode: Local<Option<RenderEngineMode>>,
    mut cameras: Query<(
        &Transform,
        &mut SolariLighting,
        Option<&mut TemporalAntiAliasing>,
    )>,
) {
    let world = session.active_world.as_ref().map(|w| w.id.clone());
    let changed = *last_world != world;
    let mode = super::active_mode();
    let mode_changed = last_mode.is_some_and(|previous| previous != mode);
    *last_mode = Some(mode);
    for (transform, mut solari, taa) in &mut cameras {
        let jumped =
            last_position.is_some_and(|p| p.distance_squared(transform.translation) > 64.0);
        if changed || jumped || mode_changed {
            solari.reset = true;
            if let Some(mut taa) = taa {
                taa.reset = true;
            }
        }
        *last_position = Some(transform.translation);
    }
    *last_world = world;
}

/// Solari samples the environment on ray misses, so this controls actual
/// indirect sky light rather than applying a screen-space brightness lift.
const SKY_ENV_INTENSITY_PER_LUX: f32 = 0.85;

fn sky_environment_intensity(key_lux: f32, sun_factor: f32, storm: f32, lightning: f32, ambient: f32) -> f32 {
    // The directional light is already dimmed by the weather system. Avoid
    // applying a second heavy storm penalty to GI, but retain overcast contrast.
    let day = sun_factor.clamp(0.0, 1.0);
    // A modest daytime-only lift keeps tree shade readable without making
    // moonlit nights or enclosed spaces artificially bright.
    let sky_fill = (key_lux.max(0.0) * (SKY_ENV_INTENSITY_PER_LUX + day * 0.15)
        + day * 300.0)
        * (1.0 - storm.clamp(0.0, 1.0) * 0.35);
    (sky_fill * ambient.clamp(0.0, 2.0) + lightning.clamp(0.0, 1.0) * 1800.0)
        .clamp(0.0, 11000.0)
}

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
    weather: Res<crate::weather::WeatherState>,
    settings: Res<crate::RuntimeSettings>,
    lights: Query<&DirectionalLight>,
    solari_cameras: Query<Entity, (With<Camera3d>, With<SolariLighting>)>,
    env_cameras: Query<Entity, (With<Camera3d>, With<EnvironmentMapLight>)>,
    mut last_refresh: Local<Option<(f32, bool, f32, f32, f32, f32)>>,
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
    let storm = if in_menu {
        0.0
    } else {
        weather.intensity.clamp(0.0, 1.0)
            * f32::from(settings.0.storm_darkening.min(100)) / 100.0
    };
    let lightning = if in_menu { 0.0 } else { weather.lightning() };
    let ambient = if settings.0.ambient_light.is_finite() {
        settings.0.ambient_light.clamp(0.0, 2.0)
    } else {
        1.0
    };
    let now = time.elapsed_secs();
    let needs_refresh = match *last_refresh {
        Some((factor, menu, at, old_storm, old_lightning, old_ambient)) => {
            menu != in_menu
                || (factor - sun_factor).abs() > 0.01
                || (storm - old_storm).abs() > 0.02
                || (lightning - old_lightning).abs() > 0.02
                || (ambient - old_ambient).abs() > 0.01
                || (now - at) > 1.0
        }
        None => true,
    };
    if !needs_refresh {
        return;
    }
    *last_refresh = Some((sun_factor, in_menu, now, storm, lightning, ambient));

    let (horizon, zenith) = crate::sky::sky_colors(sun_factor);
    let (horizon, zenith) = if in_menu {
        (Color::srgb(0.20, 0.28, 0.46), Color::srgb(0.10, 0.18, 0.42))
    } else {
        (horizon, zenith)
    };
    let h_lin = horizon.to_linear();
    let z_lin = zenith.to_linear();
    // Burza przyciemnia mapę otoczenia, z której Solari zbiera GI.
    let mut h = Vec3::new(h_lin.red, h_lin.green, h_lin.blue)
        .lerp(Vec3::new(0.105, 0.125, 0.16), storm * 0.72);
    let mut z = Vec3::new(z_lin.red, z_lin.green, z_lin.blue)
        .lerp(Vec3::new(0.075, 0.09, 0.12), storm * 0.80);
    h += Vec3::new(0.35, 0.40, 0.55) * lightning;
    z += Vec3::new(0.25, 0.30, 0.50) * lightning;
    let horizon = Color::linear_rgb(h.x, h.y, h.z);
    let zenith = Color::linear_rgb(z.x, z.y, z.z);
    // The lower hemisphere represents soft ground bounce, not an unoccluded
    // ambient term: Solari still traces visibility before reaching this map.
    let ground = Color::linear_rgb(h.x * 0.42, h.y * 0.42, h.z * 0.46);

    let key_illuminance = lights.iter().map(|l| l.illuminance).fold(0.0_f32, f32::max);
    let intensity = sky_environment_intensity(key_illuminance, sun_factor, storm, lightning, ambient);

    let env = EnvironmentMapLight::hemispherical_gradient(&mut images, zenith, horizon, ground)
        .with_intensity(intensity);
    for cam in &solari_cameras {
        commands.entity(cam).insert(env.clone());
    }
}

#[cfg(test)]
#[test]
fn torch_rt_emitter_is_above_torch_geometry() {
    assert!(TORCH_RT_EMITTER_HEIGHT - TORCH_RT_EMITTER_SIZE_Y * 0.5 > 10.0 / 16.0);
    assert!(TORCH_RT_EMITTER_HEIGHT + TORCH_RT_EMITTER_SIZE_Y * 0.5 < 1.0);
    assert!(PLACED_TORCH_RT_STRENGTH_MULTIPLIER > HELD_RT_STRENGTH_MULTIPLIER);
}

#[cfg(test)]
mod sky_fill_tests {
    use super::{sky_environment_intensity, SKY_ENV_INTENSITY_PER_LUX};

    #[test]
    fn sky_fill_is_brighter_by_day_but_preserves_weather_and_night() {
        let clear = sky_environment_intensity(8000.0, 1.0, 0.0, 0.0, 1.0);
        let storm = sky_environment_intensity(8000.0 * (1.0 - 0.85 * 0.78), 1.0, 0.85, 0.0, 1.0);
        let night = sky_environment_intensity(95.0, 0.0, 0.0, 0.0, 1.0);
        assert!(clear > 8000.0);
        assert!((night - 95.0 * SKY_ENV_INTENSITY_PER_LUX).abs() < 0.001);
        assert!(clear < 11000.0);
        assert!(storm < clear * 0.6);
        assert!(night < clear * 0.05);
        assert_eq!(sky_environment_intensity(8000.0, 1.0, 0.0, 0.0, 0.0), 0.0);
        assert!(sky_environment_intensity(8000.0, 1.0, 0.0, 1.0, 1.0) > clear);
    }
}
