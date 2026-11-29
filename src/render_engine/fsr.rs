//! PalmBeachFSR — Fast Single-Pass Spatial Super Resolution (EASU + RCAS)
//! for PalmBeach Engine (Bevy 0.20.1).
//!
//! Renders the 3D main pass at reduced `MainPassResolutionOverride` with negative
//! texture `MipBias` (and NO extra depth/motion prepasses, doubling geometry savings),
//! then reconstructs crisp native resolution in `Core3dSystems::EarlyPostProcess`
//! using edge-adaptive directional filtering (EASU) followed by contrast-adaptive
//! sharpening (RCAS) in luminance-preserving tonemapped space.

use std::collections::HashMap;
use bevy::{
    camera::{Camera3d, MainPassResolutionOverride},
    core_pipeline::{
        schedule::{Core3d, Core3dSystems},
        FullscreenShader,
    },
    prelude::*,
    render::{
        camera::{ExtractedCamera, MipBias},
        render_resource::{
            binding_types::{texture_2d, uniform_buffer},
            *,
        },
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        sync_world::RenderEntity,
        view::{prepare_view_targets, ExtractedView, ViewTarget},
        ExtractSchedule, MainWorld, Render, RenderApp, RenderStartup, RenderSystems,
    },
};

#[derive(Component, Clone, Copy, Debug)]
#[require(MipBias)]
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
    rcas_boost: f32,
    scale: f32,
    _pad0: u32,
    _pad1: u32,
}

#[derive(Component)]
struct FsrGpuUniform(UniformBuffer<FsrParams>);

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
            .add_systems(ExtractSchedule, extract_fsr)
            .add_systems(
                Render,
                (
                    prepare_fsr_view
                        .in_set(RenderSystems::PrepareViews)
                        .before(prepare_view_targets),
                    prepare_fsr_pipeline.in_set(RenderSystems::Prepare),
                ),
            )
            .add_systems(
                Core3d,
                fsr_upscale.in_set(Core3dSystems::EarlyPostProcess),
            );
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
            FsrViewPipeline,
            FsrGpuUniform,
        )>();
    }
}

fn prepare_fsr_view(
    mut commands: Commands,
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    mut views: Query<(
        Entity,
        &ExtractedCamera,
        &ExtractedView,
        &FsrUpscale,
        Option<&mut MipBias>,
        Option<&mut FsrGpuUniform>,
    )>,
) {
    for (entity, camera, view, fsr, mip_bias, gpu_uniform) in &mut views {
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
        let mip_bias_val = -((target_size.x as f32 / render_size.x as f32).log2()) - 0.25;

        if let Some(mut mb) = mip_bias {
            mb.0 = mip_bias_val;
        } else {
            commands.entity(entity).insert(MipBias(mip_bias_val));
        }

        commands
            .entity(entity)
            .insert(MainPassResolutionOverride(render_size));

        // Higher RCAS sharpness boost for lower render scales so edges stay crisp without ringing.
        let rcas_boost = ((1.0 - eff_scale) * 0.75 + 0.24).clamp(0.25, 0.62);

        let params = FsrParams {
            render_size: render_size.as_vec2(),
            target_size: target_size.as_vec2(),
            rcas_boost,
            scale: eff_scale,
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

fn fsr_upscale(
    view: ViewQuery<(
        &ExtractedCamera,
        &ViewTarget,
        &FsrViewPipeline,
        &FsrGpuUniform,
        &Msaa,
    )>,
    pipeline: Option<Res<FsrPipeline>>,
    pipeline_cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (camera, view_target, pipeline_id, gpu_uniform, msaa) = view.into_inner();

    if *msaa != Msaa::Off {
        return;
    }

    let Some(pipeline) = pipeline else {
        return;
    };
    let (Some(compiled), Some(params_binding)) = (
        pipeline_cache.get_render_pipeline(pipeline_id.0),
        gpu_uniform.0.binding(),
    ) else {
        return;
    };

    let output = view_target.post_process_write();
    let bind_group = ctx.render_device().create_bind_group(
        "fsr_spatial_bind_group",
        &pipeline_cache.get_bind_group_layout(&pipeline.layout),
        &BindGroupEntries::sequential((output.source, params_binding)),
    );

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
