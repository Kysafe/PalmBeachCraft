//! PalmBeach Engine — Vulkan/DX12 renderer integration:
//! - Raster (Forward+ `VoxelMaterial`)
//! - Ultra Performance (plain textured `VoxelMaterial`, no shader effects, no shadows)
//! - Realtime Raytracing (`Solari RT` 2-bounce ReSTIR GI + DI)
//! - Multi-Bounce Pathtracing (`Solari PT` 5-bounce ReSTIR GI + DI)
//! - AMD FidelityFX SDK v2.4.0 (`FSR 4.1.2` / `3.1.6`) + Spatial EASU/RCAS upscaling

mod fsr_context_policy;
pub mod bsl_post;
pub mod cloud_post;
mod rain_exposure;
pub mod environment_textures;
pub mod ffx_vk;
pub mod fsr;
#[cfg(feature = "solari")]
mod solari;

use crate::{
    settings::{FsrMode, FsrVersion, GameSettings, RenderEngineMode, ShaderEffect},
    shader_pack::ShaderPackState,
    RayTracingConfig,
};
use bevy::{
    anti_alias::{contrast_adaptive_sharpening::ContrastAdaptiveSharpening, smaa::Smaa},
    camera::CameraMainTextureUsages,
    core_pipeline::prepass::{DepthPrepass, MotionVectorPrepass},
    core_pipeline::tonemapping::Tonemapping,
    ecs::system::EntityCommands,
    post_process::{bloom::Bloom, dof::{DepthOfField, DepthOfFieldMode}},
    prelude::*,
    render::{
        camera::{MipBias, TemporalJitter},
        render_resource::TextureUsages,
        view::{ColorGrading, ColorGradingGlobal, ColorGradingSection},
    },
};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

static GL_COMPATIBILITY: AtomicBool = AtomicBool::new(false);
static RT_HW_SUPPORTED: AtomicBool = AtomicBool::new(false);
static ANTI_LAG_SUPPORTED: AtomicBool = AtomicBool::new(false);
static ACTIVE_ENGINE_MODE: AtomicU8 = AtomicU8::new(0);

fn encode_mode(mode: RenderEngineMode) -> u8 {
    match mode {
        RenderEngineMode::Raster => 0,
        RenderEngineMode::UltraPerformance => 1,
        RenderEngineMode::Raytracing => 2,
        RenderEngineMode::Pathtracing => 3,
        RenderEngineMode::Overdrive => 4,
    }
}

fn decode_mode(code: u8) -> RenderEngineMode {
    match code {
        1 => RenderEngineMode::UltraPerformance,
        2 => RenderEngineMode::Raytracing,
        3 => RenderEngineMode::Pathtracing,
        4 => RenderEngineMode::Overdrive,
        _ => RenderEngineMode::Raster,
    }
}

/// True when the active GPU + backend support hardware `VK_KHR_ray_query` + BVH acceleration structures.
pub fn rt_hardware_supported() -> bool {
    RT_HW_SUPPORTED.load(Ordering::Relaxed)
}

/// True when Vulkan `VK_AMD_anti_lag` is supported, enabled on the device, and `vkAntiLagUpdateAMD` resolved.
pub fn anti_lag_supported() -> bool {
    ANTI_LAG_SUPPORTED.load(Ordering::Relaxed)
}

/// On OpenGL the compatibility mode is mandatory; don't overwrite the user's saved engine.
pub fn compatibility_backend() -> bool {
    GL_COMPATIBILITY.load(Ordering::Relaxed)
}

/// Current active render engine mode (automatically falls back to `Raster` if hardware RT is unavailable).
pub fn active_mode() -> RenderEngineMode {
    decode_mode(ACTIVE_ENGINE_MODE.load(Ordering::Relaxed))
}

/// True when full Solari deferred GI (`Raytracing` or `Pathtracing`) is active.
pub fn rt_active() -> bool {
    active_mode().uses_solari_gi()
}

/// True when the Ultra Performance mode (no shader effects, no shadows) is active.
pub fn ultra_active() -> bool {
    active_mode() == RenderEngineMode::UltraPerformance
}

