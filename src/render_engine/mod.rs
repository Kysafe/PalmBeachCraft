//! Vulkan renderer integration. Solari is optional at compile time and at startup.
pub mod bsl_post;
pub mod ffx_vk;
pub mod fsr;
#[cfg(feature = "solari")]
mod solari;

use std::sync::atomic::{AtomicBool, Ordering};
use bevy::{
    anti_alias::{contrast_adaptive_sharpening::ContrastAdaptiveSharpening, smaa::Smaa},
    camera::CameraMainTextureUsages,
    core_pipeline::prepass::{DepthPrepass, MotionVectorPrepass},
    ecs::system::EntityCommands,
    prelude::*,
    render::{
        camera::{MipBias, TemporalJitter},
        render_resource::TextureUsages,
    },
};
use crate::{
    RayTracingConfig,
    settings::{FsrMode, GameSettings},
    shader_pack::ShaderPackState,
};

static RT_ACTIVE: AtomicBool = AtomicBool::new(false);
pub fn rt_active() -> bool {
    RT_ACTIVE.load(Ordering::Relaxed)
}

pub fn fsr_active_for(settings: &GameSettings) -> bool {
    let taa_under_rt = rt_active() && settings.anti_aliasing.eq_ignore_ascii_case("taa");
    !taa_under_rt && settings.fsr_mode_enum() != FsrMode::Off
}

pub struct RenderEnginePlugin;
impl Plugin for RenderEnginePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((bsl_post::BslPostPlugin, fsr::FsrUpscalePlugin))
            .add_systems(
                Update,
                (
                    sync_post_settings.after(crate::ui_hud::options_actions),
                    reset_fsr_temporal_history,
                ),
            );
        #[cfg(feature = "solari")]
        if app.world().resource::<RayTracingConfig>().enabled {
            app.add_plugins(bevy::solari::SolariPlugins)
                .add_systems(
                    PostUpdate,
                    solari::sync_chunks.before(bevy::transform::TransformSystems::Propagate),
                )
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
    let supported = device
        .features()
        .contains(bevy::solari::SolariPlugins::required_wgpu_features());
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
    info!(
        "Renderer: {}",
        if config.enabled {
            "Solari RT"
        } else {
            "raster"
        }
    );
}

pub fn configure_camera(camera: &mut EntityCommands, settings: &GameSettings) {
    let base_strength = if settings.cas_strength.is_finite() {
        settings.cas_strength.clamp(0.0, 1.0)
    } else {
        0.3
    };
    let fsr_mode = settings.fsr_mode_enum();
    #[allow(unused_mut)]
    let mut use_fsr = fsr_mode != FsrMode::Off;
    let aa = settings.anti_aliasing.to_ascii_lowercase();

    // Always allow UAV storage access on main HDR targets on Windows so AMD FSR SDK
    // can be toggled on/off at runtime without reallocating camera target usages.
    #[cfg(target_os = "windows")]
    camera.insert(CameraMainTextureUsages::default().with(TextureUsages::STORAGE_BINDING));

    #[cfg(feature = "solari")]
    if rt_active() {
        camera.insert((
            CameraMainTextureUsages::default().with(TextureUsages::STORAGE_BINDING),
            bevy::solari::prelude::SolariLighting {
                restir: true,
                ..default()
            },
        ));
        if aa == "taa" {
            use_fsr = false;
            camera.insert(bevy::anti_alias::taa::TemporalAntiAliasing::default());
        }
    }

    let ffx_temporal = use_fsr && fsr::ffx_active();

    // When AMD FSR 4.1.2 / 3.1.6 is active, its native HDR RCAS pass handles sharpening,
    // avoiding double-sharpening halos and saving an extra post-process render pass.
    camera.insert(ContrastAdaptiveSharpening {
        sharpening_strength: if ffx_temporal {
            0.0
        } else if use_fsr {
            base_strength.max(0.45)
        } else {
            base_strength
        },
        ..default()
    });

    if use_fsr {
        camera.insert(fsr::FsrUpscale::with_sharpness(
            fsr_mode.scale(),
            base_strength.max(0.42),
        ));
        if ffx_temporal {
            camera.insert((DepthPrepass, MotionVectorPrepass, TemporalJitter::default()));
        }
    }

    if aa == "taa" && !rt_active() && !ffx_temporal {
        warn!("TAA needs Solari or Vulkan FSR; using SMAA for the raster material.");
    }
    if aa != "off" && !(rt_active() && aa == "taa") && !ffx_temporal {
        camera.insert(Smaa::default());
    }
}

