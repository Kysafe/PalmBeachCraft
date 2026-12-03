use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::render::extract_component::ExtractComponent;
use bevy::render::render_resource::{AsBindGroup, Face, ShaderType};
use bevy::shader::ShaderRef;

use crate::{
    lighting, player::Player, shader_pack::ShaderPackState, weather::WeatherState, AppScreen,
    DayTime, GameSession, RuntimeSettings,
};

#[derive(Component)]
pub struct SkyDome;

#[derive(Component, ExtractComponent, Clone, Copy, Debug, ShaderType, Reflect)]
#[extract_app(bevy::render::RenderApp)]
pub struct SkyUniform {
    pub sun_dir: Vec4,
    pub horizon_color: Vec4,
    pub zenith_color: Vec4,
    pub time: f32,
    pub sun_factor: f32,
    pub storm: f32,
    /// Chwilowy rozbłysk pioruna 0..1.
    pub lightning: f32,
    /// Zawilgocenie podłoża 0..1 (kałuże RT).
    pub wetness: f32,
    /// Intensywność deszczu 0..1 (zmarszczki kałuż).
    pub rain: f32,
    /// 1 gdy aktywny jest renderer Solari RT/PT.
    pub rt_mode: u32,
    pub classic_clouds: u32,
    pub enabled: u32,
    pub profile_level: u32,
    pub effects: u32,
    pub sunshafts_power: f32,
    pub sunshafts_samples: u32,
    pub sunshafts_blur: u32,
    pub cloud_shape: Vec4,
    /// Dedicated Solari RT cloud controls: base, top, density multiplier, wind speed.
    pub rt_cloud_layer: Vec4,
    /// RT cloud controls: max steps, shadow strength, enabled flag, shadow map world extent.
    pub rt_cloud_quality: Vec4,
}

