use bevy::{
    asset::RenderAssetUsages,
    diagnostic::{DiagnosticsStore, SystemInfo, SystemInformationDiagnosticsPlugin},
    ecs::system::SystemParam,
    light::NotShadowCaster,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    render::renderer::RenderAdapterInfo,
    time::Real,
    window::{CursorGrabMode, CursorOptions, Monitor, PrimaryMonitor, PrimaryWindow, Window},
};
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    gpu_telemetry::GpuTelemetry,
    lighting,
    player::{Player, PlayerInput},
    render_engine,
    settings::GameSettings,
    world::{Block, ChunkMesh, ChunkWaterMesh, GENERATED_BLOCKS, GENERATED_BLOCK_START_ID},
    AppScreen, ChunkEntityMap, ChunkRenderAssets, ChunkStreamer, DayTime, GameSession,
    InventoryState, MainMenuPage, MenuMicroscene, MenuState, RuntimeSettings, WorldState,
};

const WARMUP_SECONDS: f64 = 5.0;
const RUN_SECONDS: f64 = 60.0;
const DAY_PHASE_INTERVAL_SECONDS: f64 = 15.0;
const STATUS_REFRESH_SECONDS: f64 = 0.5;
const TELEMETRY_SAMPLE_SECONDS: f64 = 0.5;
const ROUTE_START_Z: f32 = -16.0;
const ROUTE_END_Z: f32 = 47.0;
const ROUTE_LEG_SECONDS: f64 = 15.0;
const ROUTE_X: f32 = 40.0;
const SHOWCASE_COLUMNS: usize = 64;
const SHOWCASE_ROWS_PER_WALL: usize = 9;
const TUNNEL_HEIGHT: usize = 12;
const TUNNEL_PILLAR_SPACING: i32 = 8;
const TUNNEL_MIN_X: i32 = 34;
const TUNNEL_MAX_X: i32 = 46;
const TUNNEL_LEFT_WALL_X: i32 = 35;
const TUNNEL_RIGHT_WALL_X: i32 = 45;
const CPU_FLIGHT_SPEED: f32 = 64.0;
const CPU_FLIGHT_X: f32 = 4096.0;
const CPU_FLIGHT_Y: f32 = 256.0;
const CPU_FLIGHT_START_Z: f32 = 4096.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Graphics,
    Streaming,
    EmptyWorld,
}

impl Stage {
    fn label(self) -> &'static str {
        match self {
            Self::Graphics => "1/2 GPU showcase",
            Self::Streaming => "2/2 CPU streaming",
            Self::EmptyWorld => "Empty world flight",
        }
    }

    fn file_label(self) -> &'static str {
        match self {
            Self::Graphics => "gpu",
            Self::Streaming => "cpu-streaming",
            Self::EmptyWorld => "empty-world",
        }
    }
}

const SHOWCASE_SEED: u64 = 0x5042_4342_454E_4348;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Warmup,
    Running,
}

#[derive(Default)]
struct Measurements {
    frame_ms: Vec<f64>,
    pending_chunks: Vec<f64>,
    ready_chunks: Vec<f64>,
    loaded_chunks: Vec<f64>,
    active_workers: Vec<f64>,
    queued_rebuilds: Vec<f64>,
    deferred_rebuilds: Vec<f64>,
    process_cpu_percent: Vec<f64>,
    system_cpu_percent: Vec<f64>,
    process_ram_gib: Vec<f64>,
    system_ram_percent: Vec<f64>,
    gpu_ms: Vec<f64>,
    gpu_busy_percent: Vec<f64>,
    cpu_work_ms_per_frame: Vec<f64>,
    last_cpu_work_sample_id: u64,
    gpu_busy_scope: Option<&'static str>,
    gpu_busy_engine: Option<String>,
    vram_allocated_bytes: Vec<u64>,
    vram_reserved_bytes: Vec<u64>,
}

#[derive(Resource)]
pub struct BenchmarkState {
    pub requested: bool,
    finish_requested: bool,
    active: bool,
    phase: Phase,
    stage: Stage,
    graphics_summary: String,
    warmup_elapsed: f64,
    elapsed: f64,
    telemetry_elapsed: f64,
    status_elapsed: f64,
    pub status: String,
    previous_creative: bool,
    finish_reason: String,
    measurements: Measurements,
    blocks_tested: usize,
    route_y: f32,
    empty_world_completed: bool,
    empty_world_weather_frozen: bool,
}

impl Default for BenchmarkState {
    fn default() -> Self {
        Self {
            requested: false,
            finish_requested: false,
            active: false,
            phase: Phase::Idle,
            stage: Stage::Graphics,
            graphics_summary: String::new(),
            warmup_elapsed: 0.0,
            elapsed: 0.0,
            telemetry_elapsed: 0.0,
            status_elapsed: 0.0,
            status: "Run GPU showcase, then CPU world streaming (60 seconds each).".to_string(),
            previous_creative: false,
            finish_reason: "Completed".to_string(),
            measurements: Measurements::default(),
            blocks_tested: 0,
            route_y: 11.25,
            empty_world_completed: false,
            empty_world_weather_frozen: false,
        }
    }
}

impl BenchmarkState {
    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn streaming_active(&self) -> bool {
        self.active && self.stage == Stage::Streaming
    }

    pub fn pauses_streaming(&self) -> bool {
        self.active && self.stage == Stage::Graphics
    }
}

#[derive(SystemParam)]
pub(super) struct SceneParams<'w, 's> {
    commands: Commands<'w, 's>,
    meshes: ResMut<'w, Assets<Mesh>>,
    standard_materials: ResMut<'w, Assets<StandardMaterial>>,
    world: ResMut<'w, WorldState>,
    streamer: ResMut<'w, ChunkStreamer>,
    entity_map: ResMut<'w, ChunkEntityMap>,
    render_assets: Res<'w, ChunkRenderAssets>,
    settings: ResMut<'w, RuntimeSettings>,
    day_time: ResMut<'w, DayTime>,
    session: ResMut<'w, GameSession>,
    menu: ResMut<'w, MenuState>,
    inventory: ResMut<'w, InventoryState>,
    microscene: ResMut<'w, MenuMicroscene>,
    player: Query<
        'w,
        's,
        (
            &'static mut Transform,
            &'static mut Player,
            &'static mut PlayerInput,
        ),
    >,
    chunk_entities: Query<'w, 's, Entity, With<ChunkMesh>>,
    water_entities: Query<'w, 's, Entity, With<ChunkWaterMesh>>,
    glass_panels: Query<'w, 's, Entity, With<BenchmarkGlassPanel>>,
    windows: Query<'w, 's, &'static mut CursorOptions, With<PrimaryWindow>>,
}

