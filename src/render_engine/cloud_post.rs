use crate::sky::SkyUniform;
use bevy::{
    core_pipeline::{
        prepass::ViewPrepassTextures,
        schedule::{Core3d, Core3dSystems},
        FullscreenShader,
    },
    prelude::*,
    render::{
        extract_component::{
            ComponentUniforms, DynamicUniformIndex, ExtractComponentPlugin, UniformComponentPlugin,
        },
        render_resource::{
            binding_types::{texture_2d, texture_depth_2d, uniform_buffer},
            *,
        },
        renderer::{RenderContext, RenderDevice, ViewQuery},
        texture::{CachedTexture, TextureCache},
        view::{ExtractedView, ViewTarget, ViewUniform, ViewUniformOffset, ViewUniforms},
        Render, RenderApp, RenderStartup, RenderSystems,
    },
};

const VOLUME_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct CloudComposite;

pub struct CloudPostPlugin;

impl Plugin for CloudPostPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            ExtractComponentPlugin::<SkyUniform>::default(),
            UniformComponentPlugin::<SkyUniform>::default(),
        ));
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render
                .add_systems(RenderStartup, init)
                .add_systems(Render, prepare.in_set(RenderSystems::Prepare))
                .add_systems(
                    Core3d,
                    draw.in_set(CloudComposite)
                        .in_set(Core3dSystems::PostProcess)
                        .after(Core3dSystems::EarlyPostProcess)
                        .before(bevy::post_process::bloom::bloom)
                        .before(bevy::core_pipeline::tonemapping::tonemapping),
                );
        }
    }
}

#[derive(Resource)]
struct CloudPipelines {
    view_layout: BindGroupLayoutDescriptor,
    image_layout: BindGroupLayoutDescriptor,
    integrate: CachedRenderPipelineId,
    composite: std::collections::HashMap<TextureFormat, CachedRenderPipelineId>,
    vertex: VertexState,
    shader: Handle<bevy::shader::Shader>,
}

#[derive(Component)]
struct CloudTarget {
    low: CachedTexture,
    shafts: CachedTexture,
    composite: CachedRenderPipelineId,
}

fn init(
    mut commands: Commands,
    assets: Res<AssetServer>,
    cache: Res<PipelineCache>,
    fullscreen: Res<FullscreenShader>,
) {
    let view_layout = BindGroupLayoutDescriptor::new(
        "cloud view",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_depth_2d(),
                uniform_buffer::<ViewUniform>(true),
                uniform_buffer::<SkyUniform>(true),
            ),
        ),
    );
    let image_layout = BindGroupLayoutDescriptor::new(
        "cloud composite images",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: false }),
                texture_2d(TextureSampleType::Float { filterable: false }),
                texture_2d(TextureSampleType::Float { filterable: false }),
            ),
        ),
    );
    let shader = assets.load("shaders/cloud_post.wesl");
    let vertex = fullscreen.to_vertex_state();
    let integrate = cache.queue_render_pipeline(pipeline(
        "cloud volume integration",
        "integrate",
        vertex.clone(),
        shader.clone(),
        vec![view_layout.clone()],
        &[VOLUME_FORMAT, VOLUME_FORMAT],
    ));
    commands.insert_resource(CloudPipelines {
        view_layout,
        image_layout,
        integrate,
        composite: default(),
        vertex,
        shader,
    });
}

fn pipeline(
    label: &'static str,
    entry: &'static str,
    vertex: VertexState,
    shader: Handle<bevy::shader::Shader>,
    layout: Vec<BindGroupLayoutDescriptor>,
    formats: &[TextureFormat],
) -> RenderPipelineDescriptor {
    RenderPipelineDescriptor {
        label: Some(label.into()),
        layout,
        vertex,
        fragment: Some(FragmentState {
            shader,
            entry_point: Some(entry.into()),
            targets: formats
                .iter()
                .map(|&format| {
                    Some(ColorTargetState {
                        format,
                        blend: None,
                        write_mask: ColorWrites::ALL,
                    })
                })
                .collect(),
            ..default()
        }),
        ..default()
    }
}

