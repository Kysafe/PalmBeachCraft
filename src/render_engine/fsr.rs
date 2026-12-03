//! PalmBeachFSR — AMD FidelityFX SDK v2.4.0 (FSR 4.1.2 / FSR 4 Lite / FSR 3.1.6)
//! temporal/ML upscaler on Windows Vulkan with automatic cross-platform spatial
//! EASU + RCAS fallback on DirectX 12, OpenGL, Linux, and macOS.

use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    OnceLock, RwLock,
};

use bevy::{
    camera::{Camera3d, MainPassResolutionOverride},
    core_pipeline::{
        prepass::ViewPrepassTextures,
        schedule::{Core3d, Core3dSystems},
        FullscreenShader,
    },
    prelude::*,
    render::{
        camera::{ExtractedCamera, MipBias, TemporalJitter},
        render_resource::{
            binding_types::{texture_2d, uniform_buffer},
            *,
        },
        renderer::{RenderAdapterInfo, RenderContext, RenderDevice, RenderQueue, ViewQuery},
        sync_world::RenderEntity,
        view::{prepare_view_targets, ExtractedView, ViewTarget},
        ExtractSchedule, MainWorld, Render, RenderApp, RenderStartup, RenderSystems,
    },
};

#[cfg(target_os = "windows")]
use bevy::{ecs::entity::EntityHashSet, render::renderer::RenderAdapter};

#[cfg(target_os = "windows")]
use super::ffx_vk::{FfxDispatchInputs, FfxVulkanRuntime};

static FSR_FFX_ACTIVE: AtomicBool = AtomicBool::new(false);
// Last successfully encoded path, paired with the setting that produced it.
// Never present an installed/default provider as proof that it rendered a frame.
static FSR_PROVIDER_LABEL: OnceLock<RwLock<Option<(crate::settings::FsrVersion, String)>>> = OnceLock::new();

fn provider_lock() -> &'static RwLock<Option<(crate::settings::FsrVersion, String)>> {
    FSR_PROVIDER_LABEL.get_or_init(|| RwLock::new(None))
}

fn set_provider_label(requested: crate::settings::FsrVersion, label: String) {
    if let Ok(mut guard) = provider_lock().write() {
        if !guard.as_ref().is_some_and(|(version, current)| *version == requested && *current == label) {
            *guard = Some((requested, label));
        }
    }
}

/// Selected version versus the last encoded path for that selection. A change
/// in the main world must not be paired with a stale render-world provider.
pub fn selection_backend_label(requested: crate::settings::FsrVersion) -> String {
    let guard = provider_lock().read().ok();
    let recorded = guard.as_ref().and_then(|g| g.as_ref());
    backend_for_selection(requested, recorded)
}

fn backend_for_selection(
    requested: crate::settings::FsrVersion,
    recorded: Option<&(crate::settings::FsrVersion, String)>,
) -> String {
    match recorded {
        Some((selection, backend)) if *selection == requested => backend.clone(),
        _ => "pending frame".into(),
    }
}

/// Returns `true` when the official signed AMD FidelityFX SDK v2.4.0 Vulkan runtime
/// (`amd_fidelityfx_loader_vk.dll` / `amd_fidelityfx_upscaler_vk.dll`) is active.
pub fn ffx_active() -> bool {
    FSR_FFX_ACTIVE.load(Ordering::Relaxed)
}

/// Human-readable active upscaler backend name for the Video Settings footer and F3 HUD
/// (e.g. `"AMD FSR 4.1.2 (VK)"`, `"AMD FSR 3.1.6 (VK)"`, or `"Spatial EASU+RCAS"`).
pub fn active_backend_label() -> String {
    provider_lock().read().ok()
        .and_then(|g| g.as_ref().map(|(_, label)| label.clone()))
        .unwrap_or_else(|| "pending frame".into())
}