#[derive(Component)]
struct BenchmarkGlassPanel;

#[derive(SystemParam)]
pub(super) struct TelemetryParams<'w, 's> {
    diagnostics: Option<Res<'w, DiagnosticsStore>>,
    system_info: Option<Res<'w, SystemInfo>>,
    fps_tracker: Res<'w, crate::ui_hud::FpsTracker>,
    adapter_info: Option<Res<'w, RenderAdapterInfo>>,
    gpu_telemetry: Res<'w, GpuTelemetry>,
    primary_monitor: Query<'w, 's, &'static Monitor, With<PrimaryMonitor>>,
    primary_window: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
}

pub(super) fn start_requested(mut scene: SceneParams, mut benchmark: ResMut<BenchmarkState>) {
    if !benchmark.requested {
        return;
    }
    benchmark.requested = false;
    if scene.session.screen != AppScreen::MainMenu
        || scene.session.menu_page != MainMenuPage::Benchmark
    {
        return;
    }
    if scene.player.single().is_err() {
        benchmark.status = "Could not start: the player camera is unavailable.".to_string();
        return;
    }

    benchmark.status = "Preparing the showcase and warming up the renderer...".to_string();
    benchmark.previous_creative = scene.settings.0.creative;
    benchmark.stage = Stage::Graphics;
    benchmark.graphics_summary.clear();
    benchmark.finish_requested = false;
    benchmark.finish_reason = "Completed".to_string();
    benchmark.active = true;
    benchmark.phase = Phase::Warmup;
    benchmark.warmup_elapsed = 0.0;
    benchmark.elapsed = 0.0;
    benchmark.telemetry_elapsed = 0.0;
    benchmark.status_elapsed = 0.0;
    benchmark.measurements = Measurements::default();
    benchmark.blocks_tested = 0;

    for entity in &scene.chunk_entities {
        scene.commands.entity(entity).despawn();
    }
    for entity in &scene.water_entities {
        scene.commands.entity(entity).despawn();
    }
    for entity in &scene.glass_panels {
        scene.commands.entity(entity).despawn();
    }
    scene.world.0.loaded.clear();
    scene.world.0.dirty_chunks.clear();
    scene.world.0.clear_fluid_updates();
    scene.world.0.seed = SHOWCASE_SEED;
    scene.streamer.reset();
    scene.entity_map.clear();

    for cx in 0..=3 {
        for cz in -1..=2 {
            let chunk = scene.world.0.generate_chunk(cx, cz);
            scene.world.0.loaded.insert((cx, cz), chunk);
        }
    }

    let terrain_top = (TUNNEL_MIN_X..=TUNNEL_MAX_X)
        .flat_map(|x| (ROUTE_START_Z as i32..=ROUTE_END_Z as i32).map(move |z| (x, z)))
        .map(|(x, z)| scene.world.0.terrain_height_at(x, z))
        .max()
        .unwrap_or(64);
    let floor_y = terrain_top
        .saturating_add(1)
        .min(crate::world::H - TUNNEL_HEIGHT - 1);
    benchmark.route_y = floor_y as f32 + 2.25;

    let iron = Block::from_item_id("iron_block").expect("iron block must exist in the catalog");
    let copper =
        Block::from_item_id("copper_block").expect("copper block must exist in the catalog");
    let gold = Block::from_item_id("gold_block").expect("gold block must exist in the catalog");
    let glowstone = Block::from_item_id("glowstone").expect("glowstone must exist in the catalog");
    let sea_lantern =
        Block::from_item_id("sea_lantern").expect("sea lantern must exist in the catalog");
    let route_start = ROUTE_START_Z as i32;
    let route_end = ROUTE_END_Z as i32;
    let floor_y_i32 = floor_y as i32;
    let roof_y = floor_y_i32 + TUNNEL_HEIGHT as i32;

    for z in route_start..=route_end {
        for x in TUNNEL_LEFT_WALL_X + 1..TUNNEL_RIGHT_WALL_X {
            for y in floor_y_i32 + 1..roof_y {
                set_fixture_block(&mut scene.world.0, x, y, z, Block::AIR);
            }
        }
    }

    for z in ROUTE_START_Z as i32..=ROUTE_END_Z as i32 {
        for x in TUNNEL_MIN_X..=TUNNEL_MAX_X {
            set_fixture_block(
                &mut scene.world.0,
                x,
                floor_y_i32,
                z,
                if (z - route_start) % TUNNEL_PILLAR_SPACING == 0 {
                    copper
                } else {
                    iron
                },
            );
            set_fixture_block(&mut scene.world.0, x, roof_y, z, iron);
        }
        for y in floor_y_i32 + 1..roof_y {
            set_fixture_block(&mut scene.world.0, TUNNEL_LEFT_WALL_X, y, z, iron);
            set_fixture_block(&mut scene.world.0, TUNNEL_RIGHT_WALL_X, y, z, copper);
        }
        if (z - route_start) % 8 == 0 {
            for x in [TUNNEL_LEFT_WALL_X + 1, TUNNEL_RIGHT_WALL_X - 1] {
                for y in floor_y_i32 + 1..roof_y {
                    set_fixture_block(&mut scene.world.0, x, y, z, iron);
                }
            }
            for x in TUNNEL_LEFT_WALL_X + 1..TUNNEL_RIGHT_WALL_X {
                set_fixture_block(&mut scene.world.0, x, roof_y - 1, z, gold);
            }
        }
        if (z - route_start) % 4 == 0 {
            for x in ROUTE_X as i32 - 1..=ROUTE_X as i32 + 1 {
                set_fixture_block(
                    &mut scene.world.0,
                    x,
                    roof_y - 1,
                    z,
                    if x == ROUTE_X as i32 {
                        glowstone
                    } else {
                        sea_lantern
                    },
                );
            }
        }
    }

    let blocks_per_wall = SHOWCASE_COLUMNS * SHOWCASE_ROWS_PER_WALL;
    for (index, _) in GENERATED_BLOCKS.iter().enumerate() {
        let wall = index / blocks_per_wall;
        let wall_index = index % blocks_per_wall;
        let column = wall_index % SHOWCASE_COLUMNS;
        let row = wall_index / SHOWCASE_COLUMNS;
        let z = route_start + column as i32;
        let y = floor_y_i32 + 2 + row as i32;
        let x = if wall == 0 {
            TUNNEL_LEFT_WALL_X
        } else {
            TUNNEL_RIGHT_WALL_X
        };
        set_fixture_block(
            &mut scene.world.0,
            x,
            y,
            z,
            Block(GENERATED_BLOCK_START_ID + index as u16),
        );
    }

    // Include the legacy block range too; it contains the original torch and fluid variants.
    for raw_id in 1..=50 {
        let z = route_start + raw_id - 1;
        set_fixture_block(
            &mut scene.world.0,
            TUNNEL_LEFT_WALL_X,
            floor_y_i32 + 1,
            z,
            Block(raw_id as u16),
        );
    }

    let glass_material = scene.standard_materials.add(StandardMaterial {
        base_color: Color::WHITE,
        alpha_mode: AlphaMode::Blend,
        double_sided: true,
        perceptual_roughness: 0.18,
        reflectance: 0.45,
        ..default()
    });
    for (x, normal_x, wall_index) in [
        (TUNNEL_LEFT_WALL_X as f32 + 2.01, 1.0, 0),
        (TUNNEL_RIGHT_WALL_X as f32 - 1.01, -1.0, 1),
    ] {
        let panel = build_showcase_glass_panel_mesh(
            x,
            floor_y_i32 + 1,
            floor_y_i32 + 10,
            route_start,
            route_end,
            normal_x,
            wall_index,
        );
        scene.commands.spawn((
            Mesh3d(scene.meshes.add(panel)),
            MeshMaterial3d(glass_material.clone()),
            Transform::default(),
            NotShadowCaster,
            BenchmarkGlassPanel,
        ));
    }

    lighting::propagate_world(&mut scene.world.0.loaded);
    scene.world.0.dirty_chunks.clear();
    crate::spawn_loaded_chunk_meshes(
        &mut scene.commands,
        &mut scene.meshes,
        &scene.world.0,
        &mut scene.entity_map,
        &scene.render_assets.material,
        &scene.render_assets.water_material,
        scene.render_assets.tile_size,
        scene.render_assets.texture_layout.as_ref(),
    );

    if let Ok((mut transform, mut player, mut input)) = scene.player.single_mut() {
        player.yaw = std::f32::consts::FRAC_PI_2;
        player.pitch = 0.0;
        player.velocity = Vec3::ZERO;
        player.on_ground = false;
        player.mining = 0.0;
        input.crouching = false;
        *transform = Transform::from_xyz(ROUTE_X, benchmark.route_y, ROUTE_START_Z)
            .with_rotation(Quat::from_rotation_y(player.yaw));
    }

    scene.settings.0.creative = true;
    scene.day_time.0 = benchmark_day_time(0.0);
    scene.session.active_world = None;
    scene.session.connected_server = None;
    scene.session.returning_to_title = false;
    scene.session.thumbnail_capture_requested = false;
    scene.session.thumbnail_capture_in_flight = false;
    scene.session.photo_mode_active = false;
    scene.session.screen = AppScreen::Playing;
    scene.menu.open = true;
    scene.menu.options_open = false;
    scene.menu.draft_settings = None;
    scene.inventory.open = false;
    scene.inventory.held = None;
    if let Ok(mut window) = scene.windows.single_mut() {
        window.visible = true;
        window.grab_mode = CursorGrabMode::None;
    }

    benchmark.blocks_tested = GENERATED_BLOCKS.len() + 50;
    benchmark.status = format!(
        "1/2 GPU showcase warm-up: 0/{} s | {} built-in blocks loaded",
        WARMUP_SECONDS as u32, benchmark.blocks_tested
    );
}

