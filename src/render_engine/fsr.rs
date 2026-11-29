//! PalmBeachFSR — Temporal Super Resolution upscaling plugin for PalmBeach Engine (Bevy 0.20.1).
//!
//! Renders the 3D scene and prepasses at reduced `MainPassResolutionOverride`
//! with Halton (2, 3) subpixel jitter and negative texture `MipBias`, then
//! reconstructs native resolution in `Core3dSystems::EarlyPostProcess` using
//! 5-tap depth-dilated motion vectors, 3x3 YCoCg variance clipping, and a
//! native-resolution temporal history buffer before Bloom, BSL Tonemap, SMAA,
//! and CAS (RCAS sharpening).

use std::collections::HashMap;
use bevy::{
    camera::{Camera3d, MainPassResolutionOverride},
    core_pipeline::{
        prepass::{DepthPrepass, MotionVectorPrepass, ViewPrepassTextures},
        schedule::{Core3d, Core3dSystems},
        FullscreenShader,
    },
    prelude::*,
    render::{
        camera::{ExtractedCamera, MipBias, TemporalJitter},
        render_resource::{
            binding_types::{sampler, texture_2d, texture_depth_2d, uniform_buffer},
            *,
        },
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        sync_world::RenderEntity,
        texture::{CachedTexture, TextureCache},
        view::{prepare_view_targets, ExtractedView, ViewTarget},
        ExtractSchedule, MainWorld, Render, RenderApp, RenderStartup, RenderSystems,
    },
};

#[derive(Component, Clone, Copy, Debug)]
#[require(TemporalJitter, MipBias, DepthPrepass, MotionVectorPrepass)]
pub struct FsrUpscale {
    pub scale: f32,
    pub reset: bool,
}

impl FsrUpscale {
    pub fn new(scale: f32) -> Self {
        Self {
            scale: scale.clamp(0.45, 0.99),
            reset: true,
        }
    }
}

#[derive(ShaderType, Clone, Copy, Debug)]
struct FsrParams {
    render_size: Vec2,
    target_size: Vec2,
    jitter_px: Vec2,
    scale: f32,
    reset: u32,
    mip_bias_hint: f32,
    rcas_boost: f32,
    _pad0: u32,
    _pad1: u32,
}

#[derive(Component)]
struct FsrGpuUniform(UniformBuffer<FsrParams>);

#[derive(Component, Clone, Copy, PartialEq, Eq)]
struct FsrLastSizes {
    target: UVec2,
    render: UVec2,
}

#[derive(Component)]
struct FsrHistoryTextures {
    write: CachedTexture,
    read: CachedTexture,
}

#[derive(Component)]
struct FsrViewPipeline(CachedRenderPipelineId);

#[derive(Resource, Default)]
struct FsrFrameIndex(u32);

#[derive(Resource)]
struct FsrPipeline {
    layout: BindGroupLayoutDescriptor,
    nearest_sampler: Sampler,
    linear_sampler: Sampler,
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
            .init_resource::<FsrFrameIndex>()
            .add_systems(RenderStartup, init_fsr_pipeline)
            .add_systems(ExtractSchedule, extract_fsr)
            .add_systems(
                Render,
                (
                    prepare_fsr_view
                        .in_set(RenderSystems::PrepareViews)
                        .before(prepare_view_targets),
                    prepare_fsr_textures.in_set(RenderSystems::PrepareResources),
                    prepare_fsr_pipeline.in_set(RenderSystems::Prepare),
                ),
            )
            .add_systems(
                Core3d,
                fsr_upscale.in_set(Core3dSystems::EarlyPostProcess),
            );
    }
}

fn halton(mut index: u32, base: u32) -> f32 {
    let mut f = 1.0f32;
    let mut r = 0.0f32;
    while index > 0 {
        f /= base as f32;
        r += f * (index % base) as f32;
        index /= base;
    }
    r - 0.5
}