#[derive(Component, Clone, Copy, Debug)]
#[require(MipBias)]
pub struct FsrUpscale {
    pub scale: f32,
    pub sharpness: f32,
    pub temporal_ffx: bool,
    /// Wersja algorytmu (FSR 1–4) — steruje providerem FFX i drabinką przestrzenną.
    pub version: crate::settings::FsrVersion,
    pub reset: bool,
}

impl FsrUpscale {
    #[allow(dead_code)]
    pub fn new(scale: f32) -> Self {
        Self::with_sharpness(scale, 0.45, false, crate::settings::FsrVersion::V2)
    }

    pub fn with_sharpness(
        scale: f32,
        sharpness: f32,
        temporal_ffx: bool,
        version: crate::settings::FsrVersion,
    ) -> Self {
        Self {
            scale: scale.clamp(0.33, 1.0),
            sharpness: sharpness.clamp(0.0, 1.0),
            temporal_ffx,
            version,
            reset: true,
        }
    }
}

#[derive(ShaderType, Clone, Copy, Debug)]
struct FsrParams {
    render_size: Vec2,
    target_size: Vec2,
    rcas_boost: f32,
    scale: f32,
    /// 0 = lekki 4-tap, 1 = pełny EASU, 2 = pass wyostrzający (refine).
    mode: u32,
    refine_taps: u32,
}

#[derive(Component)]
struct FsrGpuUniform {
    main: UniformBuffer<FsrParams>,
    refine: UniformBuffer<FsrParams>,
}

#[derive(Component)]
struct FsrViewPipeline(CachedRenderPipelineId);

#[derive(Resource)]
struct FsrPipeline {
    layout: BindGroupLayoutDescriptor,
    vertex: VertexState,
    shader: Handle<bevy::shader::Shader>,
    formats: HashMap<TextureFormat, CachedRenderPipelineId>,
}

pub struct FsrUpscalePlugin;

impl Plugin for FsrUpscalePlugin {
    fn build(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .add_systems(RenderStartup, init_fsr_pipeline)
            .add_systems(
                ExtractSchedule,
                extract_fsr.after(bevy::render::camera::extract_cameras),
            )
            .add_systems(
                Render,
                (
                    prepare_fsr_view
                        .in_set(RenderSystems::PrepareViews)
                        .before(prepare_view_targets),
                    prepare_fsr_pipeline.in_set(RenderSystems::Prepare),
                ),
            )
            .add_systems(Core3d, fsr_upscale.in_set(Core3dSystems::EarlyPostProcess));

        #[cfg(target_os = "windows")]
        render_app.add_systems(
            ExtractSchedule,
            sync_ffx_contexts
                .after(extract_fsr)
                .after(bevy::render::camera::extract_cameras),
        );
    }

    fn finish(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };

        #[cfg(target_os = "windows")]
        {
            let init_result = {
                let world = render_app.world();
                match (
                    world.get_resource::<RenderDevice>(),
                    world.get_resource::<RenderQueue>(),
                    world.get_resource::<RenderAdapter>(),
                    world.get_resource::<RenderAdapterInfo>(),
                ) {
                    (Some(dev), Some(queue), Some(adapter), Some(info)) => {
                        FfxVulkanRuntime::try_init(dev, queue, adapter, info)
                    }
                    _ => None,
                }
            };

            if let Some((runtime, _label)) = init_result {
                FSR_FFX_ACTIVE.store(true, Ordering::Relaxed);
                render_app.insert_resource(runtime);
                return;
            }
        }

        let backend_dbg = render_app
            .world()
            .get_resource::<RenderAdapterInfo>()
            .map(|i| format!("{:?}", i.backend))
            .unwrap_or_else(|| String::from("Unknown"));
        info!(
            "PalmBeachFSR using cross-platform spatial EASU+RCAS fallback (backend: {})",
            backend_dbg
        );
        FSR_FFX_ACTIVE.store(false, Ordering::Relaxed);
    }
}