pub(super) fn tick(
    time: Res<Time<Real>>,
    keys: Res<ButtonInput<KeyCode>>,
    cpu_threads: Res<crate::ui_hud::CpuThreadTracker>,
    mut session: ResMut<GameSession>,
    mut menu: ResMut<MenuState>,
    mut weather: ResMut<crate::weather::WeatherState>,
    mut day_time: ResMut<DayTime>,
    mut player: Query<(&mut Transform, &mut Player), With<Player>>,
    telemetry: TelemetryParams,
    streamer: Res<ChunkStreamer>,
    entity_map: Res<ChunkEntityMap>,
    world: Res<WorldState>,
    mut benchmark: ResMut<BenchmarkState>,
) {
    if world.0.seed != crate::world::BENCHMARK2_SEED {
        benchmark.empty_world_completed = false;
        if benchmark.empty_world_weather_frozen {
            weather.set_frozen_clear(false);
            benchmark.empty_world_weather_frozen = false;
        }
    } else if !benchmark.active
        && !benchmark.empty_world_completed
        && session.screen == AppScreen::Playing
    {
        weather.set_frozen_clear(true);
        benchmark.empty_world_weather_frozen = true;
        benchmark.active = true;
        benchmark.finish_requested = false;
        benchmark.stage = Stage::EmptyWorld;
        benchmark.phase = Phase::Warmup;
        benchmark.warmup_elapsed = 0.0;
        benchmark.elapsed = 0.0;
        benchmark.telemetry_elapsed = 0.0;
        benchmark.status_elapsed = 0.0;
        benchmark.measurements = Measurements::default();
        benchmark.measurements.last_cpu_work_sample_id = cpu_threads.cpu_work_sample_id();
        benchmark.finish_reason = "Completed".to_string();
        benchmark.status =
            "benchmark2: leć swobodnie; 5 s stabilizacji, potem 60 s pomiaru.".to_string();
        session.status_message = benchmark.status.clone();
    }
    if !benchmark.active {
        return;
    }

    let empty_world_run = benchmark.stage == Stage::EmptyWorld;
    if !empty_world_run {
        session.screen = AppScreen::Playing;
        menu.open = true;
        menu.options_open = false;
    }
    if keys.just_pressed(KeyCode::Escape) {
        benchmark.finish_reason = "Aborted by user".to_string();
        benchmark.finish_requested = true;
        return;
    }

    let delta = time.delta_secs_f64();
    if benchmark.phase == Phase::Warmup {
        benchmark.warmup_elapsed += delta;
        if benchmark.warmup_elapsed >= WARMUP_SECONDS {
            benchmark.phase = Phase::Running;
            benchmark.elapsed = 0.0;
            benchmark.telemetry_elapsed = 0.0;
            benchmark.measurements = Measurements::default();
            benchmark.measurements.last_cpu_work_sample_id = cpu_threads.cpu_work_sample_id();
            benchmark.status_elapsed = 0.0;
            benchmark.status = format!("{}: 0/{} s", benchmark.stage.label(), RUN_SECONDS as u32);
        } else {
            benchmark.status_elapsed += delta;
            if benchmark.status_elapsed >= STATUS_REFRESH_SECONDS {
                benchmark.status_elapsed = 0.0;
                benchmark.status = format!(
                    "{} warm-up: {}/{} s",
                    benchmark.stage.label(),
                    benchmark.warmup_elapsed.floor() as u32,
                    WARMUP_SECONDS as u32
                );
            }
        }
        return;
    }
    if benchmark.phase != Phase::Running {
        return;
    }

    benchmark.elapsed += delta;
    benchmark.telemetry_elapsed += delta;
    day_time.0 = if benchmark.streaming_active() {
        0.0
    } else if empty_world_run {
        1080.0
    } else {
        benchmark_day_time(benchmark.elapsed)
    };
    let cpu_sample_id = cpu_threads.cpu_work_sample_id();
    if cpu_sample_id != benchmark.measurements.last_cpu_work_sample_id {
        benchmark.measurements.last_cpu_work_sample_id = cpu_sample_id;
        if let Some(cpu_work_ms) = cpu_threads.cpu_work_ms_per_frame() {
            benchmark
                .measurements
                .cpu_work_ms_per_frame
                .push(cpu_work_ms);
        }
    }
    if let Ok((mut transform, mut player)) = player.single_mut() {
        if empty_world_run {
            // Leave movement and looking under player control for the flight sample.
        } else if benchmark.streaming_active() {
            transform.translation = Vec3::new(
                CPU_FLIGHT_X,
                CPU_FLIGHT_Y,
                cpu_route_position_z(benchmark.elapsed),
            );
            player.yaw = 0.0;
            player.pitch = -0.25;
        } else {
            let z = route_position_z(benchmark.elapsed);
            transform.translation = Vec3::new(ROUTE_X, benchmark.route_y, z);
            player.yaw = std::f32::consts::FRAC_PI_2;
            player.pitch = 0.0;
        }
        if !empty_world_run {
            transform.rotation =
                Quat::from_rotation_y(player.yaw) * Quat::from_rotation_x(player.pitch);
            player.velocity = Vec3::ZERO;
        }
    } else {
        benchmark.finish_reason = "Aborted: player camera was lost".to_string();
        benchmark.finish_requested = true;
        return;
    }

    if delta > 0.0 {
        benchmark.measurements.frame_ms.push(delta * 1000.0);
    }
    if benchmark.telemetry_elapsed >= TELEMETRY_SAMPLE_SECONDS {
        benchmark.telemetry_elapsed %= TELEMETRY_SAMPLE_SECONDS;
        sample_telemetry(&mut benchmark.measurements, &telemetry);
        if benchmark.streaming_active() || empty_world_run {
            benchmark
                .measurements
                .active_workers
                .push(streamer.active_workers() as f64);
            benchmark
                .measurements
                .queued_rebuilds
                .push(entity_map.rebuild_queue.len() as f64);
            benchmark
                .measurements
                .deferred_rebuilds
                .push(entity_map.deferred_rebuilds.len() as f64);
            benchmark
                .measurements
                .pending_chunks
                .push((streamer.pending.len() + streamer.rebuilding.len()) as f64);
            benchmark
                .measurements
                .ready_chunks
                .push((streamer.ready_count() + streamer.ready_rebuild_count()) as f64);
            benchmark
                .measurements
                .loaded_chunks
                .push(world.0.loaded.len() as f64);
        }
    }

    if benchmark.elapsed >= RUN_SECONDS {
        benchmark.finish_requested = true;
    } else {
        benchmark.status_elapsed += delta;
        if benchmark.status_elapsed >= STATUS_REFRESH_SECONDS {
            benchmark.status_elapsed = 0.0;
            benchmark.status = format!(
                "{}: {:.0}/{} s | press Esc to stop",
                benchmark.stage.label(),
                benchmark.elapsed.floor(),
                RUN_SECONDS as u32
            );
            if empty_world_run {
                session.status_message = benchmark.status.clone();
            }
        }
    }
}

