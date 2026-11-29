//! Hardware Ray-Query (`VK_KHR_ray_query`) hybrid compute pass for:
//! 1. Ray-Traced Contact-Hardening Sun Shadows (`RenderEngineMode::RtShadows`)
//! 2. Experimental Hardware Ray-Traced Water & Glossy PBR Reflections (`GameSettings::rt_reflections`)

use bevy::{
    camera::{Camera3d, MainPassResolutionOverride},
    core_pipeline::{
        prepass::ViewPrepassTextures,
        schedule::{Core3d, Core3dSystems},
    },
    prelude::*,
    render::{
        render_resource::{
            binding_types::{texture_2d, texture_depth_2d, texture_storage_2d, uniform_buffer},
            *,
        },
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        sync_world::RenderEntity,
        view::{ExtractedView, ViewTarget, ViewUniform, ViewUniformOffset, ViewUniforms},
        ExtractSchedule, MainWorld, Render, RenderApp, RenderStartup, RenderSystems,
    },
    solari::scene::RaytracingSceneBindings,
};

/// Camera component controlling the hardware ray-query shadows & experimental reflections pass.
#[derive(Component, Clone, Copy, Debug)]
pub struct RtHybridSettings {
    pub sun_dir: Vec3,
    pub sun_factor: f32,
    pub sun_color: Vec3,
    pub sun_shadow_strength: f32,
    pub sky_zenith: Vec3,
    pub elapsed_time: f32,
    pub sky_horizon: Vec3,
    pub fog_end: f32,
    pub rt_shadows_enabled: bool,
    pub rt_reflections_enabled: bool,
    pub solari_gi_active: bool,
    pub frame_index: u32,
}

impl Default for RtHybridSettings {
    fn default() -> Self {
        Self {
            sun_dir: Vec3::new(-0.35, 0.72, -0.59).normalize(),
            sun_factor: 1.0,
            sun_color: Vec3::new(1.0, 0.96, 0.88),
            sun_shadow_strength: 0.78,
            sky_zenith: Vec3::new(0.18, 0.42, 0.86),
            elapsed_time: 0.0,
            sky_horizon: Vec3::new(0.55, 0.72, 0.94),
            fog_end: 192.0,
            rt_shadows_enabled: false,
            rt_reflections_enabled: false,
            solari_gi_active: false,
            frame_index: 0,
        }
    }
}

#[derive(ShaderType, Clone, Copy, Debug)]
struct RtHybridUniform {
    sun_dir_and_factor: Vec4,
    sun_color_and_strength: Vec4,
    sky_zenith_and_time: Vec4,
    sky_horizon_and_fog_end: Vec4,
    flags: UVec4,
}

#[derive(Component)]
struct RtHybridGpuUniform(UniformBuffer<RtHybridUniform>);

#[derive(Resource)]
struct RtHybridPipeline {
    bind_group_layout: BindGroupLayoutDescriptor,
    pipeline_id: CachedComputePipelineId,
}

pub struct RtHybridPlugin;

impl Plugin for RtHybridPlugin {
    fn build(&self, _app: &mut App) {}

    fn finish(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        // Only register the hardware ray-query compute pipeline when `RaytracingScenePlugin`
        // confirmed full `VK_KHR_ray_query` + `VK_KHR_acceleration_structure` support.
        if !render_app.world().contains_resource::<RaytracingSceneBindings>() {
            return;
        }

        render_app
            .add_systems(RenderStartup, init_rt_hybrid_pipeline)
            .add_systems(ExtractSchedule, extract_rt_hybrid)
            .add_systems(
                Render,
                prepare_rt_hybrid_uniforms.in_set(RenderSystems::PrepareResources),
            )
            .add_systems(
                Core3d,
                rt_hybrid_pass
                    .after(Core3dSystems::MainPass)
                    .before(Core3dSystems::EarlyPostProcess),
            );
    }
}

fn init_rt_hybrid_pipeline(
    mut commands: Commands,
    pipeline_cache: Res<PipelineCache>,
    scene_bindings: Res<RaytracingSceneBindings>,
    asset_server: Res<AssetServer>,
) {
    let bind_group_layout = BindGroupLayoutDescriptor::new(
        "rt_hybrid_bind_group_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE,
            (
                texture_2d(TextureSampleType::Float { filterable: false }),
                texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
                texture_depth_2d(),
                uniform_buffer::<ViewUniform>(true),
                uniform_buffer::<RtHybridUniform>(false),
            ),
        ),
    );

    let pipeline_id = pipeline_cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("palmbeach_rt_hybrid_compute_pipeline".into()),
        layout: vec![
            scene_bindings.bind_group_layout.clone(),
            bind_group_layout.clone(),
        ],
        shader: asset_server.load("shaders/rt_hybrid.wesl"),
        entry_point: Some("rt_hybrid_main".into()),
        ..default()
    });

    commands.insert_resource(RtHybridPipeline {
        bind_group_layout,
        pipeline_id,
    });
}