fn sync_post_settings(
    mut commands: Commands,
    state: Res<ShaderPackState>,
    settings: Res<crate::RuntimeSettings>,
    mut cameras: Query<(
        Entity,
        &mut bsl_post::BslPostSettings,
        Option<&mut ContrastAdaptiveSharpening>,
        Option<&mut fsr::FsrUpscale>,
        Has<TemporalJitter>,
        Has<Smaa>,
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
    let fsr_mode = settings.0.fsr_mode_enum();
    let use_fsr = fsr_active_for(&settings.0);
    let ffx_temporal = use_fsr && fsr::ffx_active();
    let aa = settings.0.anti_aliasing.to_ascii_lowercase();
    let want_smaa = aa != "off" && !(rt_active() && aa == "taa") && !ffx_temporal;

    for (entity, mut post, cas, fsr, has_jitter, has_smaa) in &mut cameras {
        post.exposure = exposure;
        post.gamma = gamma;
        post.saturation = saturation;
        post.vignette = if state.enabled { 1.06 } else { 0.0 };
        if let Some(mut cas) = cas {
            cas.sharpening_strength = if ffx_temporal {
                0.0
            } else if use_fsr {
                cas_strength.max(0.45)
            } else {
                cas_strength
            };
        }

        let mut ec = commands.entity(entity);

        if use_fsr {
            let scale = fsr_mode.scale();
            let sharpness = cas_strength.max(0.42);
            if let Some(mut existing) = fsr {
                existing.sharpness = sharpness;
                if (existing.scale - scale).abs() > 0.005 {
                    existing.scale = scale;
                    existing.reset = true;
                }
            } else {
                ec.insert(fsr::FsrUpscale::with_sharpness(scale, sharpness));
            }

            if ffx_temporal {
                ec.insert((
                    CameraMainTextureUsages::default().with(TextureUsages::STORAGE_BINDING),
                    DepthPrepass,
                    MotionVectorPrepass,
                ));
                if !has_jitter {
                    ec.insert(TemporalJitter::default());
                }
            } else if !rt_active() {
                ec.remove::<(TemporalJitter, DepthPrepass, MotionVectorPrepass)>();
            }
        } else if fsr.is_some() {
            ec.remove::<(fsr::FsrUpscale, MipBias)>();
            if !rt_active() {
                ec.remove::<(TemporalJitter, DepthPrepass, MotionVectorPrepass)>();
            }
        }

        if want_smaa && !has_smaa {
            ec.insert(Smaa::default());
        } else if !want_smaa && has_smaa {
            ec.remove::<Smaa>();
        }
    }
}

/// Resets FSR temporal accumulation history on world switches, respawns, or camera teleports.
fn reset_fsr_temporal_history(
    session: Res<crate::GameSession>,
    mut last_world: Local<Option<String>>,
    mut last_position: Local<Option<Vec3>>,
    mut cameras: Query<(&Transform, &mut fsr::FsrUpscale)>,
) {
    let world_id = session.active_world.as_ref().map(|w| w.id.clone());
    let world_changed = *last_world != world_id;
    for (transform, mut fsr) in &mut cameras {
        let jumped =
            last_position.is_some_and(|p| p.distance_squared(transform.translation) > 64.0);
        if world_changed || jumped {
            fsr.reset = true;
        }
        *last_position = Some(transform.translation);
    }
    *last_world = world_id;
}