pub(super) fn finish_requested(
    mut scene: SceneParams,
    telemetry: TelemetryParams,
    mut benchmark: ResMut<BenchmarkState>,
) {
    if !benchmark.active || !benchmark.finish_requested {
        return;
    }

    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default();
    let filename = format!(
        "PalmBeachCraft-benchmark-{timestamp_ms}-{}.txt",
        benchmark.stage.file_label()
    );
    let directory = std::path::Path::new("benchmark-results");
    let report_path = directory.join(&filename);
    let mut report = build_report(&benchmark, &scene.settings.0, &telemetry, timestamp_ms);
    report.push_str(if std::env::var("PBC_RENDER_DIAGNOSTICS").as_deref() == Ok("0") {
        "\nRender diagnostics: disabled by PBC_RENDER_DIAGNOSTICS=0 (GPU scopes unavailable)\n"
    } else {
        "\nRender diagnostics: enabled\n"
    });
    report.push_str(if std::env::var("PBC_BSL_POST").as_deref() == Ok("0") {
        "BSL display transform: disabled at startup by PBC_BSL_POST=0 (A/B performance run; image output differs)\n"
    } else {
        "BSL display transform: enabled\n"
    });
    report.push_str("\nFSR SDK GPU timing: N/A (raw Vulkan encoder; mixed wgpu/raw timestamp instrumentation disabled)\n");
    report.push_str(&format!(
        "\nStage: {}\nFrame time p95: {} ms\nChunk workers: {}\nPending jobs average / peak: {} / {}\nReady meshes average / peak: {} / {}\nResident chunks average / peak: {} / {}\n",
        benchmark.stage.label(),
        optional(percentile(&benchmark.measurements.frame_ms, 0.95)),
        scene.streamer.worker_count,
        optional(average(&benchmark.measurements.pending_chunks)),
        optional(maximum(&benchmark.measurements.pending_chunks)),
        optional(average(&benchmark.measurements.ready_chunks)),
        optional(maximum(&benchmark.measurements.ready_chunks)),
        optional(average(&benchmark.measurements.loaded_chunks)),
        optional(maximum(&benchmark.measurements.loaded_chunks)),
    ));
    report.push_str(&format!(
        "Executing workers sampled average / peak: {} / {} (occupancy, includes IO waits)\nQueued rebuild keys average / peak: {} / {}\nDeferred rebuild keys average / peak: {} / {}\n",
        optional(average(&benchmark.measurements.active_workers)),
        optional(maximum(&benchmark.measurements.active_workers)),
        optional(average(&benchmark.measurements.queued_rebuilds)),
        optional(maximum(&benchmark.measurements.queued_rebuilds)),
        optional(average(&benchmark.measurements.deferred_rebuilds)),
        optional(maximum(&benchmark.measurements.deferred_rebuilds)),
    ));
    let write_result =
        fs::create_dir_all(directory).and_then(|()| fs::write(&report_path, report.as_bytes()));
    let summary_metrics = format!(
        "Average {} FPS | 1% low {} FPS | CPU work {} ms/frame | GPU {} ms | app VRAM {} MiB",
        optional(average_fps(&benchmark.measurements.frame_ms)),
        optional(
            percentile(&benchmark.measurements.frame_ms, 0.99).map(|ms| 1000.0 / ms.max(0.001))
        ),
        optional(average(&benchmark.measurements.cpu_work_ms_per_frame)),
        optional(average(&benchmark.measurements.gpu_ms)),
        maximum_u64(&benchmark.measurements.vram_allocated_bytes)
            .map(|bytes| format!("{:.1}", bytes as f64 / (1024.0 * 1024.0)))
            .unwrap_or_else(|| "N/A".to_string()),
    );

    let summary = match write_result {
        Ok(()) => format!(
            "{} | {} | {} | report: {}",
            benchmark.finish_reason,
            benchmark.stage.label(),
            summary_metrics,
            report_path.display()
        ),
        Err(error) => {
            eprintln!(
                "Could not write benchmark report {}: {error}",
                report_path.display()
            );
            format!(
                "{} | {} | report write failed: {error}",
                benchmark.finish_reason, summary_metrics
            )
        }
    };

    if benchmark.stage == Stage::EmptyWorld {
        benchmark.status = summary.clone();
        benchmark.finish_requested = false;
        benchmark.active = false;
        benchmark.phase = Phase::Idle;
        benchmark.empty_world_completed = true;
        scene.session.status_message = summary;
        return;
    }

    if benchmark.stage == Stage::Graphics && benchmark.finish_reason == "Completed" {
        benchmark.graphics_summary = summary;
        start_streaming_stage(&mut scene, &mut benchmark);
        return;
    }
    benchmark.status = if benchmark.graphics_summary.is_empty() {
        summary
    } else {
        format!(
            "GPU: {} | CPU streaming: {}",
            benchmark.graphics_summary, summary
        )
    };
    benchmark.finish_requested = false;
    benchmark.active = false;
    benchmark.phase = Phase::Idle;
    for entity in &scene.glass_panels {
        scene.commands.entity(entity).despawn();
    }
    scene.settings.0.creative = benchmark.previous_creative;
    scene.world.0.clear_fluid_updates();
    crate::enter_main_menu_microscene(
        &mut scene.commands,
        &mut scene.meshes,
        &mut scene.world,
        &mut scene.streamer,
        &mut scene.entity_map,
        &scene.render_assets,
        &mut scene.microscene,
        &mut scene.day_time,
        &mut scene.session,
        &mut scene.menu,
        &mut scene.inventory,
        &scene.chunk_entities,
        &scene.water_entities,
        &mut scene.windows,
    );
    scene.session.menu_page = MainMenuPage::Benchmark;
}