fn init_fsr_pipeline(
    mut commands: Commands,
    device: Res<RenderDevice>,
    assets: Res<AssetServer>,
    fullscreen: Res<FullscreenShader>,
) {
    let nearest_sampler = device.create_sampler(&SamplerDescriptor {
        label: Some("fsr_nearest_sampler"),
        mag_filter: FilterMode::Nearest,
        min_filter: FilterMode::Nearest,
        ..SamplerDescriptor::default()
    });
    let linear_sampler = device.create_sampler(&SamplerDescriptor {
        label: Some("fsr_linear_sampler"),
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..SamplerDescriptor::default()
    });
    let layout = BindGroupLayoutDescriptor::new(
        "fsr_bind_group_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: true }),
                texture_2d(TextureSampleType::Float { filterable: true }),
                texture_2d(TextureSampleType::Float { filterable: true }),
                texture_depth_2d(),
                sampler(SamplerBindingType::NonFiltering),
                sampler(SamplerBindingType::Filtering),
                uniform_buffer::<FsrParams>(false),
            ),
        ),
    );
    commands.insert_resource(FsrPipeline {
        layout,
        nearest_sampler,
        linear_sampler,
        vertex: fullscreen.to_vertex_state(),
        shader: assets.load("shaders/fsr_upscale.wesl"),
        formats: HashMap::new(),
    });
}

