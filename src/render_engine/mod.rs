//! PalmBeach Engine — Vulkan/DX12 renderer integration:
//! - Raster (Forward+ `VoxelMaterial`)
//! - RT Shadows Shader (`VK_KHR_ray_query` contact-hardening sun shadows over `VoxelMaterial`)
//! - Realtime Raytracing (`Solari RT` 2-bounce ReSTIR GI + DI)
//! - Multi-Bounce Pathtracing (`Solari PT` 5-bounce ReSTIR GI + DI)
//! - Experimental Hardware Ray-Traced Reflections (Water + Glossy PBR blocks)
//! - AMD FidelityFX SDK v2.4.0 (`FSR 4.1.2` / `3.1.6`) + Spatial EASU/RCAS upscaling

pub mod bsl_post;
pub mod cloud_post;
pub mod environment_textures;
pub mod ffx_vk;
pub mod fsr;
#[cfg(feature = "solari")]
pub mod rt_hybrid;
#[cfg(feature = "solari")]
mod solari;

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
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
    settings::{FsrMode, GameSettings, RenderEngineMode, ShaderEffect},
    shader_pack::ShaderPackState,
    RayTracingConfig,
};

static RT_HW_SUPPORTED: AtomicBool = AtomicBool::new(false);
static ACTIVE_ENGINE_MODE: AtomicU8 = AtomicU8::new(0);
static RT_REFLECTIONS_ACTIVE: AtomicBool = AtomicBool::new(false);

fn encode_mode(mode: RenderEngineMode) -> u8 {
    match mode {
        RenderEngineMode::Raster => 0,
        RenderEngineMode::RtShadows => 1,
        RenderEngineMode::Raytracing => 2,
        RenderEngineMode::Pathtracing => 3,
    }
}

fn decode_mode(code: u8) -> RenderEngineMode {
    match code {
        1 => RenderEngineMode::RtShadows,
        2 => RenderEngineMode::Raytracing,
        3 => RenderEngineMode::Pathtracing,
        _ => RenderEngineMode::Raster,
    }
}

/// True when the active GPU + backend support hardware `VK_KHR_ray_query` + BVH acceleration structures.
pub fn rt_hardware_supported() -> bool {
    RT_HW_SUPPORTED.load(Ordering::Relaxed)
}

/// Current active render engine mode (automatically falls back to `Raster` if hardware RT is unavailable).
pub fn active_mode() -> RenderEngineMode {
    decode_mode(ACTIVE_ENGINE_MODE.load(Ordering::Relaxed))
}

/// True when full Solari deferred GI (`Raytracing` or `Pathtracing`) is active.
pub fn rt_active() -> bool {
    active_mode().uses_solari_gi()
}

/// True when the hardware Ray-Traced Shadows shader mode (`RtShadows`) is active.
pub fn rt_shadows_active() -> bool {
    active_mode() == RenderEngineMode::RtShadows
}

/// True when Experimental Hardware Ray-Traced Reflections are active.
pub fn rt_reflections_active() -> bool {
    RT_REFLECTIONS_ACTIVE.load(Ordering::Relaxed)
}

/// True when any hardware BVH acceleration structure feature is active (`RtShadows`, `Solari RT`, `Solari PT`, or `RT Reflections`).
pub fn rt_bvh_active() -> bool {
    rt_hardware_supported() && (active_mode().uses_raytracing() || rt_reflections_active())
}

pub fn sync_atomics_from_settings(settings: &GameSettings) -> (RenderEngineMode, bool) {
    let hw = rt_hardware_supported();
    let effective_mode = if hw {
        settings.render_engine_mode()
    } else {
        RenderEngineMode::Raster
    };
    let effective_refl = hw && settings.rt_reflections;
    ACTIVE_ENGINE_MODE.store(encode_mode(effective_mode), Ordering::Relaxed);
    RT_REFLECTIONS_ACTIVE.store(effective_refl, Ordering::Relaxed);
    (effective_mode, effective_refl)
}

pub fn fsr_active_for(settings: &GameSettings) -> bool {
    settings.fsr_mode_enum() != FsrMode::Off
}

