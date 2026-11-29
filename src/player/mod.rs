use bevy::{input::mouse::MouseMotion, prelude::*, window::{CursorOptions, PrimaryWindow}};
use std::f32::consts::FRAC_PI_2;

#[derive(Component)]
pub struct Player {
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub health: f32,
    pub hunger: f32,
    pub on_ground: bool,
    pub mining: f32,
    pub selected_slot: u8,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            health: 20.0,
            hunger: 20.0,
            on_ground: false,
            mining: 0.0,
            selected_slot: 0,
        }
    }
}

#[derive(Component, Default)]
pub struct PlayerInput {
    pub crouching: bool,
}

pub fn mouse_look(
    mut query: Query<(&mut Transform, &mut Player)>,
    mut mouse_motion: MessageReader<MouseMotion>,
    keys: Res<ButtonInput<KeyCode>>,
    menu: Res<crate::MenuState>,
    inventory_ui: Res<crate::InventoryState>,
    session: Res<crate::GameSession>,
) {
    let Ok((mut transform, mut player)) = query.single_mut() else {
        return;
    };
    if session.screen != crate::AppScreen::Playing
        || keys.just_pressed(KeyCode::Escape)
        || menu.open
        || inventory_ui.open
    {
        return;
    }

    let delta: Vec2 = mouse_motion.read().map(|event| event.delta).sum();
    player.yaw -= delta.x * 0.0025;
    player.pitch = (player.pitch - delta.y * 0.0025)
        .clamp(-FRAC_PI_2 + 0.01, FRAC_PI_2 - 0.01);
    transform.rotation = Quat::from_euler(EulerRot::YXZ, player.yaw, player.pitch, 0.0);
}

pub fn move_player(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    world: Res<crate::WorldState>,
    settings: Res<crate::RuntimeSettings>,
    menu: Res<crate::MenuState>,
    inventory_ui: Res<crate::InventoryState>,
    session: Res<crate::GameSession>,
    mut query: Query<(&mut Transform, &mut Player, &mut PlayerInput)>,
) {
    let Ok((mut transform, mut player, mut input)) = query.single_mut() else {
        return;
    };
    if session.screen != crate::AppScreen::Playing || menu.open || inventory_ui.open {
        return;
    }

    let dt = time.delta_secs().min(0.05);
    let mut direction = Vec3::ZERO;
    let forward = Vec3::new(-player.yaw.sin(), 0.0, -player.yaw.cos());
    let right = Vec3::new(player.yaw.cos(), 0.0, -player.yaw.sin());
    if keys.pressed(KeyCode::KeyW) { direction += forward; }
    if keys.pressed(KeyCode::KeyS) { direction -= forward; }
    if keys.pressed(KeyCode::KeyD) { direction += right; }
    if keys.pressed(KeyCode::KeyA) { direction -= right; }

    input.crouching = keys.pressed(KeyCode::ShiftLeft);
    let speed = if keys.pressed(KeyCode::ControlLeft) {
        8.0
    } else if input.crouching {
        2.0
    } else {
        5.0
    };
    if direction.length_squared() > 0.0 {
        direction = direction.normalize();
    }
    player.velocity.x = direction.x * speed;
    player.velocity.z = direction.z * speed;

    if settings.0.creative {
        let fly_speed = if keys.pressed(KeyCode::ControlLeft) {
            32.0
        } else {
            15.0
        };
        player.velocity.x = direction.x * fly_speed;
        player.velocity.z = direction.z * fly_speed;
        let vertical = (keys.pressed(KeyCode::Space) as i8 - keys.pressed(KeyCode::ShiftLeft) as i8) as f32;
        player.velocity.y = vertical * fly_speed;
        player.on_ground = false;
        transform.translation += player.velocity * dt;
        return;
    }

    let submerged = [0.0, 0.8, 1.6].into_iter().any(|drop| {
        let cell = (transform.translation - Vec3::Y * drop).floor().as_ivec3();
        world.0.block_at_world(cell.x, cell.y, cell.z) == crate::world::Block::WATER
    });
    if submerged {
        if keys.pressed(KeyCode::Space) {
            player.velocity.y = 3.5;
        } else if keys.pressed(KeyCode::ShiftLeft) {
            player.velocity.y = -3.0;
        } else {
            player.velocity.y = (player.velocity.y + 10.0 * dt).clamp(-2.0, 2.0) * 0.94;
        }
        player.velocity.x *= 0.72;
        player.velocity.z *= 0.72;
        player.on_ground = false;
    } else {
        if keys.just_pressed(KeyCode::Space) && player.on_ground {
            player.velocity.y = 8.2;
            player.on_ground = false;
        }
        player.velocity.y -= 24.0 * dt;
    }

    // Transform is the camera/eye position. The collision body is 1.8 blocks tall.
    let body_center = transform.translation - Vec3::Y * 0.9;
    let falling = player.velocity.y < 0.0;
    let (resolved_center, resolved_velocity) = crate::physics::resolve_aabb(
        body_center,
        player.velocity,
        Vec3::new(0.3, 0.9, 0.3),
        dt,
        |cell| world.0.block_at_world(cell.x, cell.y, cell.z).solid(),
    );
    player.on_ground = falling && resolved_velocity.y == 0.0;
    player.velocity = resolved_velocity;
    transform.translation = resolved_center + Vec3::Y * 0.9;
}