fn extract_rt_hybrid(mut commands: Commands, mut main_world: ResMut<MainWorld>) {
    let mut cameras = main_world
        .query_filtered::<(RenderEntity, &Camera, Option<&RtHybridSettings>), With<Camera3d>>();
    for (render_entity, camera, settings) in cameras.iter(&main_world) {
        let Ok(mut ec) = commands.get_entity(render_entity) else {
            continue;
        };
        if let Some(settings) = settings {
            if camera.is_active && (settings.rt_shadows_enabled || settings.rt_reflections_enabled) {
                ec.insert(*settings);
                continue;
            }
        }
        ec.remove::<(RtHybridSettings, RtHybridGpuUniform)>();
    }
}

fn prepare_rt_hybrid_uniforms(
    mut commands: Commands,
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    mut views: Query<(Entity, &RtHybridSettings, Option<&mut RtHybridGpuUniform>)>,
) {
    for (entity, settings, gpu_uniform) in &mut views {
        let uniform = RtHybridUniform {
            sun_dir_and_factor: settings.sun_dir.normalize_or_zero().extend(settings.sun_factor),
            sun_color_and_strength: settings.sun_color.extend(settings.sun_shadow_strength),
            sky_zenith_and_time: settings.sky_zenith.extend(settings.elapsed_time),
            sky_horizon_and_fog_end: settings.sky_horizon.extend(settings.fog_end),
            flags: UVec4::new(
                u32::from(settings.rt_shadows_enabled),
                u32::from(settings.rt_reflections_enabled),
                u32::from(settings.solari_gi_active),
                settings.frame_index,
            ),
        };

        if let Some(mut existing) = gpu_uniform {
            existing.0.set(uniform);
            existing.0.write_buffer(&render_device, &render_queue);
        } else {
            let mut buf = UniformBuffer::from(uniform);
            buf.set_label(Some("rt_hybrid_uniform"));
            buf.write_buffer(&render_device, &render_queue);
            commands.entity(entity).insert(RtHybridGpuUniform(buf));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rt_hybrid_pass(
    view: ViewQuery<(
        &ExtractedView,
        &RtHybridSettings,
        &RtHybridGpuUniform,
        &ViewTarget,
        &ViewPrepassTextures,
        &ViewUniformOffset,
        &Msaa,
        Option<&MainPassResolutionOverride>,
    )>,
    pipeline_res: Option<Res<RtHybridPipeline>>,
    scene_bindings: Option<Res<RaytracingSceneBindings>>,
    pipeline_cache: Res<PipelineCache>,
    view_uniforms: Res<ViewUniforms>,
    render_device: Res<RenderDevice>,
    mut ctx: RenderContext,
) {
    let (
        extracted_view,
        settings,
        gpu_uniform,
        view_target,
        prepass_textures,
        view_uniform_offset,
        msaa,
        resolution_override,
    ) = view.into_inner();

    if *msaa != Msaa::Off || (!settings.rt_shadows_enabled && !settings.rt_reflections_enabled) {
        return;
    }
    if view_target.main_texture_format() != TextureFormat::Rgba16Float {
        return;
    }

    let (Some(pipeline_res), Some(scene_bindings)) = (pipeline_res, scene_bindings) else {
        return;
    };
    let (
        Some(compute_pipeline),
        Some(scene_bind_group),
        Some(depth_view),
        Some(view_binding),
        Some(cfg_binding),
    ) = (
        pipeline_cache.get_compute_pipeline(pipeline_res.pipeline_id),
        &scene_bindings.bind_group,
        prepass_textures.depth_only_view(),
        view_uniforms.uniforms.binding(),
        gpu_uniform.0.binding(),
    )
    else {
        return;
    };

    let vp_size = resolution_override
        .map(|o| o.0)
        .unwrap_or_else(|| UVec2::new(extracted_view.viewport.z, extracted_view.viewport.w));
    if vp_size.x == 0 || vp_size.y == 0 {
        return;
    }

    let post_write = view_target.post_process_write();
    let bind_group = render_device.create_bind_group(
        "palmbeach_rt_hybrid_bind_group",
        &pipeline_cache.get_bind_group_layout(&pipeline_res.bind_group_layout),
        &BindGroupEntries::sequential((
            post_write.source,
            post_write.destination,
            depth_view,
            view_binding,
            cfg_binding,
        )),
    );

    let mut pass = ctx
        .command_encoder()
        .begin_compute_pass(&ComputePassDescriptor {
            label: Some("palmbeach_rt_hybrid_pass"),
            timestamp_writes: None,
        });
    pass.set_pipeline(compute_pipeline);
    pass.set_bind_group(0, scene_bind_group, &[]);
    pass.set_bind_group(1, &bind_group, &[view_uniform_offset.offset]);
    pass.dispatch_workgroups(vp_size.x.div_ceil(8), vp_size.y.div_ceil(8), 1);
}