// Stage one is saved before replacing its temporary scene. No player world is
// opened/saved; reset invalidates outstanding jobs and clears the chunk cache.
fn start_streaming_stage(scene: &mut SceneParams, benchmark: &mut BenchmarkState) {
    for entity in &scene.chunk_entities {
        scene.commands.entity(entity).despawn();
    }
    for entity in &scene.water_entities {
        scene.commands.entity(entity).despawn();
    }
    for entity in &scene.glass_panels {
        scene.commands.entity(entity).despawn();
    }
    scene.world.0.loaded.clear();
    scene.world.0.dirty_chunks.clear();
    scene.world.0.clear_fluid_updates();
    scene.streamer.reset();
    scene.entity_map.clear();
    scene.day_time.0 = 0.0;
    benchmark.stage = Stage::Streaming;
    benchmark.phase = Phase::Warmup;
    benchmark.finish_requested = false;
    benchmark.warmup_elapsed = 0.0;
    benchmark.elapsed = 0.0;
    benchmark.telemetry_elapsed = 0.0;
    benchmark.status_elapsed = 0.0;
    benchmark.measurements = Measurements::default();
    benchmark.status = "2/2 CPU streaming: warming up at flight start...".to_string();
    if let Ok((mut transform, mut player, mut input)) = scene.player.single_mut() {
        player.yaw = 0.0;
        player.pitch = -0.25;
        player.velocity = Vec3::ZERO;
        player.on_ground = false;
        input.crouching = false;
        *transform = Transform::from_xyz(CPU_FLIGHT_X, CPU_FLIGHT_Y, CPU_FLIGHT_START_Z)
            .with_rotation(Quat::from_rotation_x(player.pitch));
    }
}

fn cpu_route_position_z(elapsed: f64) -> f32 {
    CPU_FLIGHT_START_Z - CPU_FLIGHT_SPEED * elapsed.clamp(0.0, RUN_SECONDS) as f32
}

fn set_fixture_block(world: &mut crate::world::VoxelWorld, x: i32, y: i32, z: i32, block: Block) {
    if y < 0 || y >= crate::world::H as i32 {
        return;
    }
    let cx = x.div_euclid(crate::world::W as i32);
    let cz = z.div_euclid(crate::world::D as i32);
    let local_x = x.rem_euclid(crate::world::W as i32) as usize;
    let local_z = z.rem_euclid(crate::world::D as i32) as usize;
    if let Some(chunk) = world.loaded.get_mut(&(cx, cz)) {
        chunk.set(local_x, y as usize, local_z, block);
    }
}