fn init_fsr_pipeline(
    mut commands: Commands,
    assets: Res<AssetServer>,
    fullscreen: Res<FullscreenShader>,
) {
    let layout = BindGroupLayoutDescriptor::new(
        "fsr_spatial_bind_group_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: true }),
                uniform_buffer::<FsrParams>(false),
            ),
        ),
    );
    commands.insert_resource(FsrPipeline {
        layout,
        vertex: fullscreen.to_vertex_state(),
        shader: assets.load("shaders/fsr_upscale.wesl"),
        formats: HashMap::new(),
    });
}

fn quantize_render_dim(target: u32, scale: f32) -> u32 {
    // Native AA must retain exact output dimensions, including odd window sizes.
    if scale >= 1.0 {
        return target;
    }
    let raw = (target as f32 * scale).round() as u32;
    let even = raw & !1;
    even.max(64).min(target)
}

fn compute_render_and_target_size(
    camera: &ExtractedCamera,
    view: &ExtractedView,
    fsr: &FsrUpscale,
) -> Option<(UVec2, UVec2)> {
    let target_size = camera
        .physical_target_size
        .unwrap_or_else(|| UVec2::new(view.viewport.z, view.viewport.w));
    if target_size.x < 64 || target_size.y < 64 {
        return None;
    }
    let scale = fsr.scale.clamp(0.33, 1.0);
    let render_size = UVec2::new(
        quantize_render_dim(target_size.x, scale),
        quantize_render_dim(target_size.y, scale),
    );
    Some((render_size, target_size))
}

fn mip_bias_for_sizes(render_size: UVec2, target_size: UVec2, temporal_ffx: bool) -> f32 {
    if temporal_ffx {
        (render_size.x as f32 / target_size.x as f32).log2() - 1.0
    } else {
        -((target_size.x as f32 / render_size.x as f32).log2()) - 0.25
    }
}

fn extract_fsr(mut commands: Commands, mut main_world: ResMut<MainWorld>) {
    let _cpu_span = crate::cpu_profile::span("extract_fsr");
    let ffx_available = ffx_active();
    let mut cameras = main_world
        .query_filtered::<(RenderEntity, &Camera, Option<&mut FsrUpscale>), With<Camera3d>>();
    for (render_entity, camera, fsr) in cameras.iter_mut(&mut main_world) {
        let Ok(mut ec) = commands.get_entity(render_entity) else {
            continue;
        };
        if let Some(mut fsr) = fsr {
            // Aktywny gdy upscaling (<100%) lub Native AA (=100% ale z AA FSR).
            let native_aa_active =
                (fsr.scale - 1.0).abs() < 0.001 && ffx_available && fsr.temporal_ffx;
            if camera.is_active && (fsr.scale < 0.999 || native_aa_active) {
                let mut extracted = *fsr;
                extracted.temporal_ffx &= ffx_available;
                let sized_target = camera
                    .physical_target_size()
                    .or_else(|| camera.physical_viewport_size())
                    .filter(|size| size.x >= 64 && size.y >= 64);
                if let Some(target_size) = sized_target {
                    let scale = extracted.scale.clamp(0.33, 1.0);
                    let render_size = UVec2::new(
                        quantize_render_dim(target_size.x, scale),
                        quantize_render_dim(target_size.y, scale),
                    );
                    let mip_bias =
                        mip_bias_for_sizes(render_size, target_size, extracted.temporal_ffx);
                    ec.insert((
                        extracted,
                        MainPassResolutionOverride(render_size),
                        MipBias(mip_bias),
                    ));
                } else {
                    ec.insert(extracted);
                }
                fsr.reset = false;
                continue;
            }
        }
        ec.remove::<(
            FsrUpscale,
            MainPassResolutionOverride,
            FsrViewPipeline,
            FsrGpuUniform,
        )>();
    }
}