fn extract_fsr(mut commands: Commands, mut main_world: ResMut<MainWorld>) {
    let mut cameras = main_world
        .query_filtered::<(RenderEntity, &Camera, Option<&mut FsrUpscale>), With<Camera3d>>();
    for (render_entity, camera, fsr) in cameras.iter_mut(&mut main_world) {
        let Ok(mut ec) = commands.get_entity(render_entity) else {
            continue;
        };
        if let Some(mut fsr) = fsr {
            if camera.is_active && fsr.scale < 0.999 {
                ec.insert(*fsr);
                fsr.reset = false;
                continue;
            }
        }
        ec.remove::<(
            FsrUpscale,
            MainPassResolutionOverride,
            FsrHistoryTextures,
            FsrViewPipeline,
            FsrGpuUniform,
            FsrLastSizes,
        )>();
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_fsr_view(
    mut commands: Commands,
    mut frame_index: ResMut<FsrFrameIndex>,
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    mut views: Query<(
        Entity,
        &ExtractedCamera,
        &ExtractedView,
        &FsrUpscale,
        Option<&mut TemporalJitter>,
        Option<&mut MipBias>,
        Option<&FsrLastSizes>,
        Option<&mut FsrGpuUniform>,
    )>,
) {
    if !views.is_empty() {
        frame_index.0 = frame_index.0.wrapping_add(1);
    }

    for (entity, camera, view, fsr, jitter, mip_bias, last_sizes, gpu_uniform) in &mut views {
        let target_size = camera
            .physical_target_size
            .unwrap_or_else(|| UVec2::new(view.viewport.z, view.viewport.w));
        if target_size.x < 64 || target_size.y < 64 {
            continue;
        }

        let scale = fsr.scale.clamp(0.45, 0.99);
        let render_w = ((target_size.x as f32 * scale).round() as u32).clamp(64, target_size.x);
        let render_h = ((target_size.y as f32 * scale).round() as u32).clamp(64, target_size.y);
        let render_size = UVec2::new(render_w, render_h);

        let eff_scale = ((render_size.x as f32 / target_size.x as f32)
            + (render_size.y as f32 / target_size.y as f32))
            * 0.5;
        let phase_len = (8.0 / (eff_scale * eff_scale)).ceil().clamp(8.0, 32.0) as u32;
        let halton_idx = (frame_index.0 % phase_len) + 1;
        let jitter_px = Vec2::new(halton(halton_idx, 2), halton(halton_idx, 3));

        let mip_bias_val = -((target_size.x as f32 / render_size.x as f32).log2()) - 0.35;

        if let Some(mut jitter) = jitter {
            jitter.offset = jitter_px;
        } else {
            commands.entity(entity).insert(TemporalJitter { offset: jitter_px });
        }
        if let Some(mut mb) = mip_bias {
            mb.0 = mip_bias_val;
        } else {
            commands.entity(entity).insert(MipBias(mip_bias_val));
        }

        let sizes = FsrLastSizes {
            target: target_size,
            render: render_size,
        };
        let size_changed = last_sizes.map_or(true, |prev| *prev != sizes);
        let reset = u32::from(fsr.reset || size_changed);

        commands
            .entity(entity)
            .insert((MainPassResolutionOverride(render_size), sizes));

        let params = FsrParams {
            render_size: render_size.as_vec2(),
            target_size: target_size.as_vec2(),
            jitter_px,
            scale: eff_scale,
            reset,
            mip_bias_hint: mip_bias_val,
            rcas_boost: 0.45,
            _pad0: 0,
            _pad1: 0,
        };

        if let Some(mut buf) = gpu_uniform {
            buf.0.set(params);
            buf.0.write_buffer(&render_device, &render_queue);
        } else {
            let mut buf = UniformBuffer::from(params);
            buf.set_label(Some("fsr_params_uniform"));
            buf.write_buffer(&render_device, &render_queue);
            commands.entity(entity).insert(FsrGpuUniform(buf));
        }
    }
}

fn prepare_fsr_textures(
    mut commands: Commands,
    mut texture_cache: ResMut<TextureCache>,
    render_device: Res<RenderDevice>,
    frame_index: Res<FsrFrameIndex>,
    cameras: Query<(Entity, &ExtractedView, &ExtractedCamera), With<FsrUpscale>>,
) {
    for (entity, view, camera) in &cameras {
        let Some(target_size) = camera.physical_target_size else {
            continue;
        };
        if target_size.x < 64 || target_size.y < 64 {
            continue;
        }
        let mut desc = TextureDescriptor {
            label: Some("fsr_history_1"),
            size: Extent3d {
                width: target_size.x,
                height: target_size.y,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: view.target_format,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        };
        let h1 = texture_cache.get(&render_device, desc.clone());
        desc.label = Some("fsr_history_2");
        let h2 = texture_cache.get(&render_device, desc);

        let textures = if frame_index.0 % 2 == 0 {
            FsrHistoryTextures { write: h1, read: h2 }
        } else {
            FsrHistoryTextures { write: h2, read: h1 }
        };
        commands.entity(entity).insert(textures);
    }
}

fn prepare_fsr_pipeline(
    mut commands: Commands,
    cache: Res<PipelineCache>,
    mut pipeline: ResMut<FsrPipeline>,
    views: Query<(Entity, &ExtractedView), With<FsrUpscale>>,
) {
    for (entity, view) in &views {
        let format = view.target_format;
        let id = if let Some(&id) = pipeline.formats.get(&format) {
            id
        } else {
            let id = cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("fsr_upscale_pipeline".into()),
                layout: vec![pipeline.layout.clone()],
                vertex: pipeline.vertex.clone(),
                fragment: Some(FragmentState {
                    shader: pipeline.shader.clone(),
                    targets: vec![
                        Some(ColorTargetState {
                            format,
                            blend: None,
                            write_mask: ColorWrites::ALL,
                        }),
                        Some(ColorTargetState {
                            format,
                            blend: None,
                            write_mask: ColorWrites::ALL,
                        }),
                    ],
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

fn fsr_upscale(
    view: ViewQuery<(
        &ExtractedCamera,
        &ViewTarget,
        &FsrHistoryTextures,
        &ViewPrepassTextures,
        &FsrViewPipeline,
        &FsrGpuUniform,
        &Msaa,
    )>,
    pipeline: Option<Res<FsrPipeline>>,
    pipeline_cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (camera, view_target, history, prepass_textures, pipeline_id, gpu_uniform, msaa) =
        view.into_inner();

    if *msaa != Msaa::Off {
        return;
    }

    let Some(pipeline) = pipeline else {
        return;
    };
    let (Some(compiled), Some(mv_tex), Some(depth_tex), Some(params_binding)) = (
        pipeline_cache.get_render_pipeline(pipeline_id.0),
        &prepass_textures.motion_vectors,
        &prepass_textures.depth,
        gpu_uniform.0.binding(),
    ) else {
        return;
    };

    let output = view_target.post_process_write();
    let bind_group = ctx.render_device().create_bind_group(
        "fsr_upscale_bind_group",
        &pipeline_cache.get_bind_group_layout(&pipeline.layout),
        &BindGroupEntries::sequential((
            output.source,
            &history.read.default_view,
            &mv_tex.texture.default_view,
            &depth_tex.texture.default_view,
            &pipeline.nearest_sampler,
            &pipeline.linear_sampler,
            params_binding,
        )),
    );

    let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
        label: Some("fsr_upscale"),
        color_attachments: &[
            Some(RenderPassColorAttachment {
                view: output.destination,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            }),
            Some(RenderPassColorAttachment {
                view: &history.write.default_view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            }),
        ],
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
