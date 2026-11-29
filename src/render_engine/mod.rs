//! Vulkan renderer integration. Solari is optional at compile time and at startup.
pub mod bsl_post;
#[cfg(feature = "solari")]
mod solari;

use std::sync::atomic::{AtomicBool, Ordering};
use bevy::{
    anti_alias::{contrast_adaptive_sharpening::ContrastAdaptiveSharpening, smaa::Smaa},
    ecs::system::EntityCommands,
    prelude::*,
};
use crate::{RayTracingConfig, settings::GameSettings, shader_pack::ShaderPackState};

static RT_ACTIVE: AtomicBool = AtomicBool::new(false);
pub fn rt_active() -> bool { RT_ACTIVE.load(Ordering::Relaxed) }

pub struct RenderEnginePlugin;
impl Plugin for RenderEnginePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(bsl_post::BslPostPlugin)
            .add_systems(Update, sync_post_settings);
        #[cfg(feature = "solari")]
        if app.world().resource::<RayTracingConfig>().enabled {
            app.add_plugins(bevy::solari::SolariPlugins)
                .add_systems(PostUpdate, solari::sync_chunks.before(bevy::transform::TransformSystems::Propagate))
                .add_systems(Update, solari::reset_camera_history);
        }
    }
}

pub fn initialize(
    mut config: ResMut<RayTracingConfig>,
    #[cfg(feature = "solari")] device: Res<bevy::render::renderer::RenderDevice>,
    mut commands: Commands,
) {
    let requested = config.enabled;
    #[cfg(feature = "solari")]
    let supported = device.features().contains(bevy::solari::SolariPlugins::required_wgpu_features());
    #[cfg(not(feature = "solari"))]
    let supported = false;
    config.enabled = requested && supported;
    RT_ACTIVE.store(config.enabled, Ordering::Relaxed);
    if !config.enabled {
        // Solari's build hook selects deferred globally, even when its finish hook
        // finds an unsupported GPU. Restore the custom forward-material path.
        commands.insert_resource(bevy::pbr::DefaultOpaqueRendererMethod::forward());
    }
    if requested && !supported {
        warn!("Solari unavailable: build with --features solari and use a GPU/backend with ray-query support. Using raster + SMAA.");
    }
    info!("Renderer: {}", if config.enabled { "Solari RT" } else { "raster" });
}

pub fn configure_camera(camera: &mut EntityCommands, settings: &GameSettings) {
    let strength = if settings.cas_strength.is_finite() {
        settings.cas_strength.clamp(0.0, 1.0)
    } else { 0.3 };
    camera.insert(ContrastAdaptiveSharpening {
        sharpening_strength: strength,
        ..default()
    });
    let aa = settings.anti_aliasing.to_ascii_lowercase();
    #[cfg(feature = "solari")]
    if rt_active() {
        use bevy::{camera::CameraMainTextureUsages, render::render_resource::TextureUsages};
        camera.insert((
            CameraMainTextureUsages::default().with(TextureUsages::STORAGE_BINDING),
            bevy::solari::prelude::SolariLighting { restir: true, ..default() },
        ));
        if aa == "taa" {
            camera.insert(bevy::anti_alias::taa::TemporalAntiAliasing::default());
            return;
        }
    }
    if aa == "taa" {
        warn!("TAA needs matching atlas, vegetation and motion-vector prepasses. Using SMAA for the custom raster material.");
    }
    if aa != "off" { camera.insert(Smaa::default()); }
}

fn sync_post_settings(
    state: Res<ShaderPackState>,
    settings: Res<crate::RuntimeSettings>,
    mut cameras: Query<(
        &mut bsl_post::BslPostSettings,
        Option<&mut ContrastAdaptiveSharpening>,
    )>,
) {
    if !state.is_changed() && !settings.is_changed() {
        return;
    }
    let exposure = if settings.0.bsl_exposure.is_finite() {
        settings.0.bsl_exposure.clamp(-6.0, 6.0)
    } else {
        0.0
    };
    let gamma = if settings.0.gamma.is_finite() && settings.0.gamma > 0.0 {
        settings.0.gamma.clamp(0.4, 2.5)
    } else {
        1.0
    };
    let saturation = if settings.0.saturation.is_finite() {
        settings.0.saturation.clamp(0.3, 1.8)
    } else {
        1.0
    };
    let cas_strength = if settings.0.cas_strength.is_finite() {
        settings.0.cas_strength.clamp(0.0, 1.0)
    } else {
        0.3
    };
    for (mut post, cas) in &mut cameras {
        post.exposure = exposure;
        post.gamma = gamma;
        post.saturation = saturation;
        post.vignette = if state.enabled { 1.06 } else { 0.0 };
        if let Some(mut cas) = cas {
            cas.sharpening_strength = cas_strength;
        }
    }
}