pub struct RenderEnginePlugin;
impl Plugin for RenderEnginePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            bsl_post::BslPostPlugin,
            cloud_post::CloudPostPlugin,
            fsr::FsrUpscalePlugin,
        ))
        .add_systems(
                Update,
                (
                    sync_post_settings.after(crate::ui_hud::options_actions),
                    reset_fsr_temporal_history,
                ),
            );
        #[cfg(feature = "solari")]
        if app.world().resource::<RayTracingConfig>().allow_hardware_rt {
            app.add_plugins(bevy::solari::SolariPlugins);
            // Keep forward rendering as the default opaque path for `VoxelMaterial` chunks;
            // Solari chunks explicitly opt into `OpaqueRendererMethod::Deferred`.
            app.insert_resource(bevy::pbr::DefaultOpaqueRendererMethod::forward());
            app.add_plugins(rt_hybrid::RtHybridPlugin)
                .add_systems(
                    PostUpdate,
                    solari::sync_chunks.before(bevy::transform::TransformSystems::Propagate),
                )
                .add_systems(
                    Update,
                    (
                        solari::reset_camera_history,
                        update_rt_hybrid_camera.after(sync_post_settings),
                    ),
                );
        }
    }
}

pub fn initialize(
    mut config: ResMut<RayTracingConfig>,
    settings: Res<crate::RuntimeSettings>,
    #[cfg(feature = "solari")] device: Res<bevy::render::renderer::RenderDevice>,
    mut commands: Commands,
) {
    #[cfg(feature = "solari")]
    let supported = config.allow_hardware_rt
        && device
            .features()
            .contains(bevy::solari::SolariPlugins::required_wgpu_features());
    #[cfg(not(feature = "solari"))]
    let supported = false;

    RT_HW_SUPPORTED.store(supported, Ordering::Relaxed);
    let requested_rt = settings.0.any_rt_requested();
    let (effective_mode, effective_refl) = sync_atomics_from_settings(&settings.0);
    config.enabled = effective_mode.uses_raytracing() || effective_refl;

    commands.insert_resource(bevy::pbr::DefaultOpaqueRendererMethod::forward());

    if requested_rt && !supported {
        warn!(
            "Hardware Raytracing unavailable on this GPU/backend (requires Vulkan or DX12 with ray-query support). Falling back to Raster."
        );
    }
    info!(
        "PalmBeach Engine initialized: mode={}, rt_reflections={}, hw_rt_supported={}, fsr={}",
        effective_mode.as_str(),
        effective_refl,
        supported,
        settings.0.fsr_mode_enum().as_str()
    );
}

pub fn configure_camera(camera: &mut EntityCommands, settings: &GameSettings) {
    let base_strength = if settings.cas_strength.is_finite() {
        settings.cas_strength.clamp(0.0, 1.0)
    } else {
        0.3
    };
    let fsr_mode = settings.fsr_mode_enum();
    let use_fsr = fsr_active_for(settings);
    let aa = settings.anti_aliasing.to_ascii_lowercase();

    // Always allow UAV storage access on main HDR targets and keep `DepthPrepass`
    // active for Volumetric Clouds, Water SSR, AMD FSR SDK, and Hardware RT passes.
    camera.insert((
        DepthPrepass,
        CameraMainTextureUsages::default().with(TextureUsages::STORAGE_BINDING),
    ));

    #[cfg(feature = "solari")]
    {
        let mode = active_mode();
        if mode.uses_solari_gi() {
            camera.insert(solari::solari_lighting_for(mode));
            if aa == "taa" && !use_fsr {
                camera.insert(bevy::anti_alias::taa::TemporalAntiAliasing::default());
            }
        }
        if rt_shadows_active() || rt_reflections_active() {
            camera.insert((
                DepthPrepass,
                rt_hybrid::RtHybridSettings {
                    rt_shadows_enabled: rt_shadows_active() && settings.shadows_enabled,
                    rt_reflections_enabled: rt_reflections_active(),
                    solari_gi_active: mode.uses_solari_gi(),
                    ..default()
                },
            ));
        }
    }

    let ffx_temporal = use_fsr && rt_active() && fsr::ffx_active();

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
            ffx_temporal,
        ));
        if ffx_temporal {
            camera.insert((DepthPrepass, MotionVectorPrepass, TemporalJitter::default()));
        }
    }

    if aa == "taa" && !rt_active() && !ffx_temporal {
        warn!("TAA needs Solari or Vulkan FSR; using SMAA for the raster material.");
    }
    if aa != "off" && !(rt_active() && aa == "taa" && !use_fsr) && !ffx_temporal {
        camera.insert(Smaa::default());
    }
}