fn prepare(
    mut commands: Commands,
    mut pipelines: ResMut<CloudPipelines>,
    cache: Res<PipelineCache>,
    mut textures: ResMut<TextureCache>,
    device: Res<RenderDevice>,
    views: Query<(Entity, &ExtractedView, &SkyUniform, &ViewPrepassTextures)>,
) {
    for (entity, view, settings, prepass) in &views {
        if settings.effects & crate::settings::ShaderEffect::Clouds.bit() == 0
            || settings.profile_level < 1
            || prepass.depth_only_view().is_none()
        {
            commands.entity(entity).remove::<CloudTarget>();
            continue;
        }
        let format = view.target_format;
        let composite = if let Some(&id) = pipelines.composite.get(&format) {
            id
        } else {
            let id = cache.queue_render_pipeline(pipeline(
                "cloud volume upsample",
                "composite",
                pipelines.vertex.clone(),
                pipelines.shader.clone(),
                vec![
                    pipelines.view_layout.clone(),
                    pipelines.image_layout.clone(),
                ],
                &[format],
            ));
            pipelines.composite.insert(format, id);
            id
        };
        let descriptor = TextureDescriptor {
            label: Some("half-resolution cloud volume"),
            size: Extent3d {
                width: prepass.size.width.div_ceil(2).max(1),
                height: prepass.size.height.div_ceil(2).max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: VOLUME_FORMAT,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        };
        let low = textures.get(&device, descriptor.clone());
        let shafts = textures.get(
            &device,
            TextureDescriptor {
                label: Some("half-resolution shafts"),
                ..descriptor
            },
        );
        commands.entity(entity).insert(CloudTarget {
            low,
            shafts,
            composite,
        });
    }
}

fn draw(
    view: ViewQuery<(
        &ViewTarget,
        &ViewPrepassTextures,
        &ViewUniformOffset,
        &DynamicUniformIndex<SkyUniform>,
        &CloudTarget,
    )>,
    pipelines: Res<CloudPipelines>,
    cache: Res<PipelineCache>,
    view_uniforms: Res<ViewUniforms>,
    sky_uniforms: Res<ComponentUniforms<SkyUniform>>,
    mut ctx: RenderContext,
) {
    let (target, prepass, offset, index, cloud) = view.into_inner();
    let (Some(integrate), Some(composite), Some(depth), Some(view_binding), Some(sky_binding)) = (
        cache.get_render_pipeline(pipelines.integrate),
        cache.get_render_pipeline(cloud.composite),
        prepass.depth_only_view(),
        view_uniforms.uniforms.binding(),
        sky_uniforms.uniforms().binding(),
    ) else {
        return;
    };
    let shared = ctx.render_device().create_bind_group(
        "cloud view",
        &cache.get_bind_group_layout(&pipelines.view_layout),
        &BindGroupEntries::sequential((depth, view_binding, sky_binding)),
    );
    let offsets = [offset.offset, index.index()];
    draw_pass(
        &mut ctx,
        "cloud volume integration",
        &[&cloud.low.default_view, &cloud.shafts.default_view],
        integrate,
        &shared,
        &offsets,
        None,
    );
    let output = target.post_process_write();
    let images = ctx.render_device().create_bind_group(
        "cloud composite images",
        &cache.get_bind_group_layout(&pipelines.image_layout),
        &BindGroupEntries::sequential((
            &cloud.low.default_view,
            output.source,
            &cloud.shafts.default_view,
        )),
    );
    draw_pass(
        &mut ctx,
        "cloud volume upsample",
        &[output.destination],
        composite,
        &shared,
        &offsets,
        Some(&images),
    );
}

fn draw_pass(
    ctx: &mut RenderContext,
    label: &'static str,
    views: &[&TextureView],
    pipeline: &RenderPipeline,
    shared: &BindGroup,
    offsets: &[u32],
    images: Option<&BindGroup>,
) {
    let attachments = views
        .iter()
        .map(|&view| {
            Some(RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            })
        })
        .collect::<Vec<_>>();
    let mut pass = ctx
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some(label),
            color_attachments: &attachments,
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, shared, offsets);
    if let Some(images) = images {
        pass.set_bind_group(1, images, &[]);
    }
    pass.draw(0..3, 0..1);
}