impl Default for SkyUniform {
    fn default() -> Self {
        Self {
            sun_dir: Vec4::new(0.4, 0.8, 0.3, 0.0),
            horizon_color: Vec4::new(0.62, 0.78, 0.94, 1.0),
            zenith_color: Vec4::new(0.24, 0.48, 0.86, 1.0),
            time: 0.0,
            sun_factor: 1.0,
            storm: 0.0,
            lightning: 0.0,
            wetness: 0.0,
            rain: 0.0,
            rt_mode: 0,
            classic_clouds: 0,
            enabled: 1,
            profile_level: 2,
            effects: u32::MAX,
            sunshafts_power: 1.0,
            sunshafts_samples: 8,
            sunshafts_blur: 2,
            cloud_shape: Vec4::new(0.28, 0.28, 1.0, 0.48),
            rt_cloud_layer: Vec4::new(140.0, 220.0, 1.0, 0.7),
            rt_cloud_quality: Vec4::new(24.0, 0.55, 0.0, 512.0),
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
    fn fragment_shader() -> ShaderRef {
        "shaders/sky_shader.wesl".into()
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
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
        uniform: SkyUniform {
            enabled: u32::from(shader_state.enabled),
            profile_level,
            ..default()
        },
        star_map,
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
    day_time: Res<DayTime>,
    weather: Res<WeatherState>,
    session: Res<GameSession>,
    shader_state: Res<ShaderPackState>,
    settings: Res<RuntimeSettings>,
    mut player_query: Query<(&Transform, &mut SkyUniform), (With<Player>, Without<SkyDome>)>,
    mut sky_query: Query<(&mut Transform, &MeshMaterial3d<SkyMaterial>), With<SkyDome>>,
    mut sky_materials: ResMut<Assets<SkyMaterial>>,
    mut storm_level: Local<f32>,
    mut update_accumulator: Local<f32>,
) {
    let _cpu_span = crate::cpu_profile::span("update_sky_dome");
    *update_accumulator += time.delta_secs();
    if *update_accumulator < 1.0 / 30.0 {
        return;
    }
    let update_dt = std::mem::take(&mut *update_accumulator).min(0.1);
    let Ok((mut sky_tf, mat_handle)) = sky_query.single_mut() else {
        return;
    };
    let sun_factor = lighting::day_factor(day_time.0, lighting::DAY_LENGTH_SECS);
    let sun_dir = sun_direction(day_time.0);

    let target_storm = if session.screen == AppScreen::Playing {
        weather.intensity.clamp(0.0, 1.0) * f32::from(settings.0.storm_darkening.min(100)) / 100.0
    } else {
        0.0
    };
    *storm_level += (target_storm - *storm_level) * (1.0 - (-1.6 * update_dt).exp());
    let storm = *storm_level;
    let rt_active = crate::render_engine::rt_active();
    let lightning = if session.screen == AppScreen::Playing {
        weather.lightning()
    } else {
        0.0
    };
    let (horizon, zenith) = sky_colors(sun_factor);
    let h_lin = horizon.to_linear();
    let z_lin = zenith.to_linear();
    let h = Vec3::new(h_lin.red, h_lin.green, h_lin.blue)
        .lerp(Vec3::new(0.105, 0.125, 0.16), storm * 0.68);
    let z = Vec3::new(z_lin.red, z_lin.green, z_lin.blue)
        .lerp(Vec3::new(0.075, 0.09, 0.12), storm * 0.76);
    let (_, _, _, profile_level) = shader_state.profile.extended_params();
    let effects = settings.0.active_shader_effects();
    let uniform = SkyUniform {
        sun_dir: sun_dir.extend(0.0),
        horizon_color: Vec4::new(h.x, h.y, h.z, 1.0),
        zenith_color: Vec4::new(z.x, z.y, z.z, 1.0),
        time: time.elapsed_secs(),
        sun_factor,
        storm,
        lightning,
        wetness: if rt_active { weather.wetness() } else { 0.0 },
        rain: weather.intensity,
        rt_mode: u32::from(rt_active),
        classic_clouds: u32::from(settings.0.classic_clouds),
        enabled: u32::from(effects != 0),
        profile_level,
        effects,
        sunshafts_power: settings.0.sunshafts_multiplier(),
        sunshafts_samples: u32::from(settings.0.sunshafts_samples.clamp(4, 32)),
        sunshafts_blur: u32::from(settings.0.sunshafts_blur.min(3)),
        cloud_shape: Vec4::new(
            f32::from(settings.0.cloud_voronoi.min(100)) / 100.0,
            f32::from(settings.0.cloud_perlin.min(100)) / 100.0,
            (f32::from(settings.0.cloud_density.clamp(25, 200)) / 100.0 * (1.0 + storm * 0.55))
                .clamp(0.25, 2.0),
            (f32::from(settings.0.cloud_density_threshold.clamp(20, 80)) / 100.0 - storm * 0.12)
                .clamp(0.20, 0.80),
        ),
        rt_cloud_layer: Vec4::new(
            f32::from(settings.0.rt_cloud_base),
            f32::from(settings.0.rt_cloud_top),
            f32::from(settings.0.rt_cloud_density) / 100.0,
            f32::from(settings.0.rt_cloud_wind_speed) / 100.0,
        ),
        rt_cloud_quality: Vec4::new(
            f32::from(settings.0.rt_cloud_steps),
            f32::from(settings.0.rt_cloud_shadow_strength) / 100.0,
            if settings.0.rt_clouds_enabled && rt_active && !settings.0.classic_clouds {
                1.0
            } else {
                0.0
            },
            512.0,
        ),
    };

    if let Ok((player_tf, mut camera_sky)) = player_query.single_mut() {
        sky_tf.translation = player_tf.translation;
        *camera_sky = uniform;
    }

    if let Some(mut mat) = sky_materials.get_mut(&mat_handle.0) {
        mat.uniform = uniform;
    }
}