/// Exclusive single-threaded `ExtractSchedule` system that synchronizes AMD FidelityFX Vulkan
/// contexts and drains in-flight GPU work safely before any multi-threaded `Render` systems run.
#[cfg(target_os = "windows")]
fn sync_ffx_contexts(world: &mut World) {
    let _cpu_span = crate::cpu_profile::span("sync_ffx_contexts");
    let Some(runtime) = world.get_resource::<FfxVulkanRuntime>().cloned() else {
        return;
    };

    let mut cam_query = world.query_filtered::<Entity, With<ExtractedCamera>>();
    let live_cameras: EntityHashSet = cam_query.iter(world).collect();

    let mut fsr_query = world.query::<(Entity, &ExtractedCamera, &ExtractedView, &FsrUpscale)>();
    let desired_views: Vec<(Entity, UVec2, UVec2, u64)> = fsr_query
        .iter(world)
        .filter_map(|(entity, camera, view, fsr)| {
            if !fsr.temporal_ffx {
                return None;
            }
            let (render_size, target_size) = compute_render_and_target_size(camera, view, fsr)?;
            // Wymuszenie wersji FSR: V2→2.3.4, V3→3.1.6, V4→4.1.2 (wg nazwy z SDK).
            let wanted_version = runtime.resolve_version_id(fsr.version.ffx_provider());
            Some((entity, render_size, target_size, wanted_version))
        })
        .collect();

    runtime.sync_views(&desired_views, &live_cameras);
}

fn prepare_fsr_view(
    mut commands: Commands,
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    #[cfg(target_os = "windows")] ffx_runtime: Option<Res<FfxVulkanRuntime>>,
    mut views: Query<(
        Entity,
        &ExtractedCamera,
        &ExtractedView,
        &FsrUpscale,
        Option<&mut MipBias>,
        Option<&mut MainPassResolutionOverride>,
        Option<&mut TemporalJitter>,
        Option<&mut FsrGpuUniform>,
    )>,
) {
    let _cpu_span = crate::cpu_profile::span("prepare_fsr_view");
    #[cfg(not(target_os = "windows"))]
    let ffx_enabled = false;
    #[cfg(target_os = "windows")]
    let ffx_enabled = ffx_runtime.is_some();

    for (entity, camera, view, fsr, mip_bias, resolution_override, temporal_jitter, gpu_uniform) in
        &mut views
    {
        let Some((render_size, target_size)) = compute_render_and_target_size(camera, view, fsr)
        else {
            continue;
        };

        let eff_scale = ((render_size.x as f32 / target_size.x as f32)
            + (render_size.y as f32 / target_size.y as f32))
            * 0.5;

        let use_temporal_ffx = ffx_enabled && fsr.temporal_ffx;
        let mip_bias_val = mip_bias_for_sizes(render_size, target_size, use_temporal_ffx);

        if let Some(mut mb) = mip_bias {
            mb.0 = mip_bias_val;
        } else {
            commands.entity(entity).insert(MipBias(mip_bias_val));
        }

        if let Some(mut res_ov) = resolution_override {
            res_ov.0 = render_size;
        } else {
            commands
                .entity(entity)
                .insert(MainPassResolutionOverride(render_size));
        }

        #[cfg(target_os = "windows")]
        {
            // Missing/unavailable provider means spatial rendering, not temporal
            // reconstruction. Never leave a previous provider's jitter on camera.
            let jitter = if use_temporal_ffx {
                ffx_runtime.as_deref()
                    .and_then(|runtime| runtime.prepare_view_jitter(entity, render_size, target_size))
                    .map(|(jitter, _)| jitter)
                    .unwrap_or(Vec2::ZERO)
            } else {
                Vec2::ZERO
            };
            if let Some(mut tj) = temporal_jitter {
                tj.offset = jitter;
            } else if use_temporal_ffx {
                commands.entity(entity).insert(TemporalJitter { offset: jitter });
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = temporal_jitter;

        // Keep spatial fallback uniform up to date for warm-up frames & non-Vulkan backends.
        let rcas_boost = ((1.0 - eff_scale) * 0.75 + 0.24).clamp(0.25, 0.62);
        let params = FsrParams {
            render_size: render_size.as_vec2(),
            target_size: target_size.as_vec2(),
            rcas_boost,
            scale: eff_scale,
            mode: fsr.version.spatial_mode(),
            refine_taps: 0,
        };
        // Drugi pass wyostrzający (FSR 3/4 bez SDK) pracuje już na pełnej rozdzielczości.
        let refine_params = FsrParams {
            render_size: target_size.as_vec2(),
            target_size: target_size.as_vec2(),
            rcas_boost: (rcas_boost + 0.18).min(0.75),
            scale: 1.0,
            mode: 2,
            refine_taps: fsr.version.refine_taps(),
        };

        if let Some(mut buf) = gpu_uniform {
            buf.main.set(params);
            buf.main.write_buffer(&render_device, &render_queue);
            buf.refine.set(refine_params);
            buf.refine.write_buffer(&render_device, &render_queue);
        } else {
            let mut main = UniformBuffer::from(params);
            main.set_label(Some("fsr_params_uniform"));
            main.write_buffer(&render_device, &render_queue);
            let mut refine = UniformBuffer::from(refine_params);
            refine.set_label(Some("fsr_refine_uniform"));
            refine.write_buffer(&render_device, &render_queue);
            commands
                .entity(entity)
                .insert(FsrGpuUniform { main, refine });
        }
    }
}

fn prepare_fsr_pipeline(
    mut commands: Commands,
    cache: Res<PipelineCache>,
    mut pipeline: ResMut<FsrPipeline>,
    views: Query<(Entity, &ExtractedView), With<FsrUpscale>>,
) {
    let _cpu_span = crate::cpu_profile::span("prepare_fsr_pipeline");
    for (entity, view) in &views {
        let format = view.target_format;
        let id = if let Some(&id) = pipeline.formats.get(&format) {
            id
        } else {
            let id = cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("fsr_spatial_upscale_pipeline".into()),
                layout: vec![pipeline.layout.clone()],
                vertex: pipeline.vertex.clone(),
                fragment: Some(FragmentState {
                    shader: pipeline.shader.clone(),
                    targets: vec![Some(ColorTargetState {
                        format,
                        blend: None,
                        write_mask: ColorWrites::ALL,
                    })],
                    ..default()
                }),
                ..default()
            });
            pipeline.formats.insert(format, id);
            id
        };
        commands.entity(entity).insert(FsrViewPipeline(id));
    }
}

