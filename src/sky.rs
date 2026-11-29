use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, Face, ShaderType};
use bevy::shader::ShaderRef;

use crate::{lighting, player::Player, shader_pack::ShaderPackState, DayTime};

#[derive(Component)]
pub struct SkyDome;

#[derive(Component, Clone, Copy, Debug, ShaderType, Reflect, bevy::render::extract_component::ExtractComponent)]
#[extract_app(bevy::render::RenderApp)]
pub struct SkyUniform {
    pub sun_dir: Vec4,
    pub horizon_color: Vec4,
    pub zenith_color: Vec4,
    pub time: f32,
    pub sun_factor: f32,
    pub enabled: u32,
    pub profile_level: u32,
    pub effects: u32,
    pub sunshafts_power: f32,
    pub sunshafts_samples: u32,
    pub sunshafts_blur: u32,
    pub cloud_shape: Vec4,
}

impl Default for SkyUniform {
    fn default() -> Self {
        Self {
            sun_dir: Vec4::new(0.4, 0.8, 0.3, 0.0),
            horizon_color: Vec4::new(0.62, 0.78, 0.94, 1.0),
            zenith_color: Vec4::new(0.24, 0.48, 0.86, 1.0),
            time: 0.0,
            sun_factor: 1.0,
            enabled: 1,
            profile_level: 2,
            effects: u32::MAX,
            sunshafts_power: 1.0,
            sunshafts_samples: 8,
            sunshafts_blur: 2,
            cloud_shape: Vec4::new(0.28, 0.28, 1.0, 0.48),
        }
    }
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct SkyMaterial {
    #[uniform(0)]
    pub uniform: SkyUniform,
    #[texture(1)]
    #[sampler(2)]
    pub star_map: Handle<Image>,
}

impl Material for SkyMaterial {
    fn enable_prepass() -> bool { false }

    fn fragment_shader() -> ShaderRef {
        "shaders/sky_shader.wesl".into()
    }

    fn specialize(
        _pipeline: &bevy::pbr::MaterialPipeline,
        descriptor: &mut bevy::render::render_resource::RenderPipelineDescriptor,
        _layout: &bevy::render::mesh::MeshVertexBufferLayoutRef,
        _key: bevy::pbr::MaterialPipelineKey<Self>,
    ) -> Result<(), bevy::render::render_resource::SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = Some(Face::Front);
        Ok(())
    }
}

pub fn sun_direction(day_time: f32) -> Vec3 {
    let angle = (day_time / lighting::DAY_LENGTH_SECS) * std::f32::consts::TAU;
    Vec3::new(angle.cos(), angle.sin(), 0.25).normalize()
}

pub fn sky_colors(sun_factor: f32) -> (Color, Color) {
    let golden = (1.0 - (sun_factor - 0.55).abs() * 3.5).clamp(0.0, 1.0);

    let day_horizon = Vec3::new(0.62, 0.79, 0.95);
    let night_horizon = Vec3::new(0.04, 0.06, 0.13);
    let golden_horizon = Vec3::new(0.92, 0.56, 0.32);
    let h = night_horizon
        .lerp(day_horizon, sun_factor)
        .lerp(golden_horizon, golden * 0.45);

    let day_zenith = Vec3::new(0.22, 0.46, 0.86);
    let night_zenith = Vec3::new(0.015, 0.025, 0.07);
    let z = night_zenith.lerp(day_zenith, sun_factor);

    (Color::srgb(h.x, h.y, h.z), Color::srgb(z.x, z.y, z.z))
}

pub fn spawn_sky_dome(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    sky_materials: &mut Assets<SkyMaterial>,
    shader_state: &ShaderPackState,
    star_map: Handle<Image>,
) {
    let (_, _, _, profile_level) = shader_state.profile.extended_params();
    let mesh = meshes.add(Sphere::new(850.0).mesh().uv(32, 16));
    let mat = sky_materials.add(SkyMaterial {
        star_map,
        uniform: SkyUniform {
            enabled: u32::from(shader_state.enabled),
            profile_level,
            ..default()
        },
    });
    commands.spawn((
        Mesh3d(mesh),
        MeshMaterial3d(mat),
        Transform::default(),
        SkyDome,
        NotShadowCaster,
    ));
}

pub fn update_sky_dome(
    time: Res<Time>,
    settings: Res<crate::RuntimeSettings>,
    day_time: Res<DayTime>,
    shader_state: Res<ShaderPackState>,
    player_query: Query<&Transform, (With<Player>, Without<SkyDome>)>,
    mut sky_query: Query<(&mut Transform, &MeshMaterial3d<SkyMaterial>), With<SkyDome>>,
    mut sky_materials: ResMut<Assets<SkyMaterial>>,
    mut camera_sky: Query<&mut SkyUniform, With<Player>>,
) {
    let Ok((mut sky_tf, mat_handle)) = sky_query.single_mut() else {
        return;
    };
    if let Ok(player_tf) = player_query.single() {
        sky_tf.translation = player_tf.translation;
    }

    let sun_factor = lighting::day_factor(day_time.0, lighting::DAY_LENGTH_SECS);
    let sun_dir = sun_direction(day_time.0);

    let (horizon, zenith) = sky_colors(sun_factor);
    let h_lin = horizon.to_linear();
    let z_lin = zenith.to_linear();
    let (_, _, _, profile_level) = shader_state.profile.extended_params();

    if let Some(mut mat) = sky_materials.get_mut(&mat_handle.0) {
        mat.uniform.sun_dir = sun_dir.extend(0.0);
        mat.uniform.horizon_color = Vec4::new(h_lin.red, h_lin.green, h_lin.blue, 1.0);
        mat.uniform.zenith_color = Vec4::new(z_lin.red, z_lin.green, z_lin.blue, 1.0);
        mat.uniform.time = time.elapsed_secs();
        mat.uniform.sun_factor = sun_factor;
        mat.uniform.enabled = u32::from(settings.0.active_shader_effects() != 0);
        mat.uniform.profile_level = profile_level;
        mat.uniform.effects = settings.0.active_shader_effects();
        mat.uniform.sunshafts_power = settings.0.sunshafts_multiplier();
        mat.uniform.sunshafts_samples = u32::from(settings.0.sunshafts_samples.clamp(4, 32));
        mat.uniform.sunshafts_blur = u32::from(settings.0.sunshafts_blur.min(3));
        mat.uniform.cloud_shape = Vec4::new(
            f32::from(settings.0.cloud_voronoi.min(100)),
            f32::from(settings.0.cloud_perlin.min(100)),
            f32::from(settings.0.cloud_density.min(200)),
            f32::from(settings.0.cloud_density_threshold.clamp(25, 75)),
        ) / 100.0;
        if let Ok(mut uniform) = camera_sky.single_mut() {
            *uniform = mat.uniform;
        }
    }
}