#[cfg(feature = "solari")]
type RtCameraQueryData = (
    Option<&'static mut bevy::solari::prelude::SolariLighting>,
    Option<&'static mut rt_hybrid::RtHybridSettings>,
);
#[cfg(not(feature = "solari"))]
type RtCameraQueryData = ();

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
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
        RtCameraQueryData,
    )>,
    mut last_applied_rt: Local<Option<(RenderEngineMode, bool)>>,
) {
    let desired_rt = sync_atomics_from_settings(&settings.0);
    let rt_changed = *last_applied_rt != Some(desired_rt);
    if !state.is_changed() && !settings.is_changed() && !rt_changed {
        return;
    }
    *last_applied_rt = Some(desired_rt);

    let (eff_mode, eff_refl) = desired_rt;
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
    let ffx_temporal = use_fsr && eff_mode.uses_solari_gi() && fsr::ffx_active();
    let aa = settings.0.anti_aliasing.to_ascii_lowercase();
    let want_taa = eff_mode.uses_solari_gi() && aa == "taa" && !use_fsr;
    let want_smaa = aa != "off" && !want_taa && !ffx_temporal;
    let need_hybrid_pass = eff_mode == RenderEngineMode::RtShadows || eff_refl;
    let need_mv_prepass = ffx_temporal || eff_mode.uses_solari_gi();
    let shaders_on = settings.0.active_shader_effects() != 0;

    for (entity, mut post, cas, mut fsr, has_jitter, has_smaa, rt_cam_data) in &mut cameras {
        post.exposure = exposure;
        post.gamma = gamma;
        post.saturation = saturation;
        post.vignette = if shaders_on && settings.0.shader_effect(ShaderEffect::Vignette) {
            1.06
        } else {
            0.0
        };
        post.lens_flare = if shaders_on && settings.0.shader_effect(ShaderEffect::LensFlare) {
            1.0
        } else {
            0.0
        };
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
        ec.insert(CameraMainTextureUsages::default().with(TextureUsages::STORAGE_BINDING));

        #[cfg(feature = "solari")]
        {
            let (solari_opt, hybrid_opt) = rt_cam_data;
            if eff_mode.uses_solari_gi() {
                let target_solari = solari::solari_lighting_for(eff_mode);
                if let Some(mut existing_solari) = solari_opt {
                    if existing_solari.max_bounces != target_solari.max_bounces || rt_changed {
                        *existing_solari = target_solari;
                    }
                } else {
                    ec.insert(target_solari);
                }
                if want_taa {
                    ec.insert(bevy::anti_alias::taa::TemporalAntiAliasing::default());
                } else {
                    ec.remove::<bevy::anti_alias::taa::TemporalAntiAliasing>();
                }
            } else {
                if solari_opt.is_some() {
                    ec.remove::<(
                        bevy::solari::prelude::SolariLighting,
                        bevy::core_pipeline::prepass::DeferredPrepass,
                        bevy::anti_alias::taa::TemporalAntiAliasing,
                    )>();
                }
            }

            if need_hybrid_pass {
                let want_shadows =
                    eff_mode == RenderEngineMode::RtShadows && settings.0.shadows_enabled;
                if let Some(mut existing_hybrid) = hybrid_opt {
                    existing_hybrid.rt_shadows_enabled = want_shadows;
                    existing_hybrid.rt_reflections_enabled = eff_refl;
                    existing_hybrid.solari_gi_active = eff_mode.uses_solari_gi();
                } else {
                    ec.insert(rt_hybrid::RtHybridSettings {
                        rt_shadows_enabled: want_shadows,
                        rt_reflections_enabled: eff_refl,
                        solari_gi_active: eff_mode.uses_solari_gi(),
                        ..default()
                    });
                }
            } else if hybrid_opt.is_some() {
                ec.remove::<rt_hybrid::RtHybridSettings>();
            }
        }
        #[cfg(not(feature = "solari"))]
        let _ = (eff_mode, eff_refl, need_hybrid_pass, rt_cam_data);

        if use_fsr {
            let scale = fsr_mode.scale();
            let sharpness = cas_strength.max(0.42);
            if let Some(existing) = fsr.as_deref_mut() {
                existing.sharpness = sharpness;
                if (existing.scale - scale).abs() > 0.005
                    || existing.temporal_ffx != ffx_temporal
                    || rt_changed
                {
                    existing.scale = scale;
                    existing.temporal_ffx = ffx_temporal;
                    existing.reset = true;
                }
            } else {
                ec.insert(fsr::FsrUpscale::with_sharpness(
                    scale,
                    sharpness,
                    ffx_temporal,
                ));
            }
        } else if fsr.is_some() {
            ec.remove::<(fsr::FsrUpscale, MipBias)>();
        }

        ec.insert(DepthPrepass);

        if need_mv_prepass {
            ec.insert(MotionVectorPrepass);
        } else {
            ec.remove::<MotionVectorPrepass>();
        }

        if ffx_temporal || want_taa {
            if !has_jitter {
                ec.insert(TemporalJitter::default());
            }
        } else if has_jitter {
            ec.remove::<TemporalJitter>();
        }

        if want_smaa && !has_smaa {
            ec.insert(Smaa::default());
        } else if !want_smaa && has_smaa {
            ec.remove::<Smaa>();
        }
    }
}