/// True when hardware ray tracing is requested (`Solari RT` or `Solari PT`).
pub fn rt_bvh_active() -> bool {
    rt_hardware_supported() && active_mode().uses_raytracing()
}

pub fn sync_atomics_from_settings(settings: &GameSettings) -> RenderEngineMode {
    let hw = rt_hardware_supported();
    let effective_mode = effective_engine_mode(settings.render_engine_mode(), hw);
    ACTIVE_ENGINE_MODE.store(encode_mode(effective_mode), Ordering::Relaxed);
    effective_mode
}

fn effective_engine_mode(requested: RenderEngineMode, hardware_rt: bool) -> RenderEngineMode {
    if requested.uses_raytracing() && !hardware_rt {
        RenderEngineMode::Raster
    } else {
        requested
    }
}

pub(crate) fn lightweight_terrain_for(settings: &GameSettings) -> bool {
    let mode = settings.render_engine_mode();
    mode == RenderEngineMode::UltraPerformance
        || (mode == RenderEngineMode::Raster && settings.lightweight_terrain)
}

pub fn fsr_active_for(settings: &GameSettings) -> bool {
    settings.fsr_mode_enum() != FsrMode::Off
        && settings.render_engine_mode() != RenderEngineMode::UltraPerformance
        && !compatibility_backend()
}

fn camera_color_texture_usages(mode: RenderEngineMode, ffx_temporal: bool) -> CameraMainTextureUsages {
    let usages = CameraMainTextureUsages::default();
    // Solari and the native temporal upscaler write the color target from compute.
    // Raster passes can keep it as a render attachment and sampled texture.
    if !compatibility_backend() && (mode.uses_solari_gi() || ffx_temporal) {
        usages.with(TextureUsages::STORAGE_BINDING)
    } else {
        usages
    }
}

// This is a sum of reported, smoothed scopes, NOT a frame duration. Parent/child
// scopes can overlap and raw SDK commands may not have an independent timestamp.
pub(crate) fn timestamped_gpu_span_ms(diagnostics: &bevy::diagnostic::DiagnosticsStore) -> f64 {
    diagnostics
        .iter()
        .filter(|diagnostic| {
            let path = diagnostic.path().as_str();
            // Some render spans, including Solari scopes, contain nested path segments.
            path.starts_with("render/") && path.ends_with("/elapsed_gpu")
        })
        .filter_map(|diagnostic| diagnostic.smoothed())
        .sum()
}

pub(crate) fn raster_motion_blur(
    settings: &GameSettings,
    mode: RenderEngineMode,
    use_fsr: bool,
) -> bool {
    mode == RenderEngineMode::Raster
        && !use_fsr
        && settings.post_process_preset != crate::settings::PostProcessPreset::Minimal
        && settings.motion_blur_mode() != crate::settings::MotionBlurMode::Off
}

fn needs_depth_prepass(
    settings: &GameSettings,
    mode: RenderEngineMode,
    ffx_temporal: bool,
) -> bool {
    if settings.classic_clouds || mode.uses_solari_gi() || ffx_temporal {
        return true;
    }

    if settings.active_shader_effects() == 0 {
        return false;
    }

    let fsr_active = fsr_active_for(settings);
    settings.shader_effect(ShaderEffect::Clouds)
        || (!fsr_active
            && (settings.shader_effect(ShaderEffect::WaterSsr)
                || settings.shader_effect(ShaderEffect::VolumetricFog)
                || settings.shader_effect(ShaderEffect::DepthOfField)))
}

pub struct RenderEnginePlugin;

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RenderEngineSyncSet;

