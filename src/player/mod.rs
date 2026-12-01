use bevy::{
    input::mouse::{MouseMotion, MouseWheel},
    light::NotShadowCaster,
    prelude::*,
    window::{CursorOptions, PrimaryWindow},
};
use std::f32::consts::FRAC_PI_2;

#[derive(Component)]
pub struct Player {
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub health: f32,
    pub hunger: f32,
    pub xp_level: u32,
    pub xp_progress: f32,
    pub on_ground: bool,
    pub mining: f32,
    pub selected_slot: u8,
    pub step_dist: f32,
    pub was_in_water: bool,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            health: 20.0,
            hunger: 20.0,
            xp_level: 0,
            xp_progress: 0.0,
            on_ground: false,
            mining: 0.0,
            selected_slot: 0,
            step_dist: 0.0,
            was_in_water: false,
        }
    }
}

impl Player {
    pub fn award_xp(&mut self, amount: f32) {
        if amount <= 0.0 {
            return;
        }
        let xp_to_next = (7 + self.xp_level * 3).max(7) as f32;
        self.xp_progress += amount / xp_to_next;
        while self.xp_progress >= 1.0 {
            self.xp_progress -= 1.0;
            self.xp_level = self.xp_level.saturating_add(1);
        }
    }
}

#[derive(Component, Default)]
pub struct PlayerInput {
    pub crouching: bool,
}

#[derive(Component)]
pub struct PhotoModeAvatar;

pub fn mouse_look(
    mut query: Query<(&mut Transform, &mut Player)>,
    mut mouse_motion: MessageReader<MouseMotion>,
    keys: Res<ButtonInput<KeyCode>>,
    menu: Res<crate::MenuState>,
    inventory_ui: Res<crate::InventoryState>,
    item_debug: Res<crate::item_debug::ItemDebugState>,
    session: Res<crate::GameSession>,
) {
    let Ok((mut transform, mut player)) = query.single_mut() else {
        return;
    };
    if session.photo_mode_active {
        mouse_motion.clear();
        return;
    }
    if session.screen != crate::AppScreen::Playing
        || keys.just_pressed(KeyCode::Escape)
        || menu.open
        || inventory_ui.open
        || crate::item_debug::is_open(&item_debug)
    {
        return;
    }

    let delta: Vec2 = mouse_motion.read().map(|event| event.delta).sum();
    player.yaw -= delta.x * 0.0025;
    player.pitch = (player.pitch - delta.y * 0.0025).clamp(-FRAC_PI_2 + 0.01, FRAC_PI_2 - 0.01);
    transform.rotation = Quat::from_euler(EulerRot::YXZ, player.yaw, player.pitch, 0.0);
}