#[cfg(feature = "solari")]
fn update_rt_hybrid_camera(
    time: Res<Time>,
    day_time: Res<crate::DayTime>,
    session: Res<crate::GameSession>,
    settings: Res<crate::RuntimeSettings>,
    mut frame_counter: Local<u32>,
    mut cameras: Query<&mut rt_hybrid::RtHybridSettings, With<Camera3d>>,
) {
    *frame_counter = frame_counter.wrapping_add(1);
    let in_menu = session.screen != crate::AppScreen::Playing;
    let effective_day_t = if in_menu { 1080.0 } else { day_time.0 };
    let sun_factor = crate::lighting::day_factor(effective_day_t, crate::lighting::DAY_LENGTH_SECS);
    let raw_sun_dir = crate::sky::sun_direction(effective_day_t);
    let (mut horizon_col, zenith_col) = crate::sky::sky_colors(sun_factor);
    if in_menu {
        horizon_col = Color::srgb(0.022, 0.032, 0.072);
    }
    let golden = (1.0 - (sun_factor - 0.55).abs() * 3.5).clamp(0.0, 1.0);
    let sun_col = Color::srgb(
        1.0,
        (0.86 + 0.14 * sun_factor) - golden * 0.14,
        (0.72 + 0.28 * sun_factor) - golden * 0.28,
    );

    let light_dir = if in_menu {
        Vec3::new(-0.35, 0.72, -0.59).normalize()
    } else if raw_sun_dir.y > 0.0 {
        raw_sun_dir.normalize_or_zero()
    } else {
        Vec3::new(-raw_sun_dir.x, (-raw_sun_dir.y).max(0.28), -raw_sun_dir.z).normalize_or_zero()
    };

    let sun_shadow_strength = if in_menu {
        0.58
    } else if raw_sun_dir.y > 0.0 {
        let horizon_fade = (raw_sun_dir.y / 0.16).clamp(0.0, 1.0);
        (0.84 * horizon_fade * (0.35 + 0.65 * sun_factor)).clamp(0.0, 0.86)
    } else {
        let moon_fade = ((-raw_sun_dir.y) / 0.22).clamp(0.0, 1.0);
        0.22 * moon_fade
    };

    let sun_lin = if in_menu || raw_sun_dir.y <= 0.0 {
        Color::srgb(0.55, 0.68, 0.96).to_linear()
    } else {
        sun_col.to_linear()
    };
    let zenith_lin = zenith_col.to_linear();
    let horizon_lin = horizon_col.to_linear();
    let fog_end = if in_menu {
        64.0
    } else {
        (f32::from(settings.0.render_distance.clamp(2, 32)) * 16.0 * 0.96).max(48.0)
    };

    let mode = active_mode();
    let want_shadows = mode == RenderEngineMode::RtShadows && settings.0.shadows_enabled;
    let want_refl = rt_reflections_active();
    let solari_gi = mode.uses_solari_gi();
    let elapsed = time.elapsed_secs();

    for mut rt in &mut cameras {
        rt.sun_dir = light_dir;
        rt.sun_factor = if in_menu { 0.72 } else { sun_factor };
        rt.sun_color = Vec3::new(sun_lin.red, sun_lin.green, sun_lin.blue);
        rt.sun_shadow_strength = sun_shadow_strength;
        rt.sky_zenith = Vec3::new(zenith_lin.red, zenith_lin.green, zenith_lin.blue);
        rt.elapsed_time = elapsed;
        rt.sky_horizon = Vec3::new(horizon_lin.red, horizon_lin.green, horizon_lin.blue);
        rt.fog_end = fog_end;
        rt.rt_shadows_enabled = want_shadows;
        rt.rt_reflections_enabled = want_refl;
        rt.solari_gi_active = solari_gi;
        rt.frame_index = *frame_counter;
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