fn route_position_z(elapsed: f64) -> f32 {
    let leg = (elapsed / ROUTE_LEG_SECONDS).rem_euclid(2.0);
    let distance = ROUTE_END_Z - ROUTE_START_Z;
    if leg <= 1.0 {
        ROUTE_START_Z + distance * leg as f32
    } else {
        ROUTE_END_Z - distance * (leg as f32 - 1.0)
    }
}

fn benchmark_day_time(elapsed: f64) -> f32 {
    const DAY_PHASES: [f32; 4] = [0.0, 360.0, 720.0, 1080.0];
    let phase = (elapsed.max(0.0) / DAY_PHASE_INTERVAL_SECONDS).floor() as usize;
    DAY_PHASES[phase.min(DAY_PHASES.len() - 1)]
}

fn build_showcase_glass_panel_mesh(
    x: f32,
    min_y: i32,
    max_y: i32,
    min_z: i32,
    max_z: i32,
    normal_x: f32,
    wall_index: i32,
) -> Mesh {
    let mut positions =
        Vec::with_capacity(((max_y - min_y + 1) * (max_z - min_z + 1) * 4) as usize);
    let mut normals = Vec::with_capacity(positions.capacity());
    let mut colors = Vec::with_capacity(positions.capacity());
    let mut uvs = Vec::with_capacity(positions.capacity());
    let mut indices = Vec::with_capacity(positions.capacity() / 4 * 6);

    for y in min_y..=max_y {
        for z in min_z..=max_z {
            if (z - min_z) % TUNNEL_PILLAR_SPACING == 0 {
                continue;
            }
            let color = showcase_glass_color(wall_index, y, z);
            let y0 = y as f32 + 0.04;
            let y1 = y as f32 + 0.96;
            let z0 = z as f32 + 0.04;
            let z1 = z as f32 + 0.96;
            let quad = if normal_x > 0.0 {
                [[x, y0, z0], [x, y1, z0], [x, y1, z1], [x, y0, z1]]
            } else {
                [[x, y0, z0], [x, y0, z1], [x, y1, z1], [x, y1, z0]]
            };
            let base = positions.len() as u32;
            for position in quad {
                positions.push(position);
                normals.push([normal_x, 0.0, 0.0]);
                colors.push(color);
                uvs.push([0.0, 0.0]);
            }
            indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

fn showcase_glass_color(wall_index: i32, y: i32, z: i32) -> [f32; 4] {
    const PALETTE: [[f32; 4]; 8] = [
        [0.90, 0.12, 0.10, 0.30],
        [0.95, 0.38, 0.08, 0.30],
        [0.95, 0.78, 0.10, 0.30],
        [0.24, 0.82, 0.18, 0.30],
        [0.08, 0.80, 0.78, 0.30],
        [0.12, 0.54, 0.96, 0.30],
        [0.20, 0.22, 0.92, 0.30],
        [0.68, 0.16, 0.86, 0.30],
    ];
    let mut hash = SHOWCASE_SEED
        ^ (wall_index as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as i64 as u64).wrapping_mul(0x94D0_49BB_1331_11EB)
        ^ (z as i64 as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    hash = (hash ^ (hash >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    hash = (hash ^ (hash >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    hash ^= hash >> 31;
    PALETTE[hash as usize % PALETTE.len()]
}

fn sample_telemetry(samples: &mut Measurements, telemetry: &TelemetryParams) {
    if let Some(diagnostics) = telemetry.diagnostics.as_deref() {
        push_diagnostic(
            &mut samples.process_cpu_percent,
            diagnostics,
            &SystemInformationDiagnosticsPlugin::PROCESS_CPU_USAGE,
        );
        push_diagnostic(
            &mut samples.system_cpu_percent,
            diagnostics,
            &SystemInformationDiagnosticsPlugin::SYSTEM_CPU_USAGE,
        );
        push_diagnostic(
            &mut samples.process_ram_gib,
            diagnostics,
            &SystemInformationDiagnosticsPlugin::PROCESS_MEM_USAGE,
        );
        push_diagnostic(
            &mut samples.system_ram_percent,
            diagnostics,
            &SystemInformationDiagnosticsPlugin::SYSTEM_MEM_USAGE,
        );

        let gpu_ms = render_engine::timestamped_gpu_span_ms(diagnostics);
        if gpu_ms > 0.0 {
            samples.gpu_ms.push(gpu_ms);
        }
    }

    let gpu_metrics = telemetry.gpu_telemetry.metrics();
    if let Some(busy_percent) = gpu_metrics.busy_percent {
        let is_peak = samples
            .gpu_busy_percent
            .iter()
            .all(|previous| f64::from(busy_percent) >= *previous);
        samples.gpu_busy_percent.push(f64::from(busy_percent));
        if is_peak {
            samples.gpu_busy_scope = gpu_metrics.busy_scope;
            samples.gpu_busy_engine = gpu_metrics.busy_engine.clone();
        }
    }

    // Reuse the same low-frequency sampler as F3 instead of querying the
    // allocator again from inside the benchmark's measurement path.
    if let Some(bytes) = telemetry.fps_tracker.cached_vram_alloc_bytes {
        samples.vram_allocated_bytes.push(bytes);
    }
    if let Some(bytes) = telemetry.fps_tracker.cached_vram_reserved_bytes {
        samples.vram_reserved_bytes.push(bytes);
    }
}

fn push_diagnostic(
    output: &mut Vec<f64>,
    diagnostics: &DiagnosticsStore,
    path: &bevy::diagnostic::DiagnosticPath,
) {
    if let Some(value) = diagnostics
        .get(path)
        .and_then(|diagnostic| diagnostic.smoothed())
    {
        output.push(value);
    }
}

fn build_report(
    benchmark: &BenchmarkState,
    settings: &GameSettings,
    telemetry: &TelemetryParams,
    timestamp_ms: u128,
) -> String {
    let frame_ms = &benchmark.measurements.frame_ms;
    let mean_frame_ms = average(frame_ms);
    let p99_frame_ms = percentile(frame_ms, 0.99);
    let cpu_work_avg_ms = average(&benchmark.measurements.cpu_work_ms_per_frame);
    let cpu_work_p99_ms = percentile(&benchmark.measurements.cpu_work_ms_per_frame, 0.99);
    let min_frame_ms = frame_ms.iter().copied().reduce(f64::min);
    let max_frame_ms = frame_ms.iter().copied().reduce(f64::max);
    let monitor = telemetry.primary_monitor.iter().next();
    let display = monitor
        .map(|monitor| {
            let refresh = monitor
                .refresh_rate_millihertz
                .map(|rate| format!(" @ {:.0} Hz", f64::from(rate) / 1000.0))
                .unwrap_or_default();
            format!(
                "{}x{}{}",
                monitor.physical_width, monitor.physical_height, refresh
            )
        })
        .unwrap_or_else(|| "Unavailable".to_string());
    let window_size = telemetry
        .primary_window
        .single()
        .map(|window| format!("{}x{}", window.physical_width(), window.physical_height()))
        .unwrap_or_else(|_| "Unavailable".to_string());
    let window_presentation = telemetry
        .primary_window
        .single()
        .map(|window| format!("mode={:?}, configured present_mode={:?}", window.mode, window.present_mode))
        .unwrap_or_else(|_| "Unavailable".to_string());
    let adapter = telemetry
        .adapter_info
        .as_deref()
        .map(|info| format!("{} ({:?})", info.name, info.backend))
        .unwrap_or_else(|| "Unavailable".to_string());
    let system = telemetry.system_info.as_deref();
    let cpu_name = system
        .map(|info| info.cpu.as_str())
        .unwrap_or("Unavailable");
    let cpu_cores = system
        .map(|info| info.core_count.as_str())
        .unwrap_or("Unavailable");
    let system_memory = system
        .map(|info| info.memory.as_str())
        .unwrap_or("Unavailable");
    let gpu_avg_ms = average(&benchmark.measurements.gpu_ms);
    let gpu_busy_source = benchmark
        .measurements
        .gpu_busy_scope
        .map(|scope| {
            benchmark
                .measurements
                .gpu_busy_engine
                .as_deref()
                .map(|engine| format!("{scope}, busiest engine: {engine}"))
                .unwrap_or_else(|| scope.to_string())
        })
        .unwrap_or_else(|| "Unavailable".to_string());
    let streaming = benchmark.stage == Stage::Streaming;
    let empty_world = benchmark.stage == Stage::EmptyWorld;
    let streaming_description = if streaming {
        "on (normal gameplay budgets; fresh temporary terrain)"
    } else {
        "off (fixed benchmark scene)"
    };
    let streaming_description = if empty_world {
        "on (all-air chunks; no terrain meshes or fluids)"
    } else {
        streaming_description
    };
    let scene_description = if empty_world {
        "empty void; player-controlled creative flight, all-air chunks, no terrain meshes or fluids, weather frozen clear"
    } else if streaming {
        "procedural terrain generated during fast camera flight (CPU + streaming workload; GPU rendering remains active)"
    } else {
        "generated terrain with an illuminated metal showcase tunnel and translucent stained-glass panels"
    };
    let route_description = if empty_world {
        "player-controlled flight during measurement; no forced camera route"
    } else if streaming {
        "straight flight at 64 blocks/s, X=4096, Y=256, Z=4096 to 256; 5s stationary warm-up; fixed daytime"
    } else {
        "fixed 64-block line through the tunnel, back and forth"
    };
    let blocks_description = if empty_world || streaming {
        "N/A (procedural terrain, not a block catalog)".to_string()
    } else {
        format!(
            "{} ({} generated catalog + 50 legacy block IDs)",
            benchmark.blocks_tested,
            GENERATED_BLOCKS.len()
        )
    };
    format!(
        "PalmBeachCraft Hardware Benchmark\n\
         Unix timestamp (ms): {timestamp_ms}\n\
         Result: {}\n\
         Duration measured: {:.2} s\n\
         Display: {display}\n\
         Window output: {window_size}\n\
         Window mode and requested present mode: {window_presentation}\n\
         CPU: {cpu_name} ({cpu_cores} cores)\n\
         System RAM total: {system_memory}\n\
         GPU: {adapter}\n\
         Render engine requested: {}\n\
         Render engine active: {}\n\
         Graphics API: {}\n\
         FSR preset: {}\n\
         FSR selected version: {}\n\
         FSR active backend (last encoded path at report time): {}\n\
         Render distance setting: {} chunks\n\
         Terrain LOD and streaming: {streaming_description}\n\
         Shader profile: {}\n\
         Voxel terrain lighting: {}\n\
         Post FX preset: {:?} (saved AA: {}, saved CAS: {:.2})\n\
         Shadow LOD: {:?} (shadows setting: {})\n\
         Frame limit: {}\n\
         Scene seed: 0x{:016X}\n\
         Blocks shown: {blocks_description}\n\
         Scene: {scene_description}\n\
         Route: {route_description}\n\
         Warm-up: {:.0} s | Measured run: {:.0} s\n\
         Frames sampled: {}\n\
         Average FPS: {}\n\
         Minimum observed FPS: {}\n\
         Maximum observed FPS: {}\n\
         1% low FPS: {}\n\
         Frame time average / p99 / min / max: {} / {} / {} / {} ms\n\
         Process CPU average / peak: {} / {} %\n\
         Process CPU work average / p99: {} / {} ms/frame (aggregate across process threads)\n\
         System CPU average / peak: {} / {} %\n\
         Process RAM average / peak: {} / {} GiB\n\
         System RAM average / peak: {} / {} %\n\
         GPU utilization average / peak: {} / {} % ({gpu_busy_source})\n\
         Timestamped GPU spans average / peak: {} / {} ms\n\
         App VRAM allocated peak: {}\n\
         App VRAM reserved peak: {}\n\
         Notes: CPU work is accumulated process CPU time divided by sampled frames, so it may exceed frame time on multi-threaded workloads. CPU and GPU timings can overlap and are not additive frame-time components. Timestamped GPU spans are the sum of Bevy RenderDiagnostics scopes, not a full-frame GPU busy measurement; uninstrumented work, external providers, or spans beyond Bevy's 256-query-per-frame limit may be omitted. GPU utilization uses Windows WDDM process-engine counters or Linux DRM system counters when available. VRAM allocator values cover this app only. benchmark2 is not saved; its empty world remains open after the measurement until you leave it.\n",
        benchmark.finish_reason,
        benchmark.elapsed,
        settings.render_engine_mode().as_str(),
        render_engine::active_mode().as_str(),
        settings.graphics_api_enum().as_str(),
        settings.fsr_mode_enum().short_label(),
        settings.fsr_version_enum().label(),
        if render_engine::fsr_active_for(settings) {
            render_engine::fsr::selection_backend_label(settings.fsr_version_enum())
        } else {
            "Off (no active upscaler)".to_string()
        },
        settings.render_distance,
        settings.shader_profile,
        if render_engine::lightweight_terrain_for(settings) {
            "Lite"
        } else {
            "PBR"
        },
        settings.post_process_preset,
        settings.anti_aliasing,
        settings.cas_strength,
        settings.shadow_budget,
        settings.shadows_enabled,
        settings.frame_limit_label(),
        if benchmark.stage == Stage::EmptyWorld {
            crate::world::BENCHMARK2_SEED
        } else {
            SHOWCASE_SEED
        },
        WARMUP_SECONDS,
        RUN_SECONDS,
        frame_ms.len(),
        optional(average_fps(frame_ms)),
        optional(max_frame_ms.map(|ms| 1000.0 / ms.max(0.001))),
        optional(min_frame_ms.map(|ms| 1000.0 / ms.max(0.001))),
        optional(p99_frame_ms.map(|ms| 1000.0 / ms.max(0.001))),
        optional(mean_frame_ms),
        optional(p99_frame_ms),
        optional(min_frame_ms),
        optional(max_frame_ms),
        optional(average(&benchmark.measurements.process_cpu_percent)),
        optional(maximum(&benchmark.measurements.process_cpu_percent)),
        optional(cpu_work_avg_ms),
        optional(cpu_work_p99_ms),
        optional(average(&benchmark.measurements.system_cpu_percent)),
        optional(maximum(&benchmark.measurements.system_cpu_percent)),
        optional(average(&benchmark.measurements.process_ram_gib)),
        optional(maximum(&benchmark.measurements.process_ram_gib)),
        optional(average(&benchmark.measurements.system_ram_percent)),
        optional(maximum(&benchmark.measurements.system_ram_percent)),
        optional(average(&benchmark.measurements.gpu_busy_percent)),
        optional(maximum(&benchmark.measurements.gpu_busy_percent)),
        optional(gpu_avg_ms),
        optional(maximum(&benchmark.measurements.gpu_ms)),
        optional_u64(maximum_u64(&benchmark.measurements.vram_allocated_bytes)),
        optional_u64(maximum_u64(&benchmark.measurements.vram_reserved_bytes)),
    )
}

fn average(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

fn average_fps(frame_ms: &[f64]) -> Option<f64> {
    average(frame_ms).map(|ms| 1000.0 / ms.max(0.001))
}

fn maximum(values: &[f64]) -> Option<f64> {
    values.iter().copied().reduce(f64::max)
}

fn percentile(values: &[f64], percentile: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let index = ((sorted.len() - 1) as f64 * percentile.clamp(0.0, 1.0)).ceil() as usize;
    sorted.get(index).copied()
}

fn maximum_u64(values: &[u64]) -> Option<u64> {
    values.iter().copied().max()
}

fn optional(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.2}"))
        .unwrap_or_else(|| "N/A".to_string())
}

fn optional_u64(value: Option<u64>) -> String {
    value
        .map(|value| format!("{:.2} MiB", value as f64 / (1024.0 * 1024.0)))
        .unwrap_or_else(|| "N/A".to_string())
}

#[cfg(test)]
mod tests {
    use super::{
        average_fps, benchmark_day_time, cpu_route_position_z, percentile, route_position_z,
        BenchmarkState, Stage, RUN_SECONDS,
    };

    #[test]
    fn cpu_flight_is_repeatable_monotonic_and_clamped() {
        assert_eq!(cpu_route_position_z(-1.0), 4096.0);
        assert_eq!(cpu_route_position_z(0.0), 4096.0);
        assert_eq!(cpu_route_position_z(1.0), 4032.0);
        assert_eq!(cpu_route_position_z(30.0), 2176.0);
        assert_eq!(cpu_route_position_z(RUN_SECONDS), 256.0);
        assert_eq!(cpu_route_position_z(RUN_SECONDS + 10.0), 256.0);
        for second in 1..=60 {
            assert!(
                cpu_route_position_z(second as f64) < cpu_route_position_z((second - 1) as f64)
            );
        }
    }

    #[test]
    fn only_graphics_stage_pauses_streaming() {
        let mut state = BenchmarkState::default();
        assert!(!state.pauses_streaming());
        assert!(!state.streaming_active());
        state.active = true;
        assert!(state.pauses_streaming());
        state.stage = Stage::Streaming;
        assert!(!state.pauses_streaming());
        assert!(state.streaming_active());
        state.active = false;
        assert!(!state.streaming_active());
        assert!(!state.pauses_streaming());
    }

    #[test]
    fn stages_write_distinct_reports() {
        assert_ne!(Stage::Graphics.file_label(), Stage::Streaming.file_label());
    }

    #[test]
    fn route_is_repeatable_and_stays_on_the_fixed_line() {
        assert_eq!(route_position_z(0.0), -16.0);
        assert_eq!(route_position_z(15.0), 47.0);
        assert_eq!(route_position_z(30.0), -16.0);
        assert_eq!(route_position_z(RUN_SECONDS), -16.0);
    }

    #[test]
    fn benchmark_day_time_changes_every_15_seconds_and_stops_at_night() {
        assert_eq!(benchmark_day_time(0.0), 0.0);
        assert_eq!(benchmark_day_time(14.99), 0.0);
        assert_eq!(benchmark_day_time(15.0), 360.0);
        assert_eq!(benchmark_day_time(30.0), 720.0);
        assert_eq!(benchmark_day_time(45.0), 1080.0);
        assert_eq!(benchmark_day_time(60.0), 1080.0);
    }

    #[test]
    fn frame_summary_uses_frame_time_and_p99() {
        let frames = [10.0, 20.0, 10.0, 20.0];
        assert!((average_fps(&frames).unwrap() - 66.66666666666667).abs() < 1e-10);
        assert_eq!(percentile(&frames, 0.99), Some(20.0));
        assert_eq!(percentile(&[], 0.99), None);
    }
}