#[derive(Resource, Default)]
pub struct MiningState {
    pub target: Option<IVec3>,
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct ChunkMeshQueries<'w, 's> {
    opaque: Query<'w, 's, (Entity, &'static crate::world::ChunkMesh)>,
    water: Query<'w, 's, (Entity, &'static crate::world::ChunkWaterMesh)>,
}

/// Groups several mutable game-state resources into a single SystemParam so that
/// `block_interaction` stays within Bevy's 16-parameter system limit.
#[derive(bevy::ecs::system::SystemParam)]
pub struct BlockCtx<'w> {
    pub menu: Res<'w, crate::MenuState>,
    pub session: Res<'w, crate::GameSession>,
    pub inventory_ui: ResMut<'w, crate::InventoryState>,
    pub audio: ResMut<'w, crate::audio::AudioState>,
    pub mining_state: ResMut<'w, MiningState>,
}

pub fn block_interaction(
    time: Res<Time>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut world: ResMut<crate::WorldState>,
    render_assets: Res<crate::ChunkRenderAssets>,
    settings: Res<crate::RuntimeSettings>,
    mut ctx: BlockCtx,
    mut gizmos: Gizmos,
    mut player_query: Query<(&Transform, &mut Player)>,
    chunk_queries: ChunkMeshQueries,
    mut windows: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    let Ok((transform, mut player)) = player_query.single_mut() else {
        return;
    };
    if ctx.session.screen != crate::AppScreen::Playing || ctx.menu.open || ctx.inventory_ui.open {
        player.mining = 0.0;
        ctx.mining_state.target = None;
        return;
    }

    let origin = transform.translation;
    let dir = transform.forward().as_vec3();
    let hit = crate::physics::voxel_raycast(origin, dir, 5.5, |cell| {
        world.0.block_at_world(cell.x, cell.y, cell.z)
    });

    let Some(hit) = hit else {
        player.mining = 0.0;
        ctx.mining_state.target = None;
        return;
    };

    // Draw target block wireframe
    let center = hit.block.as_vec3() + Vec3::splat(0.5);
    let half = Vec3::splat(0.5025);
    let corners = [
        center + Vec3::new(-half.x, -half.y, -half.z),
        center + Vec3::new( half.x, -half.y, -half.z),
        center + Vec3::new( half.x,  half.y, -half.z),
        center + Vec3::new(-half.x,  half.y, -half.z),
        center + Vec3::new(-half.x, -half.y,  half.z),
        center + Vec3::new( half.x, -half.y,  half.z),
        center + Vec3::new( half.x,  half.y,  half.z),
        center + Vec3::new(-half.x,  half.y,  half.z),
    ];
    let edges = [
        (0, 1), (1, 2), (2, 3), (3, 0),
        (4, 5), (5, 6), (6, 7), (7, 4),
        (0, 4), (1, 5), (2, 6), (3, 7),
    ];
    for (a, b) in edges {
        gizmos.line(corners[a], corners[b], Color::srgba(0.08, 0.08, 0.08, 0.9));
    }

    let target_block = world.0.block_at_world(hit.block.x, hit.block.y, hit.block.z);

    // Mining (Left Click)
    if mouse.pressed(MouseButton::Left) && target_block.targetable() {
        let should_break = if settings.0.creative {
            mouse.just_pressed(MouseButton::Left)
        } else {
            if ctx.mining_state.target != Some(hit.block) {
                ctx.mining_state.target = Some(hit.block);
                player.mining = 0.0;
            }
            let tool_mult = match ctx.inventory_ui
                .inventory
                .selected_item()
                .map(|s| s.id.as_str())
            {
                Some("stone_pickaxe") if target_block.is_stone_like() => 4.0,
                Some("wooden_pickaxe") if target_block.is_stone_like() => 2.5,
                Some("wooden_axe") if target_block.is_wood_like() => 2.5,
                Some("wooden_shovel") if target_block.is_dirt_like() => 2.5,
                _ => 1.0,
            };
            let dt = time.delta_secs().min(0.05);
            player.mining += dt * tool_mult / target_block.hardness().max(0.1);
            player.mining >= 1.0
        };

        if should_break {
            if world
                .0
                .set_block_world(hit.block.x, hit.block.y, hit.block.z, crate::world::Block::AIR)
            {
                if !settings.0.creative {
                    if let Some(drop) = target_block.drop_item() {
                        ctx.inventory_ui.inventory.insert(drop, 1);
                    }
                }
                rebuild_chunks_around(
                    hit.block,
                    &world.0,
                    &render_assets,
                    &mut meshes,
                    &mut commands,
                    &chunk_queries.opaque,
                    &chunk_queries.water,
                );
                ctx.audio.play(crate::audio::Cue::Break);
            }
            player.mining = 0.0;
            ctx.mining_state.target = None;
        }
    } else {
        player.mining = 0.0;
        ctx.mining_state.target = None;
    }

    // Placing / Interacting (Right Click)
    if mouse.just_pressed(MouseButton::Right) {
        if target_block == crate::world::Block::CRAFTING_TABLE && !keys.pressed(KeyCode::ShiftLeft) {
            ctx.inventory_ui.open = true;
            if let Ok(mut window) = windows.single_mut() {
                window.visible = true;
                window.grab_mode = bevy::window::CursorGrabMode::None;
            }
            return;
        }

        let place_pos = hit.previous;
        if place_pos.y >= 0 && place_pos.y < crate::world::H as i32 {
            let existing = world.0.block_at_world(place_pos.x, place_pos.y, place_pos.z);
            if !existing.targetable() {
                if let Some(item_id) = ctx.inventory_ui
                    .inventory
                    .selected_item()
                    .map(|s| s.id.clone())
                {
                    if let Some(place_block) = crate::world::Block::from_item_id(&item_id) {
                        let intersects_player = place_block.solid()
                            && block_intersects_player(place_pos, transform.translation);
                        if !intersects_player
                            && world
                                .0
                                .set_block_world(place_pos.x, place_pos.y, place_pos.z, place_block)
                        {
                            if !settings.0.creative {
                                ctx.inventory_ui.inventory.take_one_selected();
                            }
                            rebuild_chunks_around(
                                place_pos,
                                &world.0,
                                &render_assets,
                                &mut meshes,
                                &mut commands,
                                &chunk_queries.opaque,
                                &chunk_queries.water,
                            );
                            ctx.audio.play(crate::audio::Cue::Place);
                        }
                    }
                }
            }
        }
    }
}

fn block_intersects_player(block_pos: IVec3, eye_pos: Vec3) -> bool {
    let body_center = eye_pos - Vec3::Y * 0.9;
    let half = Vec3::new(0.3, 0.9, 0.3);
    let p_min = body_center - half;
    let p_max = body_center + half;
    let b_min = block_pos.as_vec3();
    let b_max = b_min + Vec3::ONE;
    p_min.x < b_max.x
        && p_max.x > b_min.x
        && p_min.y < b_max.y
        && p_max.y > b_min.y
        && p_min.z < b_max.z
        && p_max.z > b_min.z
}

fn rebuild_chunks_around(
    pos: IVec3,
    world: &crate::world::VoxelWorld,
    render_assets: &crate::ChunkRenderAssets,
    meshes: &mut Assets<Mesh>,
    commands: &mut Commands,
    chunk_entities: &Query<(Entity, &crate::world::ChunkMesh)>,
    water_entities: &Query<(Entity, &crate::world::ChunkWaterMesh)>,
) {
    let cx = pos.x.div_euclid(crate::world::W as i32);
    let cz = pos.z.div_euclid(crate::world::D as i32);
    let lx = pos.x.rem_euclid(crate::world::W as i32);
    let lz = pos.z.rem_euclid(crate::world::D as i32);

    let mut to_rebuild = vec![(cx, cz)];
    if lx == 0 {
        to_rebuild.push((cx - 1, cz));
    } else if lx == crate::world::W as i32 - 1 {
        to_rebuild.push((cx + 1, cz));
    }
    if lz == 0 {
        to_rebuild.push((cx, cz - 1));
    } else if lz == crate::world::D as i32 - 1 {
        to_rebuild.push((cx, cz + 1));
    }

    for (rcx, rcz) in to_rebuild {
        let Some(data) = world.loaded.get(&(rcx, rcz)) else {
            continue;
        };
        let built = crate::world::build_chunk_mesh(data, world, render_assets.tile_size);
        let existing_opaque = chunk_entities
            .iter()
            .find(|(_, c)| c.cx == rcx && c.cz == rcz)
            .map(|(entity, _)| entity);
        if built.opaque.is_empty() {
            if let Some(entity) = existing_opaque { commands.entity(entity).despawn(); }
        } else {
            let mesh_handle = meshes.add(built.opaque.to_opaque_mesh());
            if let Some(entity) = existing_opaque {
                commands.entity(entity).insert(Mesh3d(mesh_handle));
            } else {
                commands.spawn((
                    Mesh3d(mesh_handle), MeshMaterial3d(render_assets.material.clone()),
                    Transform::from_xyz(rcx as f32 * 16.0, 0.0, rcz as f32 * 16.0),
                    crate::world::ChunkMesh { cx: rcx, cz: rcz },
                ));
            }
        }

        let existing_water = water_entities
            .iter()
            .find(|(_, c)| c.cx == rcx && c.cz == rcz)
            .map(|(e, _)| e);
        if built.water.is_empty() {
            if let Some(e) = existing_water {
                commands.entity(e).despawn();
            }
        } else {
            let water_handle = meshes.add(built.water.to_bevy_mesh());
            if let Some(e) = existing_water {
                commands.entity(e).insert(Mesh3d(water_handle));
            } else {
                commands.spawn((
                    Mesh3d(water_handle),
                    MeshMaterial3d(render_assets.water_material.clone()),
                    Transform::from_xyz(rcx as f32 * 16.0, 0.0, rcz as f32 * 16.0),
                    crate::world::ChunkWaterMesh { cx: rcx, cz: rcz },
                ));
            }
        }
    }
}
