use crate::sky::SkyUniform;
use super::rain_exposure::RainExposure;
use bevy::{
    core_pipeline::{
        prepass::ViewPrepassTextures,
        schedule::{Core3d, Core3dSystems},
        FullscreenShader,
    },
    prelude::*,
    render::{
        diagnostic::RecordDiagnostics as _,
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
            ExtractComponentPlugin::<RainExposure>::default(),
            UniformComponentPlugin::<RainExposure>::default(),
        ));
        app.add_systems(Update, super::rain_exposure::update_rain_exposure);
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
    temporal_layout: BindGroupLayoutDescriptor,
    integrate: CachedRenderPipelineId,
    shadow_map: CachedRenderPipelineId,
    temporal: CachedRenderPipelineId,
    composite: std::collections::HashMap<TextureFormat, CachedRenderPipelineId>,
    vertex: VertexState,
    shader: Handle<bevy::shader::Shader>,
}

#[derive(Component)]
struct CloudTarget {
    low: CachedTexture,
    shafts: CachedTexture,
    shadow: CachedTexture,
    history_a: CachedTexture,
    history_b: CachedTexture,
    history_index: bool,
    history_valid: bool,
    rt_clouds: bool,
    rt_cloud_signature: [u32; 6],
    size: UVec2,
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
                uniform_buffer::<RainExposure>(true),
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
                texture_2d(TextureSampleType::Float { filterable: false }),
            ),
        ),
    );
    let temporal_layout = BindGroupLayoutDescriptor::new(
        "cloud temporal reproject images",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: false }),
                texture_2d(TextureSampleType::Float { filterable: false }),
                texture_2d(TextureSampleType::Float { filterable: false }),
                texture_2d(TextureSampleType::Float { filterable: false }),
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
    let shadow_map = cache.queue_render_pipeline(pipeline(
        "Solari cloud transmittance shadow map",
        "cloud_shadow_map",
        vertex.clone(),
        shader.clone(),
        vec![view_layout.clone()],
        &[VOLUME_FORMAT],
    ));
    let temporal = cache.queue_render_pipeline(pipeline(
        "Solari cloud temporal reprojection",
        "temporal_reproject",
        vertex.clone(),
        shader.clone(),
        vec![view_layout.clone(), temporal_layout.clone()],
        &[VOLUME_FORMAT],
    ));
    commands.insert_resource(CloudPipelines {
        view_layout,
        image_layout,
        temporal_layout,
        integrate,
        shadow_map,
        temporal,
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
    views: Query<(
        Entity,
        &ExtractedView,
        &SkyUniform,
        &ViewPrepassTextures,
        Option<&CloudTarget>,
    )>,
) {
    for (entity, view, settings, prepass, existing) in &views {
        let rt_clouds = settings.rt_cloud_quality.z > 0.5;
        let rt_puddles = settings.rt_mode != 0 && settings.wetness > 0.01;
        let raster_clouds = settings.effects & crate::settings::ShaderEffect::Clouds.bit() != 0
            && settings.profile_level >= 1;
        // The composite is also used for puddles on wet terrain in RT.
        if (!rt_clouds && !raster_clouds && !rt_puddles && settings.classic_clouds == 0)
            || prepass.depth_only_view().is_none() {
            commands.entity(entity).remove::<CloudTarget>();
            continue;
        }
        let format = view.target_format;
        let half_size = UVec2::new(
            prepass.size.width.div_ceil(2).max(1),
            prepass.size.height.div_ceil(2).max(1),
        );
        let rt_cloud_signature = [
            settings.rt_cloud_layer.x.to_bits(),
            settings.rt_cloud_layer.y.to_bits(),
            settings.rt_cloud_layer.z.to_bits(),
            settings.rt_cloud_layer.w.to_bits(),
            settings.rt_cloud_quality.x.to_bits(),
            settings.rt_cloud_quality.y.to_bits(),
        ];
        let history_is_same_size = existing.is_some_and(|target| {
            target.size == half_size
                && target.rt_clouds == rt_clouds
                && target.rt_cloud_signature == rt_cloud_signature
        });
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
        // Reuse the actual textures, not just the history flags: allocating new
        // ping-pong targets every frame discards the previous frame's history.
        if history_is_same_size && existing.is_some_and(|target| target.composite == composite) {
            continue;
        }
        let descriptor = TextureDescriptor {
            label: Some("half-resolution cloud volume"),
            size: Extent3d {
                width: half_size.x,
                height: half_size.y,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: VOLUME_FORMAT,
            usage: TextureUsages::TEXTURE_BINDING
                | TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::COPY_SRC,
            view_formats: &[],
        };
        let low = textures.get(&device, descriptor.clone());
        let shafts = textures.get(
            &device,
            TextureDescriptor {
                label: Some("half-resolution shafts"),
                ..descriptor.clone()
            },
        );
        let shadow = textures.get(
            &device,
            TextureDescriptor {
                label: Some("Solari cloud transmittance shadow map"),
                size: Extent3d {
                    width: if rt_clouds { 64 } else { 1 },
                    height: if rt_clouds { 64 } else { 1 },
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: VOLUME_FORMAT,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            },
        );
        let history_descriptor = TextureDescriptor {
            label: Some("Solari cloud temporal history"),
            size: if rt_clouds {
                Extent3d {
                    width: half_size.x,
                    height: half_size.y,
                    depth_or_array_layers: 1,
                }
            } else {
                Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                }
            },
            usage: TextureUsages::TEXTURE_BINDING
                | TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::COPY_DST,
            ..descriptor.clone()
        };
        let history_a = textures.get(&device, history_descriptor.clone());
        let history_b = textures.get(&device, history_descriptor);
        commands.entity(entity).insert(CloudTarget {
            low,
            shafts,
            shadow,
            history_a,
            history_b,
            history_index: false,
            history_valid: false,
            rt_clouds,
            rt_cloud_signature,
            size: half_size,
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
        &DynamicUniformIndex<RainExposure>,
        &mut CloudTarget,
    )>,
    pipelines: Res<CloudPipelines>,
    cache: Res<PipelineCache>,
    view_uniforms: Res<ViewUniforms>,
    sky_uniforms: Res<ComponentUniforms<SkyUniform>>,
    rain_uniforms: Res<ComponentUniforms<RainExposure>>,
    mut ctx: RenderContext,
) {
    let (target, prepass, offset, index, rain_index, mut cloud) = view.into_inner();
    let (
        Some(integrate),
        Some(shadow_map),
        Some(temporal),
        Some(composite),
        Some(depth),
        Some(view_binding),
        Some(sky_binding),
        Some(rain_binding),
    ) = (
        cache.get_render_pipeline(pipelines.integrate),
        cache.get_render_pipeline(pipelines.shadow_map),
        cache.get_render_pipeline(pipelines.temporal),
        cache.get_render_pipeline(cloud.composite),
        prepass.depth_only_view(),
        view_uniforms.uniforms.binding(),
        sky_uniforms.uniforms().binding(),
        rain_uniforms.uniforms().binding(),
    )
    else {
        return;
    };
    let shared = ctx.render_device().create_bind_group(
        "cloud view",
        &cache.get_bind_group_layout(&pipelines.view_layout),
        &BindGroupEntries::sequential((depth, view_binding, sky_binding, rain_binding)),
    );
    let offsets = [offset.offset, index.index(), rain_index.index()];
    draw_pass(
        &mut ctx,
        "cloud volume integration",
        &[&cloud.low.default_view, &cloud.shafts.default_view],
        integrate,
        &shared,
        &offsets,
        None,
    );
    if cloud.rt_clouds {
        draw_pass(
            &mut ctx,
            "Solari cloud transmittance shadow map",
            &[&cloud.shadow.default_view],
            shadow_map,
            &shared,
            &offsets,
            None,
        );
    }
    let mut composite_volume = &cloud.low.default_view;
    let mut history_update = None;
    if cloud.rt_clouds {
        if let Some(motion) = prepass.motion_vectors.as_ref() {
            let (previous, next) = if cloud.history_index {
                (&cloud.history_b, &cloud.history_a)
            } else {
                (&cloud.history_a, &cloud.history_b)
            };
            if cloud.history_valid {
                let temporal_images = ctx.render_device().create_bind_group(
                    "cloud temporal history and motion vectors",
                    &cache.get_bind_group_layout(&pipelines.temporal_layout),
                    &BindGroupEntries::sequential((
                        &cloud.low.default_view,
                        &cloud.shadow.default_view,
                        &cloud.shafts.default_view,
                        &cloud.shadow.default_view,
                        &cloud.low.default_view,
                        &previous.default_view,
                        &motion.texture.default_view,
                    )),
                );
                draw_pass(
                    &mut ctx,
                    "Solari cloud temporal reprojection",
                    &[&next.default_view],
                    temporal,
                    &shared,
                    &offsets,
                    Some(&temporal_images),
                );
            } else {
                ctx.command_encoder().copy_texture_to_texture(
                    cloud.low.texture.as_image_copy(),
                    next.texture.as_image_copy(),
                    Extent3d {
                        width: cloud.size.x,
                        height: cloud.size.y,
                        depth_or_array_layers: 1,
                    },
                );
            }
            history_update = Some((!cloud.history_index, true));
            composite_volume = &next.default_view;
        } else {
            history_update = Some((cloud.history_index, false));
        }
    } else if cloud.history_valid {
        history_update = Some((cloud.history_index, false));
    }
    let output = target.post_process_write();
    let images = ctx.render_device().create_bind_group(
        "cloud composite images",
        &cache.get_bind_group_layout(&pipelines.image_layout),
        &BindGroupEntries::sequential((
            composite_volume,
            output.source,
            &cloud.shafts.default_view,
            &cloud.shadow.default_view,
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
    if let Some((history_index, history_valid)) = history_update {
        cloud.history_index = history_index;
        cloud.history_valid = history_valid;
    }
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
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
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
    let timing = diagnostics.time_span(&mut pass, label);
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, shared, offsets);
    if let Some(images) = images {
        pass.set_bind_group(1, images, &[]);
    }
    pass.draw(0..3, 0..1);
    timing.end(&mut pass);
}
