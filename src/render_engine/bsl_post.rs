//! BSL display transform, after bloom and before Bevy's display pass / SMAA / CAS.
use bevy::{
    core_pipeline::{
        schedule::{Core3d, Core3dSystems},
        FullscreenShader,
    },
    prelude::*,
    render::{
        diagnostic::RecordDiagnostics as _,
        extract_component::{
            ComponentUniforms, DynamicUniformIndex, ExtractComponent, ExtractComponentPlugin,
            UniformComponentPlugin,
        },
        render_resource::{
            binding_types::{sampler, texture_2d, uniform_buffer},
            *,
        },
        renderer::{RenderContext, RenderDevice, ViewQuery},
        view::{ExtractedView, ViewTarget},
        Render, RenderApp, RenderStartup, RenderSystems,
    },
};

#[derive(Component, Clone, Copy, ExtractComponent, ShaderType)]
#[extract_app(RenderApp)]
pub struct BslPostSettings {
    pub exposure: f32,
    pub vignette: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub gamma: f32,
    pub underwater: f32,
    pub lens_flare: f32,
    pub rain_intensity: f32,
    pub rain_overdrive: f32,
    pub rain_time: f32,
    pub shader_effects: u32,
    pub _pad3: f32,
}
impl Default for BslPostSettings {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            vignette: 1.06,
            saturation: 1.0,
            vibrance: 1.0,
            gamma: 1.0,
            underwater: 0.0,
            lens_flare: 0.0,
            rain_intensity: 0.0,
            rain_overdrive: 0.0,
            rain_time: 0.0,
            shader_effects: 0,
            _pad3: 0.0,
        }
    }
}
impl BslPostSettings {
    fn needs_display_pass(&self) -> bool {
        self.shader_effects != 0
            || self.exposure != 0.0
            || self.gamma != 1.0
            || self.saturation != 1.0
    }
}
pub struct BslPostPlugin;
impl Plugin for BslPostPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            ExtractComponentPlugin::<BslPostSettings>::default(),
            UniformComponentPlugin::<BslPostSettings>::default(),
        ));
        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render
            .add_systems(RenderStartup, init)
            .add_systems(Render, prepare.in_set(RenderSystems::Prepare))
            .add_systems(
                Core3d,
                draw.after(Core3dSystems::EarlyPostProcess)
                    .after(super::cloud_post::CloudComposite)
                    .after(bevy::post_process::bloom::bloom)
                    .before(bevy::core_pipeline::tonemapping::tonemapping)
                    .before(bevy::anti_alias::smaa::smaa)
                    .before(bevy::anti_alias::contrast_adaptive_sharpening::cas)
                    .in_set(Core3dSystems::PostProcess),
            );
    }
}
#[derive(Resource)]
struct BslPipeline {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    vertex: VertexState,
    shader: Handle<bevy::shader::Shader>,
    formats: std::collections::HashMap<TextureFormat, CachedRenderPipelineId>,
}
#[derive(Component)]
struct BslViewPipeline(CachedRenderPipelineId);
fn init(
    mut commands: Commands,
    device: Res<RenderDevice>,
    assets: Res<AssetServer>,
    fullscreen: Res<FullscreenShader>,
) {
    commands.insert_resource(BslPipeline {
        layout: BindGroupLayoutDescriptor::new(
            "bsl post",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    texture_2d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    uniform_buffer::<BslPostSettings>(true),
                ),
            ),
        ),
        sampler: device.create_sampler(&SamplerDescriptor::default()),
        vertex: fullscreen.to_vertex_state(),
        shader: assets.load("shaders/bsl_post.wesl"),
        formats: default(),
    });
}
fn prepare(
    mut commands: Commands,
    mut pipeline: ResMut<BslPipeline>,
    cache: Res<PipelineCache>,
    views: Query<(Entity, &ExtractedView, &BslPostSettings, Option<&BslViewPipeline>)>,
) {
    // Solari produces a different HDR distribution than the raster path. Applying the BSL
    // display curve to it both alters the RT image and adds a full-resolution pass; leave the
    // Solari output to the camera's normal display transform instead.
    if super::rt_active() || super::compatibility_backend() {
        return;
    }
    for (entity, view, settings, current) in &views {
        if !settings.needs_display_pass() {
            continue;
        }
        let format = view.target_format;
        let id = if let Some(id) = pipeline.formats.get(&format) {
            *id
        } else {
            let id = cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("BSL display transform".into()),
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
        if !current.is_some_and(|current| current.0 == id) {
            commands.entity(entity).insert(BslViewPipeline(id));
        }
    }
}
fn draw(
    view: ViewQuery<(
        &ViewTarget,
        &BslPostSettings,
        &DynamicUniformIndex<BslPostSettings>,
        &BslViewPipeline,
    )>,
    pipeline: Res<BslPipeline>,
    cache: Res<PipelineCache>,
    uniforms: Res<ComponentUniforms<BslPostSettings>>,
    mut ctx: RenderContext,
) {
    // Skip before post_process_write(): bypassing the pass must not swap the view target.
    if super::rt_active() || super::compatibility_backend() {
        return;
    }
    let (target, settings, index, id) = view.into_inner();
    if !settings.needs_display_pass() {
        return;
    }
    let Some(compiled) = cache.get_render_pipeline(id.0) else {
        return;
    };
    let Some(settings) = uniforms.uniforms().binding() else {
        return;
    };
    let output = target.post_process_write();
    let bindings = ctx.render_device().create_bind_group(
        "bsl post",
        &cache.get_bind_group_layout(&pipeline.layout),
        &BindGroupEntries::sequential((output.source, &pipeline.sampler, settings)),
    );
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let mut pass = ctx
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some("BSL display transform"),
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
    let timing = diagnostics.time_span(&mut pass, "bsl_display");
    pass.set_pipeline(compiled);
    pass.set_bind_group(0, &bindings, &[index.index()]);
    pass.draw(0..3, 0..1);
    timing.end(&mut pass);
}