#[allow(clippy::too_many_arguments)]
fn fsr_upscale(
    view: ViewQuery<(
        &ExtractedCamera,
        &ExtractedView,
        &FsrUpscale,
        &ViewTarget,
        &FsrViewPipeline,
        &FsrGpuUniform,
        &Msaa,
        Option<&MainPassResolutionOverride>,
        Option<&ViewPrepassTextures>,
    )>,
    #[cfg(target_os = "windows")] ffx_runtime: Option<Res<FfxVulkanRuntime>>,
    #[cfg(target_os = "windows")] render_adapter: Option<Res<RenderAdapter>>,
    #[cfg(target_os = "windows")] time: Option<Res<Time>>,
    pipeline: Option<Res<FsrPipeline>>,
    pipeline_cache: Res<PipelineCache>,
    mut ctx: RenderContext,
    mut last_path: Local<Option<(UVec2, UVec2, &'static str)>>,
) {
    #[cfg(target_os = "windows")]
    let view_entity = view.entity();
    let (
        camera,
        extracted_view,
        fsr,
        view_target,
        pipeline_id,
        gpu_uniform,
        msaa,
        resolution_override,
        prepass_textures,
    ) = view.into_inner();

    if *msaa != Msaa::Off {
        return;
    }

    // Holds an already-acquired `PostProcessWrite` if FFX attempted dispatch and fell back so
    // `ViewTarget::post_process_write()` is never invoked twice on the same view in one frame.
    #[allow(unused_mut)]
    let mut acquired_post_write = None;

    #[cfg(target_os = "windows")]
    if let (true, Some(runtime), Some(adapter), Some(override_res), Some(prepass)) = (
        fsr.temporal_ffx,
        ffx_runtime.as_deref(),
        render_adapter.as_deref(),
        resolution_override,
        prepass_textures,
    ) {
        if let (Some(depth_tex), Some(mv_tex)) = (&prepass.depth, &prepass.motion_vectors) {
            let target_size = camera.physical_target_size.unwrap_or_else(|| {
                UVec2::new(extracted_view.viewport.z, extracted_view.viewport.w)
            });
            let render_size = override_res.0;
            if render_size.x >= 64
                && render_size.y >= 64
                && target_size.x >= render_size.x
                && target_size.y >= render_size.y
                && view_target
                    .main_texture()
                    .usage()
                    .contains(TextureUsages::STORAGE_BINDING)
                && view_target
                    .main_texture_other()
                    .usage()
                    .contains(TextureUsages::STORAGE_BINDING)
                && runtime.begin_frame_dispatch(view_entity, render_size, target_size)
            {
                let post_write = view_target.post_process_write();
                let proj = extracted_view.clip_from_view;
                // Reverse-Z infinite perspective in Bevy: clip_from_view.w_axis.z == z_near,
                // clip_from_view.y_axis.y == 1.0 / tan(fov_y * 0.5).
                let camera_near = proj.w_axis.z.abs().max(0.05);
                let camera_far = f32::MAX;
                let camera_fov_vertical = 2.0 * (1.0 / proj.y_axis.y.abs().max(1e-4)).atan();
                let dt_ms = time
                    .as_deref()
                    .map_or(16.667, |t| (t.delta_secs() * 1000.0).clamp(1.0, 250.0));

                if runtime.dispatch_upscale(
                    &mut ctx,
                    adapter,
                    FfxDispatchInputs {
                        entity: view_entity,
                        color_texture: post_write.source_texture,
                        depth_texture: &depth_tex.texture.texture,
                        motion_vectors_texture: &mv_tex.texture.texture,
                        output_texture: post_write.destination_texture,
                        render_size,
                        upscale_size: target_size,
                        sharpness: fsr.sharpness,
                        frame_time_delta_ms: dt_ms,
                        camera_near,
                        camera_far,
                        camera_fov_vertical,
                        force_reset: fsr.reset,
                    },
                ) {
                    let provider = runtime.view_provider_name(view_entity)
                        .unwrap_or_else(|| "unknown provider".into());
                    let mismatch = fsr.version.ffx_provider()
                        .is_some_and(|wanted| provider.trim() != wanted);
                    set_provider_label(fsr.version, format!(
                        "SDK {provider} (VK){}",
                        if mismatch { " [provider differs from selection]" } else { "" }
                    ));
                    report_fsr_path(
                        &mut last_path,
                        render_size,
                        target_size,
                        "temporal SDK dispatched",
                    );
                    return;
                }
                acquired_post_write = Some(post_write);
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (extracted_view, fsr, resolution_override, prepass_textures);

    let Some(pipeline) = pipeline else {
        return;
    };
    let (Some(compiled), Some(main_binding)) = (
        pipeline_cache.get_render_pipeline(pipeline_id.0),
        gpu_uniform.main.binding(),
    ) else {
        return;
    };

    if let Some((render_size, target_size)) =
        compute_render_and_target_size(camera, extracted_view, fsr)
    {
        report_fsr_path(&mut last_path, render_size, target_size, "spatial fallback");
    }
    let output = acquired_post_write.unwrap_or_else(|| view_target.post_process_write());
    let bind_group = ctx.render_device().create_bind_group(
        "fsr_spatial_bind_group",
        &pipeline_cache.get_bind_group_layout(&pipeline.layout),
        &BindGroupEntries::sequential((output.source, main_binding)),
    );
    {
        let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("fsr_upscale"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: output.destination,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_render_pipeline(compiled);
        pass.set_bind_group(0, &bind_group, &[]);
        if let Some(viewport) = camera.viewport.as_ref() {
            pass.set_camera_viewport(viewport);
        }
        pass.draw(0..3, 0..1);
    }

    set_provider_label(fsr.version, if fsr.version == crate::settings::FsrVersion::V1 {
        "Spatial EASU+RCAS".into()
    } else {
        "Spatial EASU+RCAS [temporal fallback]".into()
    });

    // FSR 3/4 bez SDK: drugi pass wyostrzający (refine) na już powiększonym obrazie.
    if fsr.version.refine_taps() > 0 {
        let Some(refine_binding) = gpu_uniform.refine.binding() else {
            return;
        };
        let out2 = view_target.post_process_write();
        let refine_group = ctx.render_device().create_bind_group(
            "fsr_refine_bind_group",
            &pipeline_cache.get_bind_group_layout(&pipeline.layout),
            &BindGroupEntries::sequential((out2.source, refine_binding)),
        );
        let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("fsr_refine"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: out2.destination,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_render_pipeline(compiled);
        pass.set_bind_group(0, &refine_group, &[]);
        if let Some(viewport) = camera.viewport.as_ref() {
            pass.set_camera_viewport(viewport);
        }
        pass.draw(0..3, 0..1);
    }
}

// Report actual execution, not just the installed provider name. A temporal
// provider can exist while a view falls back due to missing prepass resources.
fn report_fsr_path(
    last: &mut Option<(UVec2, UVec2, &'static str)>,
    render: UVec2,
    output: UVec2,
    path: &'static str,
) {
    if !crate::cpu_profile::enabled() || *last == Some((render, output, path)) {
        return;
    }
    *last = Some((render, output, path));
    crate::cpu_profile::write_line(&format!(
        "[fsr-audit] path={path} render={}x{} output={}x{}",
        render.x, render.y, output.x, output.y
    ));
}

#[cfg(test)]
mod dimension_tests {
    use super::*;

    #[test]
    fn native_preserves_even_and_odd_dimensions() {
        for size in [64, 720, 1377, 1440, 3440] {
            assert_eq!(quantize_render_dim(size, 1.0), size);
        }
    }

    #[test]
    fn native_constructor_does_not_reduce_scale() {
        let fsr = FsrUpscale::with_sharpness(1.0, 0.4, true, crate::settings::FsrVersion::V2);
        assert_eq!(fsr.scale, 1.0);
    }

    #[test]
    fn scaling_changes_actual_extent_and_stays_bounded() {
        assert_eq!(quantize_render_dim(3440, 0.5), 1720);
        assert_eq!(quantize_render_dim(1440, 0.5), 720);
        assert!(quantize_render_dim(3440, 2.0 / 3.0) > quantize_render_dim(3440, 0.5));
        for size in [64, 65, 720, 1377, 3440] {
            for scale in [0.33, 0.5, 2.0 / 3.0, 1.0] {
                let actual = quantize_render_dim(size, scale);
                assert!(actual >= 64 && actual <= size);
            }
        }
    }
}

#[cfg(test)]
mod backend_label_tests {
    use super::*;
    use crate::settings::FsrVersion;

    #[test]
    fn version_change_does_not_reuse_old_provider_label() {
        let old = (FsrVersion::V4, "SDK 4.1.2 (VK)".to_string());
        assert_eq!(backend_for_selection(FsrVersion::V2, Some(&old)), "pending frame");
        assert_eq!(backend_for_selection(FsrVersion::V4, Some(&old)), old.1);
        assert_eq!(backend_for_selection(FsrVersion::V1, None), "pending frame");
    }

    #[test]
    fn fallback_is_not_renamed_to_requested_version() {
        let fallback = (FsrVersion::V2, "SDK 4.1.2 (VK) [provider differs from selection]".to_string());
        assert_eq!(backend_for_selection(FsrVersion::V2, Some(&fallback)), fallback.1);
        let spatial = (FsrVersion::V3, "Spatial EASU+RCAS [temporal fallback]".to_string());
        assert_eq!(backend_for_selection(FsrVersion::V3, Some(&spatial)), spatial.1);
    }
}
