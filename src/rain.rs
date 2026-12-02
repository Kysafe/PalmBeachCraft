use crate::{player::Player, weather::WeatherState, AppScreen, GameSession, RuntimeSettings};
use bevy::{
    asset::RenderAssetUsages,
    camera::visibility::NoFrustumCulling,
    mesh::{Indices, Mesh, PrimitiveTopology},
    prelude::*,
};

const DROP_COUNT: usize = 1_100;
const FIELD_WIDTH: f32 = 44.0;
const FIELD_DEPTH: f32 = 52.0;
const FIELD_HEIGHT: f32 = 42.0;
const RAIN_MESH_INTERVAL: f32 = 1.0 / 60.0;

#[derive(Resource)]
struct RainVolume {
    mesh: Handle<Mesh>,
    entity: Entity,
}

pub struct RainPlugin;

impl Plugin for RainPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup_rain_volume)
            .add_systems(Update, update_rain_volume.after(crate::weather::update_weather));
    }
}

fn setup_rain_volume(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let (positions, normals, colors, indices) = build_rain_mesh(Transform::IDENTITY, 0.0, 0.0, 150);
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    let mesh = meshes.add(mesh);
    let material = materials.add(StandardMaterial {
        base_color: Color::srgba(0.68, 0.78, 0.90, 0.78),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        double_sided: true,
        cull_mode: None,
        ..default()
    });
    let entity = commands
        .spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material),
            Transform::IDENTITY,
            Visibility::Hidden,
            NoFrustumCulling,
            bevy::light::NotShadowCaster,
            RainVolumeEntity,
        ))
        .id();
    commands.insert_resource(RainVolume { mesh, entity });
}

#[derive(Component)]
struct RainVolumeEntity;

fn update_rain_volume(
    time: Res<Time>,
    weather: Res<WeatherState>,
    settings: Res<RuntimeSettings>,
    session: Res<GameSession>,
    volume: Res<RainVolume>,
    cameras: Query<&Transform, (With<Camera3d>, With<Player>)>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut rain_entities: Query<&mut Visibility, With<RainVolumeEntity>>,
    mut mesh_elapsed: Local<f32>,
) {
    let _cpu_span = crate::cpu_profile::span("update_rain_volume");
    let density = settings.0.rain_density.min(200);
    let active = session.screen == AppScreen::Playing
        && weather.intensity > 0.005
        && density > 0;
    let Ok(mut visibility) = rain_entities.get_mut(volume.entity) else {
        return;
    };
    if !active {
        *mesh_elapsed = 0.0;
        visibility.set_if_neq(Visibility::Hidden);
        return;
    }
    let Ok(camera) = cameras.single() else {
        *mesh_elapsed = 0.0;
        visibility.set_if_neq(Visibility::Hidden);
        return;
    };

    *mesh_elapsed += time.delta_secs();
    if *mesh_elapsed < RAIN_MESH_INTERVAL {
        return;
    }
    *mesh_elapsed = (*mesh_elapsed).rem_euclid(RAIN_MESH_INTERVAL);

    let Some(mut mesh) = meshes.get_mut(&volume.mesh) else {
        return;
    };
    let (positions, normals, colors, indices) =
        build_rain_mesh(
            *camera,
            time.elapsed_secs(),
            weather.intensity.clamp(0.0, 1.0),
            density,
        );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    visibility.set_if_neq(Visibility::Visible);
}

fn build_rain_mesh(
    camera: Transform,
    time: f32,
    intensity: f32,
    density: u8,
) -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 4]>, Vec<u32>) {
    let count = DROP_COUNT * usize::from(density.min(200)) / 100;
    let mut positions = Vec::with_capacity(count * 6);
    let mut normals = Vec::with_capacity(count * 6);
    let mut colors = Vec::with_capacity(count * 6);
    let mut indices = Vec::with_capacity(count * 12);
    let forward = camera.forward().as_vec3();
    let right = camera.right().as_vec3();
    let origin = camera.translation + forward * 16.0 + Vec3::Y * 7.0;
    let wind = Vec2::new(1.7, 0.6);

    for i in 0..count {
        let seed = i as u32;
        let x_seed = hash01(seed.wrapping_mul(3).wrapping_add(11));
        let y_seed = hash01(seed.wrapping_mul(3).wrapping_add(17));
        let z_seed = hash01(seed.wrapping_mul(3).wrapping_add(23));
        let size_seed = hash01(seed.wrapping_mul(3).wrapping_add(31));
        let opacity_seed = hash01(seed.wrapping_mul(3).wrapping_add(43));

        let drift_x = wind.x * time;
        let drift_z = wind.y * time;
        let x = (x_seed * FIELD_WIDTH + drift_x).rem_euclid(FIELD_WIDTH) - FIELD_WIDTH * 0.5;
        let z = (z_seed * FIELD_DEPTH + drift_z).rem_euclid(FIELD_DEPTH)
            - FIELD_DEPTH * 0.42;
        let y = FIELD_HEIGHT * (0.5 - (y_seed + time * (0.22 + size_seed * 0.10)).fract());
        let center = origin + right * x + forward * z + Vec3::Y * y;
        let distance = camera.translation.distance(center);
        let distance_fade = 1.0 - smoothstep(25.0, 52.0, distance);
        let alpha = intensity * distance_fade * (0.10 + opacity_seed * 0.16);
        let streak_len = 0.12 + size_seed * 0.24;
        let streak_width = 0.006 + size_seed * 0.012;

        let fall = Vec3::new(wind.x * 0.055, -1.0, wind.y * 0.055).normalize();
        let to_camera = (camera.translation - center).normalize_or_zero();
        let mut side = fall.cross(to_camera).normalize_or_zero();
        if side.length_squared() < 0.5 {
            side = right;
        }
        let head = center;
        let tail = center + fall * streak_len;
        let upper = center.lerp(tail, 0.22);
        let lower = center.lerp(tail, 0.78);
        let narrow = streak_width * 0.18;
        let wide = streak_width * 0.5;
        let base = positions.len() as u32;

        positions.extend([
            head.to_array(),
            (upper - side * wide).to_array(),
            (upper + side * wide).to_array(),
            (lower - side * narrow).to_array(),
            (lower + side * narrow).to_array(),
            tail.to_array(),
        ]);
        let normal = side.cross(fall).normalize_or_zero().to_array();
        normals.extend([normal; 6]);
        colors.extend([
            [0.72, 0.82, 0.94, alpha * 0.12],
            [0.76, 0.86, 0.98, alpha * 0.72],
            [0.76, 0.86, 0.98, alpha * 0.72],
            [0.82, 0.90, 1.00, alpha],
            [0.82, 0.90, 1.00, alpha],
            [0.72, 0.82, 0.94, alpha * 0.08],
        ]);
        indices.extend([
            base,
            base + 1,
            base + 2,
            base + 1,
            base + 3,
            base + 4,
            base + 1,
            base + 4,
            base + 2,
            base + 3,
            base + 5,
            base + 4,
        ]);
    }

    (positions, normals, colors, indices)
}

fn hash01(value: u32) -> f32 {
    let mut x = value.wrapping_add(0x9E37_79B9);
    x = (x ^ (x >> 16)).wrapping_mul(0x85EB_CA6B);
    x = (x ^ (x >> 13)).wrapping_mul(0xC2B2_AE35);
    x = x ^ (x >> 16);
    (x as f32) / (u32::MAX as f32)
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