pub fn photo_mode_controls(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut mouse_motion: MessageReader<MouseMotion>,
    mut session: ResMut<crate::GameSession>,
    mut photo_mode: ResMut<crate::PhotoModeState>,
    mut menu: ResMut<crate::MenuState>,
    mut windows: Query<&mut CursorOptions, With<PrimaryWindow>>,
    mut cameras: Query<(&mut Transform, &mut Projection), With<Player>>,
    mut wheel: MessageReader<MouseWheel>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut commands: Commands,
) {
    if !session.photo_mode_active {
        mouse_motion.clear();
        wheel.clear();
        return;
    }

    let Ok((mut transform, mut projection)) = cameras.single_mut() else {
        eprintln!("PhotoMode lost its player camera");
        session.photo_mode_active = false;
        menu.open = true;
        if let Some(avatar) = photo_mode.avatar_entity.take() {
            commands.entity(avatar).despawn_related::<Children>();
            commands.entity(avatar).despawn();
        }
        crate::ui_hud::sync_cursor(&mut windows, true);
        return;
    };

    if photo_mode.original_fov.is_none() {
        if let Projection::Perspective(perspective) = &*projection {
            photo_mode.original_fov = Some(perspective.fov);
            photo_mode.fov_degrees = perspective.fov.to_degrees();
        }
    }

    if photo_mode.avatar_entity.is_none() {
        if let Some(original) = photo_mode.original_transform.as_ref() {
            photo_mode.avatar_entity = Some(spawn_photo_avatar(
                &mut commands,
                &mut meshes,
                &mut materials,
                original.translation,
                photo_mode.yaw,
            ));
        }
    }

    if keys.just_pressed(KeyCode::Escape) {
        if let Some(original) = photo_mode.original_transform.take() {
            *transform = original;
        } else {
            eprintln!("PhotoMode has no saved player transform to restore");
        }
        if let (Some(original_fov), Projection::Perspective(perspective)) =
            (photo_mode.original_fov.take(), &mut *projection)
        {
            perspective.fov = original_fov;
        }
        if let Some(avatar) = photo_mode.avatar_entity.take() {
            commands.entity(avatar).despawn_related::<Children>();
            commands.entity(avatar).despawn();
        }
        session.photo_mode_active = false;
        menu.open = true;
        crate::ui_hud::sync_cursor(&mut windows, true);
        mouse_motion.clear();
        wheel.clear();
        return;
    }

    let zoom_delta: f32 = wheel.read().map(|event| event.y).sum();
    if zoom_delta != 0.0 {
        photo_mode.fov_degrees = (photo_mode.fov_degrees - zoom_delta * 5.0).clamp(20.0, 110.0);
    }
    if let Projection::Perspective(perspective) = &mut *projection {
        perspective.fov = photo_mode.fov_degrees.to_radians();
    }

    let delta: Vec2 = mouse_motion.read().map(|event| event.delta).sum();
    photo_mode.yaw -= delta.x * 0.0025;
    photo_mode.pitch =
        (photo_mode.pitch - delta.y * 0.0025).clamp(-FRAC_PI_2 + 0.01, FRAC_PI_2 - 0.01);
    transform.rotation = Quat::from_euler(EulerRot::YXZ, photo_mode.yaw, photo_mode.pitch, 0.0);

    let forward = transform.forward().as_vec3();
    let right = transform.right().as_vec3();
    let mut direction = Vec3::ZERO;
    if keys.pressed(KeyCode::KeyW) {
        direction += forward;
    }
    if keys.pressed(KeyCode::KeyS) {
        direction -= forward;
    }
    if keys.pressed(KeyCode::KeyD) {
        direction += right;
    }
    if keys.pressed(KeyCode::KeyA) {
        direction -= right;
    }
    if keys.pressed(KeyCode::Space) {
        direction += Vec3::Y;
    }
    if keys.pressed(KeyCode::ShiftLeft) {
        direction -= Vec3::Y;
    }
    if direction.length_squared() > 0.0 {
        direction = direction.normalize();
        let speed = if keys.pressed(KeyCode::ControlLeft) {
            30.0
        } else {
            7.0
        };
        transform.translation += direction * speed * time.delta_secs().min(0.05);
    }

    if keys.just_pressed(KeyCode::F2) {
        let directory = std::path::PathBuf::from("screenshots");
        if let Err(err) = std::fs::create_dir_all(&directory) {
            eprintln!("Could not create screenshot directory: {err}");
            return;
        }
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let path = directory.join(format!("PalmBeachCraft-{timestamp}.png"));
        let thumbnail_path = session
            .active_world
            .as_ref()
            .map(|world| crate::save_load::world_dir(&world.id).join("thumbnail.png"));
        photo_mode.screenshot_pending = true;
        commands
            .spawn(bevy::render::view::screenshot::Screenshot::primary_window())
            .observe(
                move |event: On<bevy::render::view::screenshot::ScreenshotCaptured>,
                      mut photo_mode: ResMut<crate::PhotoModeState>,
                      mut session: ResMut<crate::GameSession>| {
                    match event.image.clone().try_into_dynamic() {
                        Ok(image) => {
                            let image = crate::save_load::screenshot_to_rgb(image);
                            if !crate::save_load::thumbnail_has_scene(&image) {
                                eprintln!("Screenshot was blank; no files were overwritten");
                                session.status_message =
                                    "Screenshot was blank; no files were overwritten.".to_string();
                            } else {
                                match image.save(&path) {
                                    Ok(()) => println!("Screenshot saved to {}", path.display()),
                                    Err(err) => {
                                        eprintln!(
                                            "Could not save screenshot to {}: {err}",
                                            path.display()
                                        )
                                    }
                                }
                                if let Some(thumbnail_path) = thumbnail_path.as_ref() {
                                    if let Some(parent) = thumbnail_path.parent() {
                                        if let Err(err) = std::fs::create_dir_all(parent) {
                                            eprintln!(
                                                "Could not create world thumbnail directory: {err}"
                                            );
                                            session.status_message =
                                                format!("Thumbnail capture failed: {err}");
                                        } else {
                                            let thumbnail = image.resize_to_fill(
                                                480,
                                                270,
                                                image::imageops::FilterType::Triangle,
                                            );
                                            match thumbnail.save(&thumbnail_path) {
                                                Ok(()) => {
                                                    println!(
                                                        "Updated world thumbnail at {}",
                                                        thumbnail_path.display()
                                                    );
                                                    session.status_message =
                                                        "World thumbnail updated.".to_string();
                                                }
                                                Err(err) => {
                                                    eprintln!(
                                                        "Could not save world thumbnail to {}: {err}",
                                                        thumbnail_path.display()
                                                    );
                                                    session.status_message =
                                                        format!("Thumbnail capture failed: {err}");
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Err(err) => eprintln!("Could not convert screenshot: {err}"),
                    }
                    photo_mode.screenshot_pending = false;
                },
            );
    }
}

fn spawn_photo_avatar(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    camera_position: Vec3,
    yaw: f32,
) -> Entity {
    let cube = meshes.add(Cuboid::new(1.0, 1.0, 1.0));
    let sphere = meshes.add(Sphere::new(0.5).mesh().uv(16, 12));
    let shirt = materials.add(Color::srgb(0.12, 0.42, 0.48));
    let skin = materials.add(Color::srgb(0.78, 0.59, 0.42));
    let pants = materials.add(Color::srgb(0.20, 0.27, 0.48));
    let boots = materials.add(Color::srgb(0.15, 0.12, 0.10));
    let avatar = commands
        .spawn((
            PhotoModeAvatar,
            Transform::from_translation(camera_position - Vec3::Y * 1.8)
                .with_rotation(Quat::from_rotation_y(yaw)),
            Visibility::Visible,
        ))
        .id();

    commands.entity(avatar).with_children(|parts| {
        parts.spawn((
            Mesh3d(cube.clone()),
            MeshMaterial3d(shirt.clone()),
            Transform::from_xyz(0.0, 1.12, 0.0).with_scale(Vec3::new(0.62, 0.68, 0.34)),
        ));
        parts.spawn((
            Mesh3d(sphere),
            MeshMaterial3d(skin.clone()),
            Transform::from_xyz(0.0, 1.68, 0.0).with_scale(Vec3::splat(0.44)),
        ));
        for side in [-1.0, 1.0] {
            parts.spawn((
                Mesh3d(cube.clone()),
                MeshMaterial3d(pants.clone()),
                Transform::from_xyz(side * 0.16, 0.43, 0.0).with_scale(Vec3::new(0.25, 0.78, 0.30)),
            ));
            parts.spawn((
                Mesh3d(cube.clone()),
                MeshMaterial3d(shirt.clone()),
                Transform::from_xyz(side * 0.43, 1.12, 0.0).with_scale(Vec3::new(0.21, 0.66, 0.25)),
            ));
            parts.spawn((
                Mesh3d(cube.clone()),
                MeshMaterial3d(boots.clone()),
                Transform::from_xyz(side * 0.16, 0.10, -0.035)
                    .with_scale(Vec3::new(0.27, 0.20, 0.38)),
            ));
        }
    });
    avatar
}

#[allow(clippy::too_many_arguments)]
pub fn move_player(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    world: Res<crate::WorldState>,
    settings: Res<crate::RuntimeSettings>,
    menu: Res<crate::MenuState>,
    inventory_ui: Res<crate::InventoryState>,
    item_debug: Res<crate::item_debug::ItemDebugState>,
    session: Res<crate::GameSession>,
    mut audio: ResMut<crate::audio::AudioState>,
    mut query: Query<(&mut Transform, &mut Player, &mut PlayerInput)>,
) {
    let Ok((mut transform, mut player, mut input)) = query.single_mut() else {
        return;
    };
    if session.screen != crate::AppScreen::Playing
        || session.photo_mode_active
        || menu.open
        || inventory_ui.open
        || crate::item_debug::is_open(&item_debug)
    {
        return;
    }

    let dt = time.delta_secs().min(0.05);
    let mut direction = Vec3::ZERO;
    let forward = Vec3::new(-player.yaw.sin(), 0.0, -player.yaw.cos());
    let right = Vec3::new(player.yaw.cos(), 0.0, -player.yaw.sin());
    if keys.pressed(KeyCode::KeyW) {
        direction += forward;
    }
    if keys.pressed(KeyCode::KeyS) {
        direction -= forward;
    }
    if keys.pressed(KeyCode::KeyD) {
        direction += right;
    }
    if keys.pressed(KeyCode::KeyA) {
        direction -= right;
    }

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
        let vertical =
            (keys.pressed(KeyCode::Space) as i8 - keys.pressed(KeyCode::ShiftLeft) as i8) as f32;
        player.velocity.y = vertical * fly_speed;
        player.on_ground = false;
        transform.translation += player.velocity * dt;
        return;
    }

    let px = transform.translation.x.floor() as i32;
    let pz = transform.translation.z.floor() as i32;
    if !world.0.is_chunk_loaded(px, pz) {
        player.velocity = Vec3::ZERO;
        return;
    }

    let upper_in_water = [0.1, 0.85, 1.35].into_iter().any(|drop| {
        let cell = (transform.translation - Vec3::Y * drop).floor().as_ivec3();
        world.0.block_at_world(cell.x, cell.y, cell.z).is_water()
    });
    let feet_in_water = [1.55, 1.75].into_iter().any(|drop| {
        let cell = (transform.translation - Vec3::Y * drop).floor().as_ivec3();
        world.0.block_at_world(cell.x, cell.y, cell.z).is_water()
    });
    let in_water = upper_in_water || feet_in_water;

    if in_water {
        if keys.pressed(KeyCode::Space) {
            player.velocity.y = if upper_in_water { 5.0 } else { 8.8 };
        } else if keys.pressed(KeyCode::ShiftLeft) {
            player.velocity.y = -3.5;
        } else {
            player.velocity.y = (player.velocity.y + 10.0 * dt).clamp(-3.5, 2.0) * 0.94;
        }
        player.velocity.x *= 0.85;
        player.velocity.z *= 0.85;
        player.on_ground = false;
    } else {
        if keys.just_pressed(KeyCode::Space) && player.on_ground {
            player.velocity.y = 8.2;
            player.on_ground = false;
            audio.play(crate::audio::Cue::Jump);
        }
        player.velocity.y -= 24.0 * dt;
    }

    // Transform is the camera/eye position. The collision body is 1.8 blocks tall.
    let body_center = transform.translation - Vec3::Y * 0.9;
    let pre_vy = player.velocity.y;
    let falling = pre_vy < 0.0;
    let (resolved_center, resolved_velocity) = crate::physics::resolve_aabb(
        body_center,
        player.velocity,
        Vec3::new(0.3, 0.9, 0.3),
        dt,
        |cell| crate::world::collision_top(world.0.block_at_world(cell.x, cell.y, cell.z)),
    );
    if in_water && !player.was_in_water {
        if pre_vy.abs() > 2.2 {
            audio.play(crate::audio::Cue::Splash);
        } else {
            audio.play(crate::audio::Cue::Swim);
        }
    }
    player.was_in_water = in_water;

    let landed = falling && resolved_velocity.y == 0.0;
    if landed && !in_water {
        if pre_vy < -13.0 {
            let fall_dist = (pre_vy * pre_vy) / (2.0 * 24.0);
            let dmg = (fall_dist - 3.0).floor();
            if dmg >= 1.0 {
                player.health = (player.health - dmg).max(0.0);
                if dmg >= 4.0 {
                    audio.play(crate::audio::Cue::FallBig);
                } else {
                    audio.play(crate::audio::Cue::FallSmall);
                }
                audio.play(crate::audio::Cue::Hurt);
            }
        } else if pre_vy < -8.0 {
            let ux = resolved_center.x.floor() as i32;
            let uy = (resolved_center.y - 0.92).floor() as i32;
            let uz = resolved_center.z.floor() as i32;
            let gb = world.0.block_at_world(ux, uy, uz);
            if gb != crate::world::Block::AIR {
                audio.play(crate::audio::Cue::Step(
                    crate::audio::SoundMaterial::from_block(gb),
                ));
            }
        }
    }
    player.on_ground = landed && !in_water;
    player.velocity = resolved_velocity;
    transform.translation = resolved_center + Vec3::Y * 0.9;

    let horiz_dist = Vec2::new(
        resolved_center.x - body_center.x,
        resolved_center.z - body_center.z,
    )
    .length();
    if in_water && horiz_dist > 0.0001 {
        player.step_dist += horiz_dist;
        if player.step_dist >= 2.2 {
            player.step_dist = 0.0;
            audio.play(crate::audio::Cue::Swim);
        }
    } else if player.on_ground && horiz_dist > 0.0001 {
        player.step_dist += horiz_dist;
        if player.step_dist >= 1.85 {
            player.step_dist = 0.0;
            let ux = resolved_center.x.floor() as i32;
            let uy = (resolved_center.y - 0.92).floor() as i32;
            let uz = resolved_center.z.floor() as i32;
            let gb = world.0.block_at_world(ux, uy, uz);
            if gb != crate::world::Block::AIR {
                audio.play(crate::audio::Cue::Step(
                    crate::audio::SoundMaterial::from_block(gb),
                ));
            }
        }
    } else if !player.on_ground && !in_water {
        player.step_dist = player.step_dist.min(1.5);
    }

    if player.health > 0.0 && player.health < 20.0 && player.hunger >= 14.0 {
        player.health = (player.health + dt * 0.4).min(20.0);
    }

    if player.health <= 0.0 || transform.translation.y < -16.0 {
        let mut rx = transform.translation.x.floor() as i32;
        let mut rz = transform.translation.z.floor() as i32;
        if world.0.seed == crate::world::SKYBLOCK_SEED {
            // Void world: falling off the island must respawn ON the island,
            // not at the fall spot (which would just loop the fall).
            let (sx, sz) = crate::world::SKYBLOCK_SPAWN_XZ;
            rx = sx;
            rz = sz;
        }
        let mut spawn_y = world.0.terrain_height_at(rx, rz) as f32 + 2.8;
        if world.0.is_chunk_loaded(rx, rz) {
            for y in (1..crate::world::H as i32 - 2).rev() {
                if world.0.block_at_world(rx, y, rz).solid()
                    && !world.0.block_at_world(rx, y + 1, rz).solid()
                    && !world.0.block_at_world(rx, y + 2, rz).solid()
                {
                    spawn_y = y as f32 + 2.8;
                    break;
                }
            }
        }
        transform.translation.y = spawn_y;
        player.velocity = Vec3::ZERO;
        player.health = 20.0;
        player.hunger = 20.0;
    }
}

#[derive(Resource, Default)]
pub struct MiningState {
    pub target: Option<IVec3>,
    pub dig_sound_timer: f32,
}

#[derive(Component)]
pub struct BlockCrackOverlay;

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
    pub entity_map: ResMut<'w, crate::ChunkEntityMap>,
    pub item_debug: ResMut<'w, crate::item_debug::ItemDebugState>,
    pub wand: ResMut<'w, crate::wand::WandState>,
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
    if ctx.session.screen != crate::AppScreen::Playing
        || ctx.session.photo_mode_active
        || ctx.menu.open
        || ctx.inventory_ui.open
        || crate::item_debug::is_open(&ctx.item_debug)
    {
        player.mining = 0.0;
        ctx.mining_state.target = None;
        ctx.mining_state.dig_sound_timer = 0.0;
        return;
    }

    let origin = transform.translation;
    let dir = transform.forward().as_vec3();
    let selected_item_id = ctx
        .inventory_ui
        .inventory
        .selected_item()
        .map(|stack| stack.id.clone());
    let empty_bucket_selected = selected_item_id
        .as_deref()
        .is_some_and(|id| id.rsplit(':').next().unwrap_or(id) == "bucket");
    let hit = if empty_bucket_selected {
        crate::physics::voxel_raycast_with_filter(
            origin,
            dir,
            5.5,
            |cell| world.0.block_at_world(cell.x, cell.y, cell.z),
            |block| block.targetable() || block.is_source_fluid(),
        )
    } else {
        crate::physics::voxel_raycast(origin, dir, 5.5, |cell| {
            world.0.block_at_world(cell.x, cell.y, cell.z)
        })
    };

    let Some(hit) = hit else {
        player.mining = 0.0;
        ctx.mining_state.target = None;
        ctx.mining_state.dig_sound_timer = 0.0;
        return;
    };

    // Draw target block wireframe
    let center = hit.block.as_vec3() + Vec3::splat(0.5);
    let half = Vec3::splat(0.5025);
    let corners = [
        center + Vec3::new(-half.x, -half.y, -half.z),
        center + Vec3::new(half.x, -half.y, -half.z),
        center + Vec3::new(half.x, half.y, -half.z),
        center + Vec3::new(-half.x, half.y, -half.z),
        center + Vec3::new(-half.x, -half.y, half.z),
        center + Vec3::new(half.x, -half.y, half.z),
        center + Vec3::new(half.x, half.y, half.z),
        center + Vec3::new(-half.x, half.y, half.z),
    ];
    let edges = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    for (a, b) in edges {
        gizmos.line(corners[a], corners[b], Color::srgba(0.08, 0.08, 0.08, 0.9));
    }

    let player_chunk = (
        (transform.translation.x / 16.0).floor() as i32,
        (transform.translation.z / 16.0).floor() as i32,
    );
    let target_block = world
        .0
        .block_at_world(hit.block.x, hit.block.y, hit.block.z);

    // Diamentowa motyka = WorldEdit //wand: LPM = pozycja 1, PPM = pozycja 2.
    // Ręka z motyką zjada oba kliknięcia, więc nigdy nie kopie i nie stawia bloków.
    if settings.0.creative
        && selected_item_id
            .as_deref()
            .and_then(|id| id.rsplit(':').next())
            == Some("diamond_hoe")
    {
        if mouse.just_pressed(MouseButton::Left) {
            ctx.wand.pos1 = Some(hit.block);
            ctx.wand.flash(format!(
                "Pozycja 1: {}, {}, {}",
                hit.block.x, hit.block.y, hit.block.z
            ));
        }
        if mouse.just_pressed(MouseButton::Right) {
            ctx.wand.pos2 = Some(hit.block);
            ctx.wand.flash(format!(
                "Pozycja 2: {}, {}, {}",
                hit.block.x, hit.block.y, hit.block.z
            ));
        }
        return;
    }

    // Mining (Left Click)
    if mouse.pressed(MouseButton::Left) && target_block.targetable() {
        let mat = crate::audio::SoundMaterial::from_block(target_block);
        let should_break = if settings.0.creative {
            mouse.just_pressed(MouseButton::Left)
        } else {
            let dt = time.delta_secs().min(0.05);
            if ctx.mining_state.target != Some(hit.block) {
                ctx.mining_state.target = Some(hit.block);
                ctx.mining_state.dig_sound_timer = 0.24;
                player.mining = 0.0;
                ctx.audio.play(crate::audio::Cue::Dig(mat));
            } else {
                ctx.mining_state.dig_sound_timer -= dt;
                if ctx.mining_state.dig_sound_timer <= 0.0 {
                    ctx.mining_state.dig_sound_timer = 0.24;
                    ctx.audio.play(crate::audio::Cue::Dig(mat));
                }
            }
            let tool_mult = match ctx
                .inventory_ui
                .inventory
                .selected_item()
                .map(|s| s.id.as_str())
            {
                Some("diamond_pickaxe") if target_block.is_stone_like() => 8.0,
                Some("iron_pickaxe") if target_block.is_stone_like() => 6.0,
                Some("stone_pickaxe") if target_block.is_stone_like() => 4.0,
                Some("wooden_pickaxe") if target_block.is_stone_like() => 2.5,
                Some("diamond_axe") if target_block.is_wood_like() => 8.0,
                Some("iron_axe") if target_block.is_wood_like() => 6.0,
                Some("stone_axe") if target_block.is_wood_like() => 4.0,
                Some("wooden_axe") if target_block.is_wood_like() => 2.5,
                Some("diamond_shovel") if target_block.is_dirt_like() => 8.0,
                Some("iron_shovel") if target_block.is_dirt_like() => 6.0,
                Some("stone_shovel") if target_block.is_dirt_like() => 4.0,
                Some("wooden_shovel") if target_block.is_dirt_like() => 2.5,
                _ => 1.0,
            };
            player.mining += dt * tool_mult / target_block.hardness().max(0.1);
            player.mining >= 1.0
        };

        if should_break {
            if world.0.set_block_world(
                hit.block.x,
                hit.block.y,
                hit.block.z,
                crate::world::Block::AIR,
            ) {
                if !settings.0.creative {
                    if let Some(drop) = target_block.drop_item() {
                        ctx.inventory_ui.inventory.insert(drop, 1);
                    }
                    let xp = match target_block {
                        crate::world::Block::DIAMOND_ORE => 5.0,
                        crate::world::Block::IRON_ORE => 2.5,
                        crate::world::Block::COAL_ORE => 2.0,
                        _ if target_block.is_stone_like() => 0.4,
                        _ if target_block.is_wood_like() => 0.5,
                        _ => 0.15,
                    };
                    let prev_level = player.xp_level;
                    player.award_xp(xp);
                    if player.xp_level > prev_level {
                        ctx.audio.play(crate::audio::Cue::LevelUp);
                    } else if xp >= 2.0 {
                        ctx.audio.play(crate::audio::Cue::XpOrb);
                    }
                }
                clear_unsupported_above(
                    hit.block,
                    &mut world.0,
                    settings.0.creative,
                    &mut ctx.inventory_ui.inventory,
                );
                let cx = hit.block.x.div_euclid(crate::world::W as i32);
                let cz = hit.block.z.div_euclid(crate::world::D as i32);
                let lit_changed = crate::lighting::propagate_local(&mut world.0.loaded, cx, cz);
                rebuild_chunks_around(
                    hit.block,
                    &lit_changed,
                    player_chunk,
                    &world.0,
                    &render_assets,
                    &mut meshes,
                    &mut commands,
                    &chunk_queries.opaque,
                    &chunk_queries.water,
                    &mut ctx.entity_map,
                );
                ctx.audio.play(crate::audio::Cue::Break(mat));
            }
            player.mining = 0.0;
            ctx.mining_state.target = None;
            ctx.mining_state.dig_sound_timer = 0.0;
        }
    } else {
        player.mining = 0.0;
        ctx.mining_state.target = None;
        ctx.mining_state.dig_sound_timer = 0.0;
    }

    // Placing / Interacting (Right Click)
    if mouse.just_pressed(MouseButton::Right) {
        // Item debug tool: right-click a block with a stone hoe in a creative
        // debug-seed world to open the item report dialog.
        let held_path = selected_item_id
            .as_deref()
            .and_then(|id| id.rsplit(':').next());
        if held_path == Some(crate::item_debug::TOOL_ITEM_ID)
            && crate::item_debug::is_debug_tool_world(&settings.0, &ctx.session)
        {
            ctx.item_debug.open(
                crate::item_debug::block_item_id(target_block),
                target_block.0,
                (hit.block.x, hit.block.y, hit.block.z),
                transform.translation,
            );
            if let Ok(mut window) = windows.single_mut() {
                window.visible = true;
                window.grab_mode = bevy::window::CursorGrabMode::None;
            }
            return;
        }
        if target_block == crate::world::Block::CRAFTING_TABLE && !keys.pressed(KeyCode::ShiftLeft)
        {
            ctx.inventory_ui.open = true;
            if let Ok(mut window) = windows.single_mut() {
                window.visible = true;
                window.grab_mode = bevy::window::CursorGrabMode::None;
            }
            return;
        }

        // Right-click toggles trapdoors and doors between closed and open, like Minecraft.
        if let Some(toggled) = target_block.toggle_openable() {
            if world
                .0
                .set_block_world(hit.block.x, hit.block.y, hit.block.z, toggled)
            {
                refresh_after_block_edit(
                    hit.block,
                    player_chunk,
                    &mut world.0,
                    &render_assets,
                    &mut meshes,
                    &mut commands,
                    &chunk_queries,
                    &mut ctx.entity_map,
                );
                ctx.audio.play(crate::audio::Cue::UiWoodClick);
            }
            return;
        }

        let selected_item_id = ctx
            .inventory_ui
            .inventory
            .selected_item()
            .map(|stack| stack.id.clone());
        let selected_item_path = selected_item_id
            .as_deref()
            .map(|id| id.rsplit(':').next().unwrap_or(id));

        // Empty buckets can target fluid cells directly; only source blocks are collectible.
        if selected_item_path == Some("bucket") && target_block.is_fluid() {
            if let Some(filled_bucket) = target_block.filled_bucket_item() {
                let can_transform = ctx
                    .inventory_ui
                    .inventory
                    .can_transform_one_selected("bucket", filled_bucket);
                if can_transform
                    && world.0.set_block_world(
                        hit.block.x,
                        hit.block.y,
                        hit.block.z,
                        crate::world::Block::AIR,
                    )
                {
                    let transformed = ctx
                        .inventory_ui
                        .inventory
                        .transform_one_selected_item("bucket", filled_bucket);
                    if transformed {
                        refresh_after_block_edit(
                            hit.block,
                            player_chunk,
                            &mut world.0,
                            &render_assets,
                            &mut meshes,
                            &mut commands,
                            &chunk_queries,
                            &mut ctx.entity_map,
                        );
                        ctx.audio
                            .play(if target_block == crate::world::Block::WATER {
                                crate::audio::Cue::Splash
                            } else {
                                crate::audio::Cue::Pickup
                            });
                    } else {
                        world.0.set_block_world(
                            hit.block.x,
                            hit.block.y,
                            hit.block.z,
                            target_block,
                        );
                        debug_assert!(transformed, "bucket conversion failed after preflight");
                    }
                }
            }
            return;
        }

        // A filled bucket creates a source block beside the hit surface; the fluid system takes over.
        if let Some(item_id) = selected_item_id.as_deref() {
            if let Some(fluid) = crate::world::Block::from_bucket_item(item_id) {
                let place_pos = hit.previous;
                if place_pos.y >= 0 && place_pos.y < crate::world::H as i32 {
                    let existing = world
                        .0
                        .block_at_world(place_pos.x, place_pos.y, place_pos.z);
                    let can_transform = existing == crate::world::Block::AIR
                        && ctx
                            .inventory_ui
                            .inventory
                            .can_transform_one_selected(item_id, "bucket");
                    if can_transform
                        && world
                            .0
                            .set_block_world(place_pos.x, place_pos.y, place_pos.z, fluid)
                    {
                        let transformed = ctx
                            .inventory_ui
                            .inventory
                            .transform_one_selected_item(item_id, "bucket");
                        if transformed {
                            refresh_after_block_edit(
                                place_pos,
                                player_chunk,
                                &mut world.0,
                                &render_assets,
                                &mut meshes,
                                &mut commands,
                                &chunk_queries,
                                &mut ctx.entity_map,
                            );
                            if fluid.is_lava() {
                                ctx.audio.play(crate::audio::Cue::LavaHiss);
                            } else {
                                ctx.audio.play(crate::audio::Cue::Place(
                                    crate::audio::SoundMaterial::from_block(fluid),
                                ));
                            }
                        } else {
                            world.0.set_block_world(
                                place_pos.x,
                                place_pos.y,
                                place_pos.z,
                                crate::world::Block::AIR,
                            );
                            debug_assert!(transformed, "bucket conversion failed after preflight");
                        }
                    }
                }
                return;
            }
        }

        let place_pos = hit.previous;
        if place_pos.y >= 0 && place_pos.y < crate::world::H as i32 {
            let existing = world
                .0
                .block_at_world(place_pos.x, place_pos.y, place_pos.z);
            if !existing.targetable() {
                if let Some(item_id) = selected_item_id.as_deref() {
                    if let Some(place_block) = crate::world::Block::from_item_id(item_id) {
                        let needs_support = place_block == crate::world::Block::TORCH
                            || place_block.is_decoration();
                        let supported = !needs_support
                            || world
                                .0
                                .block_at_world(place_pos.x, place_pos.y - 1, place_pos.z)
                                .solid();
                        let intersects_player = place_block.solid()
                            && block_intersects_player(place_pos, transform.translation);
                        if supported
                            && !intersects_player
                            && world.0.set_block_world(
                                place_pos.x,
                                place_pos.y,
                                place_pos.z,
                                place_block,
                            )
                        {
                            if !settings.0.creative {
                                ctx.inventory_ui.inventory.take_one_selected();
                            }
                            let cx = place_pos.x.div_euclid(crate::world::W as i32);
                            let cz = place_pos.z.div_euclid(crate::world::D as i32);
                            let lit_changed =
                                crate::lighting::propagate_local(&mut world.0.loaded, cx, cz);
                            rebuild_chunks_around(
                                place_pos,
                                &lit_changed,
                                player_chunk,
                                &world.0,
                                &render_assets,
                                &mut meshes,
                                &mut commands,
                                &chunk_queries.opaque,
                                &chunk_queries.water,
                                &mut ctx.entity_map,
                            );
                            ctx.audio.play(crate::audio::Cue::Place(
                                crate::audio::SoundMaterial::from_block(place_block),
                            ));
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn refresh_after_block_edit(
    pos: IVec3,
    player_chunk: (i32, i32),
    world: &mut crate::world::VoxelWorld,
    render_assets: &crate::ChunkRenderAssets,
    meshes: &mut Assets<Mesh>,
    commands: &mut Commands,
    chunk_queries: &ChunkMeshQueries<'_, '_>,
    entity_map: &mut crate::ChunkEntityMap,
) {
    let cx = pos.x.div_euclid(crate::world::W as i32);
    let cz = pos.z.div_euclid(crate::world::D as i32);
    let lit_changed = crate::lighting::propagate_local(&mut world.loaded, cx, cz);
    rebuild_chunks_around(
        pos,
        &lit_changed,
        player_chunk,
        world,
        render_assets,
        meshes,
        commands,
        &chunk_queries.opaque,
        &chunk_queries.water,
        entity_map,
    );
}

fn clear_unsupported_above(
    pos: IVec3,
    world: &mut crate::world::VoxelWorld,
    creative: bool,
    inventory: &mut crate::inventory_crafting::Inventory,
) {
    let mut y = pos.y + 1;
    while y < crate::world::H as i32 {
        let above = world.block_at_world(pos.x, y, pos.z);
        let fragile = above == crate::world::Block::TORCH
            || above == crate::world::Block::CACTUS
            || above.is_decoration();
        if !fragile {
            break;
        }
        if world.set_block_world(pos.x, y, pos.z, crate::world::Block::AIR) && !creative {
            if let Some(drop) = above.drop_item() {
                inventory.insert(drop, 1);
            }
        }
        if above != crate::world::Block::CACTUS {
            break;
        }
        y += 1;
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

#[allow(clippy::too_many_arguments)]
fn rebuild_chunks_around(
    pos: IVec3,
    extra_chunks: &[(i32, i32)],
    player_chunk: (i32, i32),
    world: &crate::world::VoxelWorld,
    render_assets: &crate::ChunkRenderAssets,
    meshes: &mut Assets<Mesh>,
    commands: &mut Commands,
    chunk_entities: &Query<(Entity, &crate::world::ChunkMesh)>,
    water_entities: &Query<(Entity, &crate::world::ChunkWaterMesh)>,
    entity_map: &mut crate::ChunkEntityMap,
) {
    let cx = pos.x.div_euclid(crate::world::W as i32);
    let cz = pos.z.div_euclid(crate::world::D as i32);
    let lx = pos.x.rem_euclid(crate::world::W as i32);
    let lz = pos.z.rem_euclid(crate::world::D as i32);

    let mut to_rebuild = vec![(cx, cz)];
    let x_edge = if lx == 0 {
        Some(-1)
    } else if lx == crate::world::W as i32 - 1 {
        Some(1)
    } else {
        None
    };
    let z_edge = if lz == 0 {
        Some(-1)
    } else if lz == crate::world::D as i32 - 1 {
        Some(1)
    } else {
        None
    };
    if let Some(dx) = x_edge {
        to_rebuild.push((cx + dx, cz));
    }
    if let Some(dz) = z_edge {
        to_rebuild.push((cx, cz + dz));
    }
    if let (Some(dx), Some(dz)) = (x_edge, z_edge) {
        to_rebuild.push((cx + dx, cz + dz));
    }
    to_rebuild.extend_from_slice(extra_chunks);
    to_rebuild.sort_unstable();
    to_rebuild.dedup();

    const SHADOW_RADIUS_SQ: i32 = 7 * 7;

    for (rcx, rcz) in to_rebuild {
        let Some(data) = world.loaded.get(&(rcx, rcz)) else {
            continue;
        };
        if entity_map.simplified_chunks.remove(&(rcx, rcz)) {
            entity_map.queue_rebuild((rcx, rcz));
        }
        let rev = entity_map.edit_revisions.entry((rcx, rcz)).or_insert(0);
        *rev = rev.wrapping_add(1);
        let built = crate::world::build_chunk_mesh(
            data,
            world,
            render_assets.tile_size,
            render_assets.texture_layout.as_ref(),
        );
        let existing_opaque = entity_map
            .opaque
            .get(&(rcx, rcz))
            .copied()
            .filter(|&e| chunk_entities.get(e).is_ok())
            .or_else(|| {
                chunk_entities
                    .iter()
                    .find(|(_, c)| c.cx == rcx && c.cz == rcz)
                    .map(|(entity, _)| entity)
            });
        if built.opaque.is_empty() {
            if let Some(entity) = existing_opaque {
                commands.entity(entity).despawn();
            }
            entity_map.opaque.remove(&(rcx, rcz));
        } else {
            let prep = built.opaque.prepare_opaque();
            let mesh_handle = meshes.add(prep.primary);
            if let Some(entity) = existing_opaque {
                let mut ec = commands.entity(entity);
                ec.insert(Mesh3d(mesh_handle));
                if let Some(rt_mesh) = prep.rt_proxy {
                    ec.insert(crate::world::ChunkRtSourceMesh(meshes.add(rt_mesh)));
                } else {
                    ec.remove::<crate::world::ChunkRtSourceMesh>();
                }
                entity_map.opaque.insert((rcx, rcz), entity);
            } else {
                let mut ec = commands.spawn((
                    Mesh3d(mesh_handle),
                    MeshMaterial3d(render_assets.material.clone()),
                    Transform::from_xyz(rcx as f32 * 16.0, 0.0, rcz as f32 * 16.0),
                    crate::world::ChunkMesh { cx: rcx, cz: rcz },
                ));
                if let Some(rt_mesh) = prep.rt_proxy {
                    ec.insert(crate::world::ChunkRtSourceMesh(meshes.add(rt_mesh)));
                }
                let dx = rcx - player_chunk.0;
                let dz = rcz - player_chunk.1;
                if dx * dx + dz * dz > SHADOW_RADIUS_SQ {
                    ec.insert(NotShadowCaster);
                }
                entity_map.opaque.insert((rcx, rcz), ec.id());
            }
        }

        let existing_water = entity_map
            .water
            .get(&(rcx, rcz))
            .copied()
            .filter(|&e| water_entities.get(e).is_ok())
            .or_else(|| {
                water_entities
                    .iter()
                    .find(|(_, c)| c.cx == rcx && c.cz == rcz)
                    .map(|(e, _)| e)
            });
        if built.water.is_empty() {
            if let Some(e) = existing_water {
                commands.entity(e).despawn();
            }
            entity_map.water.remove(&(rcx, rcz));
        } else {
            let prep = built.water.prepare_water();
            let water_handle = meshes.add(prep.primary);
            if let Some(e) = existing_water {
                let mut ec = commands.entity(e);
                ec.insert(Mesh3d(water_handle));
                if let Some(rt_mesh) = prep.rt_proxy {
                    ec.insert(crate::world::ChunkRtSourceMesh(meshes.add(rt_mesh)));
                } else {
                    ec.remove::<crate::world::ChunkRtSourceMesh>();
                }
                entity_map.water.insert((rcx, rcz), e);
            } else {
                let mut ec = commands.spawn((
                    Mesh3d(water_handle),
                    MeshMaterial3d(render_assets.water_material.clone()),
                    Transform::from_xyz(rcx as f32 * 16.0, 0.0, rcz as f32 * 16.0),
                    crate::world::ChunkWaterMesh { cx: rcx, cz: rcz },
                    NotShadowCaster,
                ));
                if let Some(rt_mesh) = prep.rt_proxy {
                    ec.insert(crate::world::ChunkRtSourceMesh(meshes.add(rt_mesh)));
                }
                entity_map.water.insert((rcx, rcz), ec.id());
            }
        }
    }
}

#[derive(Component)]
pub struct HeldTorchLight;

pub fn update_held_torch_light(
    time: Res<Time>,
    session: Res<crate::GameSession>,
    inv_state: Res<crate::InventoryState>,
    world: Res<crate::WorldState>,
    player_query: Query<&Transform, (With<Player>, Without<HeldTorchLight>)>,
    mut light_query: Query<
        (&mut PointLight, &mut Transform, &mut Visibility),
        With<HeldTorchLight>,
    >,
) {
    if session.photo_mode_active {
        return;
    }

    let Ok((mut light, mut light_tf, mut vis)) = light_query.single_mut() else {
        return;
    };
    let holding_torch = session.screen == crate::AppScreen::Playing
        && inv_state
            .inventory
            .selected_item()
            .is_some_and(|stack| stack.id == "torch");

    if !holding_torch {
        if light.intensity != 0.0 {
            light.intensity = 0.0;
        }
        if *vis != Visibility::Hidden {
            *vis = Visibility::Hidden;
        }
        return;
    }

    let Ok(player_tf) = player_query.single() else {
        return;
    };

    let right = player_tf.right().as_vec3();
    let up = player_tf.up().as_vec3();
    let forward = player_tf.forward().as_vec3();
    let mut light_pos = player_tf.translation + right * 0.28 - up * 0.20 + forward * 0.40;
    let cell = light_pos.floor().as_ivec3();
    if world.0.block_at_world(cell.x, cell.y, cell.z).solid() {
        let fallback = player_tf.translation + right * 0.12 - up * 0.16 + forward * 0.14;
        let fcell = fallback.floor().as_ivec3();
        light_pos = if world.0.block_at_world(fcell.x, fcell.y, fcell.z).solid() {
            player_tf.translation - up * 0.10
        } else {
            fallback
        };
    }

    let t = time.elapsed_secs();
    let flicker = 1.0 + (t * 6.7).sin() * 0.035 + (t * 14.3).cos() * 0.02;
    light.color = Color::srgb(1.0, 0.73, 0.42);
    light.intensity = 15000.0 * flicker;
    light.range = 16.0;
    light.radius = 0.25;
    light_tf.translation = light_pos;
    if *vis != Visibility::Inherited {
        *vis = Visibility::Inherited;
    }
}

pub fn sync_block_crack_overlay(
    mining_state: Res<MiningState>,
    session: Res<crate::GameSession>,
    settings: Res<crate::RuntimeSettings>,
    world: Res<crate::WorldState>,
    render_assets: Res<crate::ChunkRenderAssets>,
    player_query: Query<&Player>,
    mut overlay_query: Query<
        (
            &mut Transform,
            &mut MeshMaterial3d<StandardMaterial>,
            &mut Visibility,
        ),
        With<BlockCrackOverlay>,
    >,
) {
    let Ok((mut tf, mut mat, mut vis)) = overlay_query.single_mut() else {
        return;
    };
    let Ok(player) = player_query.single() else {
        if *vis != Visibility::Hidden {
            *vis = Visibility::Hidden;
        }
        return;
    };

    let target = if session.screen == crate::AppScreen::Playing
        && !settings.0.creative
        && player.mining > 0.0
    {
        mining_state.target
    } else {
        None
    };

    let Some(pos) = target else {
        if *vis != Visibility::Hidden {
            *vis = Visibility::Hidden;
        }
        return;
    };

    let block = world.0.block_at_world(pos.x, pos.y, pos.z);
    if !block.targetable() || block.is_decoration() {
        if *vis != Visibility::Hidden {
            *vis = Visibility::Hidden;
        }
        return;
    }

    let stage = ((player.mining.clamp(0.0, 0.999) * 10.0).floor() as usize).min(9);
    if let Some(stage_mat) = render_assets.crack_materials.get(stage) {
        if mat.0 != *stage_mat {
            mat.0 = stage_mat.clone();
        }
    }

    let base = pos.as_vec3();
    match block {
        crate::world::Block::CACTUS => {
            tf.translation = base + Vec3::splat(0.5);
            tf.scale = Vec3::new(0.882, 1.004, 0.882);
        }
        crate::world::Block::TORCH => {
            tf.translation = base + Vec3::new(0.5, 0.3125, 0.5);
            tf.scale = Vec3::new(0.132, 0.630, 0.132);
        }
        _ => {
            tf.translation = base + Vec3::splat(0.5);
            tf.scale = Vec3::splat(1.004);
        }
    }

    if *vis != Visibility::Inherited {
        *vis = Visibility::Inherited;
    }
}