impl Plugin for RenderEnginePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            cloud_post::CloudPostPlugin,
            fsr::FsrUpscalePlugin,
        ));
        // Opt-in A/B switch for measuring the full-screen BSL display transform.
        // Setting PBC_BSL_POST=0 omits the pass entirely
        // at startup so the benchmark can isolate its cost without live hot-unload.
        if std::env::var("PBC_BSL_POST").as_deref() != Ok("0") {
            app.add_plugins(bsl_post::BslPostPlugin);
        }
        app
        .add_systems(
            Update,
            (
                sync_post_settings
                    .after(crate::ui_hud::options_actions)
                    .in_set(RenderEngineSyncSet),
                reset_fsr_temporal_history,
            ),
        );
        #[cfg(target_os = "windows")]
        {
            app.add_systems(
                Update,
                sync_anti_lag_settings
                    .after(crate::ui_hud::options_actions)
                    .in_set(RenderEngineSyncSet),
            );
            if let Some(extract_app) =
                app.get_sub_app_mut(bevy::render::pipelined_rendering::RenderExtractApp)
            {
                extract_app.add_systems(Main, anti_lag_input_stage);
            } else {
                app.add_systems(First, anti_lag_input_stage);
            }
            if let Some(render_app) = app.get_sub_app_mut(bevy::render::RenderApp) {
                render_app
                    .init_resource::<ffx_vk::AntiLagExtractedFrame>()
                    .add_systems(bevy::render::ExtractSchedule, extract_anti_lag_frame)
                    .add_systems(
                        bevy::render::renderer::RenderGraph,
                        anti_lag_present_stage
                            .in_set(bevy::render::renderer::RenderGraphSystems::Finish),
                    );
            }
        }
        #[cfg(feature = "solari")]
        if app.world().resource::<RayTracingConfig>().allow_hardware_rt {
            app.add_plugins(bevy::solari::SolariPlugins);
            // Keep forward rendering as the default opaque path for `VoxelMaterial` chunks;
            // Solari chunks explicitly opt into `OpaqueRendererMethod::Deferred`.
            app.insert_resource(bevy::pbr::DefaultOpaqueRendererMethod::forward());
            app.add_systems(
                PostUpdate,
                (solari::sync_chunks, solari::sync_rt_scene)
                    .chain()
                    .before(bevy::transform::TransformSystems::Propagate),
            )
            .add_systems(
                Update,
                (
                    solari::reset_camera_history.after(sync_post_settings),
                    solari::sync_held_rt_light.after(crate::player::update_held_torch_light),
                    solari::update_sky_environment_light
                        .after(sync_post_settings)
                        .after(crate::update_day_night),
                ),
            );
        }
    }

    fn finish(&self, app: &mut App) {
        #[cfg(target_os = "windows")]
        {
            let runtime = {
                let Some(render_app) = app.get_sub_app(bevy::render::RenderApp) else {
                    ANTI_LAG_SUPPORTED.store(false, Ordering::Relaxed);
                    return;
                };
                let world = render_app.world();
                match (
                    world.get_resource::<bevy::render::renderer::RenderDevice>(),
                    world.get_resource::<bevy::render::renderer::RenderAdapterInfo>(),
                ) {
                    (Some(device), Some(info)) => ffx_vk::AntiLagRuntime::try_init(
                        device,
                        info,
                        world.get_resource::<bevy::render::renderer::raw_vulkan_init::AdditionalVulkanFeatures>(),
                    ),
                    _ => None,
                }
            };
            if let Some(runtime) = runtime {
                ANTI_LAG_SUPPORTED.store(true, Ordering::Relaxed);
                if let Some(settings) = app.world().get_resource::<crate::RuntimeSettings>() {
                    runtime.set_mode(settings.0.anti_lag_mode());
                }
                app.insert_resource(runtime.clone());
                if let Some(extract_app) =
                    app.get_sub_app_mut(bevy::render::pipelined_rendering::RenderExtractApp)
                {
                    extract_app.insert_resource(runtime.clone());
                }
                if let Some(render_app) = app.get_sub_app_mut(bevy::render::RenderApp) {
                    render_app.insert_resource(runtime);
                }
            } else {
                ANTI_LAG_SUPPORTED.store(false, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn sync_anti_lag_settings(
    settings: Res<crate::RuntimeSettings>,
    runtime: Option<Res<ffx_vk::AntiLagRuntime>>,
) {
    if !settings.is_changed() {
        return;
    }
    if let Some(runtime) = runtime {
        runtime.set_mode(settings.0.anti_lag_mode());
    }
}

#[cfg(target_os = "windows")]
fn anti_lag_input_stage(runtime: Option<Res<ffx_vk::AntiLagRuntime>>) {
    if let Some(runtime) = runtime {
        runtime.update_input_stage();
    }
}

#[cfg(target_os = "windows")]
fn extract_anti_lag_frame(
    runtime: Option<Res<ffx_vk::AntiLagRuntime>>,
    mut extracted: ResMut<ffx_vk::AntiLagExtractedFrame>,
) {
    if let Some(runtime) = runtime {
        *extracted = runtime.take_extracted_frame();
    }
}

#[cfg(target_os = "windows")]
fn anti_lag_present_stage(
    runtime: Option<Res<ffx_vk::AntiLagRuntime>>,
    extracted: Res<ffx_vk::AntiLagExtractedFrame>,
    views: Query<(
        &bevy::render::view::ViewTarget,
        &bevy::render::camera::ExtractedCamera,
    )>,
    windows: Query<(
        bevy::render::sync_world::MainEntity,
        &bevy::render::view::ExtractedWindow,
    )>,
) {
    let Some(runtime) = runtime else {
        return;
    };
    let will_present = windows.iter().any(|(window_entity, window)| {
        window.needs_initial_present
            || views.iter().any(|(view_target, camera)| {
                matches!(
                    camera.target,
                    Some(bevy::camera::NormalizedRenderTarget::Window(w)) if w.entity() == window_entity
                ) && view_target.needs_present()
            })
    });
    if will_present {
        runtime.update_present_stage(*extracted);
    }
}

pub fn initialize(
    mut config: ResMut<RayTracingConfig>,
    settings: Res<crate::RuntimeSettings>,
    adapter: Option<Res<bevy::render::renderer::RenderAdapterInfo>>,
    #[cfg(feature = "solari")] device: Res<bevy::render::renderer::RenderDevice>,
    mut commands: Commands,
) {
    let gl = adapter.is_some_and(|adapter| adapter.backend == wgpu::Backend::Gl);
    GL_COMPATIBILITY.store(gl, Ordering::Relaxed);
    #[cfg(feature = "solari")]
    let supported = !gl && config.allow_hardware_rt
        && device
            .features()
            .contains(bevy::solari::SolariPlugins::required_wgpu_features());
    #[cfg(not(feature = "solari"))]
    let supported = false;

    RT_HW_SUPPORTED.store(supported, Ordering::Relaxed);
    let requested_rt = settings.0.any_rt_requested();
    let effective_mode = sync_atomics_from_settings(&settings.0);
    config.enabled = effective_mode.uses_raytracing();

    commands.insert_resource(bevy::pbr::DefaultOpaqueRendererMethod::forward());

    if requested_rt && !supported {
        warn!(
            "Hardware Raytracing unavailable on this GPU/backend (requires Vulkan or DX12 with ray-query support). Falling back to Raster."
        );
    }
    info!(
        "PalmBeach Engine initialized: mode={}, hw_rt_supported={}, anti_lag_supported={}, fsr={}",
        effective_mode.as_str(),
        supported,
        anti_lag_supported(),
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
    let camera_aa = !ultra_active() && settings.post_process_preset.camera_aa();
    let mode = active_mode();
    let ffx_temporal =
        use_fsr && fsr::ffx_active() && settings.fsr_version_enum() != FsrVersion::V1;

    camera.insert(camera_color_texture_usages(mode, ffx_temporal));
    if needs_depth_prepass(settings, mode, ffx_temporal) {
        camera.insert(DepthPrepass);
    } else {
        camera.remove::<DepthPrepass>();
    }

    #[cfg(feature = "solari")]
    {
        if mode.uses_solari_gi() {
            camera.insert(solari::solari_lighting_for(mode, settings.solari_quality(mode)));
            if camera_aa && aa == "taa" && !use_fsr {
                camera.insert(bevy::anti_alias::taa::TemporalAntiAliasing::default());
            }
        }
    }

    camera.insert(ContrastAdaptiveSharpening {
        sharpening_strength: if ultra_active() || ffx_temporal || !settings.post_process_preset.camera_cas() {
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
            settings.fsr_version_enum(),
        ));
        if ffx_temporal {
            camera.insert((DepthPrepass, MotionVectorPrepass, TemporalJitter::default()));
        }
    }

    if camera_aa && aa == "taa" && !rt_active() && !ffx_temporal {
        warn!("TAA needs Solari or Vulkan FSR; using SMAA for the raster material.");
    }
    if camera_aa && aa != "off" && !(rt_active() && aa == "taa" && !use_fsr) && !ffx_temporal {
        camera.insert(Smaa::default());
    }
}

#[cfg(feature = "solari")]
type RtCameraQueryData = (Option<&'static mut bevy::solari::prelude::SolariLighting>,);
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
        Option<&mut Bloom>,
        Option<&mut Tonemapping>,
        Option<&mut ColorGrading>,
        Option<&mut DepthOfField>,
        Has<TemporalJitter>,
        Has<Smaa>,
        RtCameraQueryData,
    )>,
    mut last_applied_rt: Local<Option<RenderEngineMode>>,
    #[cfg(feature = "solari")] mut mode_transition: Local<Option<(RenderEngineMode, u8)>>,
    #[cfg(feature = "solari")] mut prepass_layout_locked: Local<bool>,
) {
    let _cpu_span = crate::cpu_profile::span("sync_post_settings");
    let requested_mode = effective_engine_mode(settings.0.render_engine_mode(), rt_hardware_supported());
    #[cfg(feature = "solari")]
    let mut hold_prepasses = false;
    #[cfg(feature = "solari")]
    let mut release_prepasses = false;
    #[cfg(feature = "solari")]
    if requested_mode.uses_solari_gi() || active_mode().uses_solari_gi() {
        // Keep the camera view layout stable after Solari has initialized it. Bevy may
        // retain specialized deferred pipelines across engine switches, and removing
        // these components makes their bind-group layout invalid during the transition.
        *prepass_layout_locked = true;
    }
    #[cfg(feature = "solari")]
    if requested_mode != active_mode()
        && (requested_mode.uses_solari_gi() || active_mode().uses_solari_gi())
    {
        let stage = match *mode_transition {
            Some((target, stage)) if target == requested_mode => stage,
            _ => {
                *mode_transition = Some((requested_mode, 0));
                0
            }
        };
        if stage == 0 {
            // Let Bevy create the depth/deferred/motion-vector view textures and bind group
            // before a Solari pipeline starts requesting those bindings.
            for entity in cameras.iter().map(|camera| camera.0) {
                commands.entity(entity).insert((
                    DepthPrepass,
                    MotionVectorPrepass,
                    bevy::core_pipeline::prepass::DeferredPrepass,
                ));
            }
            *mode_transition = Some((requested_mode, 1));
            return;
        }
        if stage == 1 {
            ACTIVE_ENGINE_MODE.store(encode_mode(requested_mode), Ordering::Relaxed);
            hold_prepasses = true;
            *mode_transition = Some((requested_mode, 2));
        } else {
            *mode_transition = None;
            release_prepasses = true;
        }
    }
    #[cfg(feature = "solari")]
    if requested_mode != active_mode()
        && !requested_mode.uses_solari_gi()
        && !active_mode().uses_solari_gi()
    {
        ACTIVE_ENGINE_MODE.store(encode_mode(requested_mode), Ordering::Relaxed);
    }
    #[cfg(not(feature = "solari"))]
    let _ = sync_atomics_from_settings(&settings.0);
    let eff_mode = active_mode();
    let rt_changed = *last_applied_rt != Some(eff_mode);
    #[cfg(feature = "solari")]
    let rt_changed = rt_changed || release_prepasses;
    if !state.is_changed() && !settings.is_changed() && !rt_changed {
        return;
    }
    *last_applied_rt = Some(eff_mode);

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
    let fsr_version = settings.0.fsr_version_enum();
    let use_fsr = fsr_active_for(&settings.0);
    let ffx_temporal = use_fsr && fsr::ffx_active() && fsr_version != FsrVersion::V1;
    let need_depth_prepass = needs_depth_prepass(&settings.0, eff_mode, ffx_temporal);
    let aa = settings.0.anti_aliasing.to_ascii_lowercase();
    let camera_aa = eff_mode != RenderEngineMode::UltraPerformance && settings.0.post_process_preset.camera_aa();
    let want_taa = camera_aa && eff_mode.uses_solari_gi() && aa == "taa" && !use_fsr;
    let want_smaa = camera_aa && aa != "off" && !want_taa && !use_fsr;
    let need_mv_prepass =
        ffx_temporal || eff_mode.uses_solari_gi() || raster_motion_blur(&settings.0, eff_mode, use_fsr);
    let shader_effects = settings.0.active_shader_effects();
    let shaders_on = shader_effects != 0;

    for (entity, mut post, cas, mut fsr, mut bloom, mut tonemapping, mut color_grading,
        mut dof, has_jitter, has_smaa, rt_cam_data) in &mut cameras {
        post.exposure = exposure;
        post.gamma = gamma;
        post.saturation = saturation;
        post.shader_effects = shader_effects;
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
        let rt_active = eff_mode.uses_solari_gi();
        let target_tonemapping = if rt_active {
            match settings.0.rt_fx_tonemapper {
                crate::settings::RtTonemapper::Aces => Tonemapping::AcesFitted,
                crate::settings::RtTonemapper::AgX => Tonemapping::AgX,
            }
        } else {
            Tonemapping::None
        };
        if let Some(current) = tonemapping.as_mut() {
            **current = target_tonemapping;
        } else {
            commands.entity(entity).insert(target_tonemapping);
        }
        if rt_active {
            let target_grade = rt_color_grading(settings.0.rt_fx_color_grade);
            if let Some(current) = color_grading.as_mut() {
                **current = target_grade;
            } else {
                commands.entity(entity).insert(target_grade);
            }
        } else if color_grading.is_some() {
            commands.entity(entity).remove::<ColorGrading>();
        }
        let want_dof = if rt_active {
            settings.0.rt_fx_dof_enabled
        } else {
            !use_fsr
                && state.enabled
                && state.profile.use_dof()
                && settings.0.shader_effect(ShaderEffect::DepthOfField)
        };
        if want_dof {
            let focal_distance = if rt_active { f32::from(settings.0.rt_fx_focus_distance) } else { 28.0 };
            let aperture_f_stops = if rt_active { 16.0 } else { 11.0 };
            let max_circle_of_confusion_diameter = if rt_active { 1.5 } else { 4.0 };
            if let Some(current) = dof.as_mut() {
                if rt_active {
                    current.focal_distance = focal_distance;
                    current.aperture_f_stops = aperture_f_stops;
                    current.max_circle_of_confusion_diameter = max_circle_of_confusion_diameter;
                }
            } else {
                commands.entity(entity).insert(DepthOfField {
                    mode: DepthOfFieldMode::Gaussian,
                    focal_distance,
                    aperture_f_stops,
                    max_circle_of_confusion_diameter,
                    max_depth: 180.0,
                    ..default()
                });
            }
        } else if dof.is_some() {
            commands.entity(entity).remove::<DepthOfField>();
        }
        if let Some(bloom) = bloom.as_mut() {
            bloom.intensity = if rt_active && settings.0.rt_fx_bloom_enabled {
                f32::from(settings.0.rt_fx_bloom_strength) / 100.0
            } else if rt_active {
                0.0
            } else if state.enabled && settings.0.bloom_enabled && eff_mode != RenderEngineMode::UltraPerformance {
                state.profile.params().4
            } else {
                0.0
            };
        }
        if let Some(mut cas) = cas {
            cas.sharpening_strength = if eff_mode == RenderEngineMode::UltraPerformance || ffx_temporal || !settings.0.post_process_preset.camera_cas() {
                0.0
            } else if use_fsr {
                cas_strength.max(0.45)
            } else {
                cas_strength
            };
        }

        let mut ec = commands.entity(entity);
        ec.insert(camera_color_texture_usages(eff_mode, ffx_temporal));

        #[cfg(feature = "solari")]
        {
            let (solari_opt,) = rt_cam_data;
            if eff_mode.uses_solari_gi() {
                let target_solari = solari::solari_lighting_for(eff_mode, settings.0.solari_quality(eff_mode));
                if let Some(mut existing_solari) = solari_opt {
                    if rt_changed || solari::solari_quality_changed(&existing_solari, &target_solari) {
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
            } else if solari_opt.is_some() {
                ec.remove::<(
                    bevy::solari::prelude::SolariLighting,
                    bevy::anti_alias::taa::TemporalAntiAliasing,
                )>();
            }
        }
        #[cfg(not(feature = "solari"))]
        let _ = (eff_mode, rt_cam_data);

        if use_fsr {
            let scale = fsr_mode.scale();
            let sharpness = cas_strength.max(0.42);
            if let Some(existing) = fsr.as_deref_mut() {
                existing.sharpness = sharpness;
                if (existing.scale - scale).abs() > 0.005
                    || existing.temporal_ffx != ffx_temporal
                    || existing.version != fsr_version
                    || rt_changed
                {
                    existing.scale = scale;
                    existing.temporal_ffx = ffx_temporal;
                    existing.version = fsr_version;
                    existing.reset = true;
                }
            } else {
                ec.insert(fsr::FsrUpscale::with_sharpness(
                    scale,
                    sharpness,
                    ffx_temporal,
                    fsr_version,
                ));
            }
        } else if fsr.is_some() {
            ec.remove::<(fsr::FsrUpscale, MipBias)>();
        }

        if need_depth_prepass || hold_prepasses || *prepass_layout_locked {
            ec.insert(DepthPrepass);
        } else {
            ec.remove::<DepthPrepass>();
        }

        if need_mv_prepass || hold_prepasses || *prepass_layout_locked {
            ec.insert(MotionVectorPrepass);
        } else {
            ec.remove::<MotionVectorPrepass>();
        }
        #[cfg(feature = "solari")]
        if hold_prepasses || *prepass_layout_locked {
            ec.insert(bevy::core_pipeline::prepass::DeferredPrepass);
        } else if !eff_mode.uses_solari_gi() {
            ec.remove::<bevy::core_pipeline::prepass::DeferredPrepass>();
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

fn rt_color_grading(preset: crate::settings::RtColorGrade) -> ColorGrading {
    use crate::settings::RtColorGrade::*;
    let (exposure, temperature, tint, saturation, contrast) = match preset {
        Neutral => (0.0, 0.0, 0.0, 1.0, 1.0),
        Warm => (0.0, 0.035, 0.0, 1.04, 1.02),
        Cool => (0.0, -0.035, -0.01, 0.98, 1.02),
        Cinematic => (-0.04, 0.015, 0.0, 0.94, 1.06),
    };
    let global = ColorGradingGlobal {
        exposure,
        temperature,
        tint,
        ..default()
    };
    let section = ColorGradingSection {
        saturation,
        contrast,
        ..default()
    };
    ColorGrading::with_identical_sections(global, section)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_clouds_request_depth_even_without_shader_pack() {
        let mut settings = GameSettings::default();
        settings.shaders_enabled = false;
        assert!(!needs_depth_prepass(&settings, RenderEngineMode::Raster, false));
        settings.classic_clouds = true;
        assert!(needs_depth_prepass(&settings, RenderEngineMode::Raster, false));
        assert!(needs_depth_prepass(&settings, RenderEngineMode::Raytracing, false));
    }

    #[test]
    fn only_ray_tracing_modes_require_hardware_rt() {
        use RenderEngineMode::*;

        assert_eq!(effective_engine_mode(Raster, false), Raster);
        assert_eq!(effective_engine_mode(UltraPerformance, false), UltraPerformance);
        assert_eq!(effective_engine_mode(Raytracing, false), Raster);
        assert_eq!(effective_engine_mode(Pathtracing, false), Raster);
        assert_eq!(effective_engine_mode(Pathtracing, true), Pathtracing);
    }

    #[test]
    fn lite_terrain_is_optional_in_raster_and_required_in_compatibility() {
        let mut settings = GameSettings::default();
        for mode in [
            RenderEngineMode::Raster,
            RenderEngineMode::Raytracing,
            RenderEngineMode::UltraPerformance,
        ] {
            settings.render_engine = mode.as_str().into();
            settings.lightweight_terrain = false;
            assert_eq!(lightweight_terrain_for(&settings), mode == RenderEngineMode::UltraPerformance);
            settings.lightweight_terrain = true;
            assert_eq!(
                lightweight_terrain_for(&settings),
                mode != RenderEngineMode::Raytracing
            );
        }
    }
}
