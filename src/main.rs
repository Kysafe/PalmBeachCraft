use crate::settings::ShaderEffect;
use bevy::gizmos::AppGizmoBuilder;
use bevy::image::CompressedImageFormats;
mod audio;
mod benchmark;
mod cpu_profile;
mod runtime_paths;
mod chunk_apply_profile;
mod frame_profile;
mod gpu_telemetry;
mod inventory_crafting;
mod inventory_layout;
mod item_debug;
mod lighting;
mod modding;
mod physics;
mod player;
mod player_identity;
mod rain;
mod render_engine;
mod resource_pack;
mod save_load;
mod server;
mod settings;
mod shader_pack;
mod sky;
mod streaming_policy;
mod rt_chunk_budget;
mod ui_hud;
mod ui_mc;
mod wand;
mod weather;
mod world;

use bevy::camera::{
    primitives::{Aabb, Frustum},
    visibility::VisibilitySystems,
};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::{
    CascadeShadowConfigBuilder, DirectionalLightShadowMap, FogVolume, GlobalAmbientLight,
    NotShadowCaster, ShadowFilteringMethod, VolumetricFog, VolumetricLight,
};
use bevy::log::{info, warn};
use bevy::math::Vec3A;
use bevy::pbr::MaterialPlugin;
use bevy::post_process::{
    bloom::{Bloom, BloomPrefilter},
    dof::{DepthOfField, DepthOfFieldMode},
    motion_blur::MotionBlur,
};
use bevy::prelude::*;
use bevy::render::{
    settings::{Backends, PowerPreference},
    RenderPlugin,
};
use bevy::window::{
    CursorGrabMode, CursorOptions, MonitorSelection, PresentMode, PrimaryWindow, WindowMode,
    WindowResolution,
};
use player::{Player, PlayerInput};
use settings::{FrameLimit, GameSettings, GraphicsApi, ShadowBudget};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use world::{ChunkData, ChunkMesh, ChunkMeshes, ChunkWaterMesh, VoxelWorld};

#[derive(Resource, Clone, Copy, Debug)]
pub struct RayTracingConfig {
    pub enabled: bool,
    pub allow_hardware_rt: bool,
}

impl Default for RayTracingConfig {
    fn default() -> Self {
        Self::from_settings(&GameSettings::default())
    }
}

impl RayTracingConfig {
    pub fn from_settings(settings: &GameSettings) -> Self {
        let allow_hardware_rt = !matches!(settings.graphics_api_enum(), GraphicsApi::OpenGl);
        let enabled = allow_hardware_rt
            && match std::env::var("VOXEL_RT") {
                Ok(v) => matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "1" | "true"
                        | "yes"
                        | "on"
                        | "rt"
                        | "pt"
                        | "pathtracing"
                        | "shadows"
                        | "rtshadows"
                ),
                Err(_) => settings.any_rt_requested(),
            };
        Self {
            enabled,
            allow_hardware_rt,
        }
    }
}

#[derive(Resource, Clone, Copy, Debug)]
pub struct MenuMicroscene {
    pub focus: Vec3,
    pub base_offset: Vec3,
}

#[derive(Component, Clone, Copy)]
struct MenuShowcaseLight;

impl Default for MenuMicroscene {
    fn default() -> Self {
        Self {
            focus: Vec3::new(8.5, 68.0, 12.5),
            base_offset: Vec3::new(7.5, 6.8, -11.0),
        }
    }
}

#[derive(Resource, Default)]
pub struct PhotoModeState {
    pub original_transform: Option<Transform>,
    pub original_fov: Option<f32>,
    pub fov_degrees: f32,
    pub avatar_entity: Option<Entity>,
    pub screenshot_pending: bool,
    pub yaw: f32,
    pub pitch: f32,
}

#[derive(Resource)]
pub struct RuntimeSettings(pub GameSettings);

#[derive(Resource)]
pub struct WorldState(pub VoxelWorld);

#[derive(Resource, Default)]
pub struct MultiplayerBlockMirror {
    pub server_address: Option<String>,
    pub snapshots: HashMap<(i32, i32), Vec<world::Block>>,
    fetch_sender: Option<mpsc::Sender<(i32, i32)>>,
    fetch_results: Option<Mutex<mpsc::Receiver<(i32, i32, Result<ChunkData, String>)>>>,
    pending_fetches: HashSet<(i32, i32)>,
    next_poll_at: f64,
    poll_cursor: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AppScreen {
    /// Logo video splash — plays after loading and before the title screen.
    #[default]
    Logo,
    Loading,
    MainMenu,
    Playing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MainMenuPage {
    #[default]
    Title,
    Singleplayer,
    CreateWorld,
    Multiplayer,
    Mods,
    Benchmark,
}

#[derive(Resource)]
pub struct GameSession {
    pub screen: AppScreen,
    pub menu_page: MainMenuPage,
    pub loading_timer: f32,
    pub returning_to_title: bool,
    pub thumbnail_capture_requested: bool,
    pub thumbnail_capture_in_flight: bool,
    pub thumbnail_capture_attempts: u8,
    pub thumbnail_capture_elapsed: f32,
    pub thumbnail_capture_retry_delay: f32,
    pub return_thumbnail_ready: bool,
    pub photo_mode_active: bool,
    pub active_world: Option<save_load::WorldMetadata>,
    pub new_world_name: String,
    pub new_world_seed: String,
    pub new_world_creative: bool,
    pub selected_world_id: Option<String>,
    pub worlds_cache: Vec<save_load::WorldMetadata>,
    pub status_message: String,
    pub editing_name: bool,
    pub editing_seed: bool,
    pub server_address: String,
    pub server_world_name: String,
    pub editing_server_address: bool,
    pub editing_server_world: bool,
    pub connected_server: Option<String>,
    pub seed_counter: u64,
}

impl Default for GameSession {
    fn default() -> Self {
        let worlds = save_load::list_worlds();
        let selected_world_id = worlds.first().map(|w| w.id.clone());
        let next_num = worlds.len() + 1;
        let time_seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0xC0FFEE);
        let seed_counter = time_seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let initial_seed = ((seed_counter >> 24) % 99_999_999).to_string();
        Self {
            screen: AppScreen::Loading,
            menu_page: MainMenuPage::Title,
            loading_timer: 0.0,
            returning_to_title: false,
            thumbnail_capture_requested: false,
            thumbnail_capture_in_flight: false,
            thumbnail_capture_attempts: 0,
            thumbnail_capture_elapsed: 0.0,
            thumbnail_capture_retry_delay: 0.0,
            return_thumbnail_ready: false,
            photo_mode_active: false,
            active_world: None,
            new_world_name: format!("World {next_num}"),
            new_world_seed: initial_seed,
            new_world_creative: false,
            selected_world_id,
            worlds_cache: worlds,
            status_message: String::new(),
            editing_name: false,
            editing_seed: false,
            server_address: format!("127.0.0.1:{}", server::DEFAULT_PORT),
            server_world_name: "shared-world".to_string(),
            editing_server_address: false,
            editing_server_world: false,
            connected_server: None,
            seed_counter,
        }
    }
}

#[derive(Resource, Default)]
pub struct MenuState {
    pub open: bool,
    pub options_open: bool,
    pub draft_settings: Option<GameSettings>,
    pub restart_notice: bool,
}

#[derive(Resource)]
pub struct InventoryState {
    pub open: bool,
    pub inventory: inventory_crafting::Inventory,
    pub crafting_grid: Vec<Option<inventory_crafting::ItemStack>>,
    pub equipment: Vec<Option<inventory_crafting::ItemStack>>,
    pub held: Option<inventory_crafting::ItemStack>,
    pub recipes: Vec<inventory_crafting::Recipe>,
}

impl InventoryState {
    /// Survival death destroys carried items, including temporary UI slots.
    /// Do not use Default here: it grants the initial starter kit.
    pub fn clear_on_death(&mut self) {
        self.inventory.slots.fill(None);
        self.crafting_grid.fill(None);
        self.equipment.fill(None);
        self.held = None;
        self.open = false;
    }
}

impl Default for InventoryState {
    fn default() -> Self {
        Self {
            open: false,
            inventory: inventory_crafting::Inventory::default(),
            crafting_grid: vec![None; 4],
            equipment: vec![None; 8],
            held: None,
            recipes: inventory_crafting::basic_recipes(),
        }
    }
}

#[derive(Resource)]
pub struct ChunkRenderAssets {
    pub material: Handle<shader_pack::VoxelMaterial>,
    pub water_material: Handle<shader_pack::VoxelMaterial>,
    pub tile_size: u32,
    pub texture_layout: Arc<world::BlockTextureLayout>,
    pub texture_layout_revision: u64,
    pub crack_materials: Vec<Handle<StandardMaterial>>,
}

#[derive(Resource)]
pub struct DayTime(pub f32);

#[derive(Resource, Default)]
pub struct ChunkEntityMap {
    pub opaque: HashMap<(i32, i32), Entity>,
    pub water: HashMap<(i32, i32), Entity>,
    pub rebuild_queue: VecDeque<(i32, i32)>,
    pub rebuild_set: HashSet<(i32, i32)>,
    /// Background rebuilds parked outside the view zone; they rejoin the queue
    /// when their chunk enters the on-screen + border area (see `stream_chunks`).
    pub deferred_rebuilds: HashSet<(i32, i32)>,
    pub edit_revisions: HashMap<(i32, i32), u64>,
    pub last_shadow_caster_origin: Option<(i32, i32, i32)>,
    pub last_evict_chunk: Option<(i32, i32)>,
    pub last_evict_radius: i32,
    pub cached_spiral_radius: i32,
    pub cached_spiral: Vec<(i32, i32)>,
    pub all_loaded_at: Option<(i32, i32, i32)>,
    pub last_world_id: Option<String>,
    pub last_texture_layout_revision: Option<u64>,
    pub last_rt_mesh_signature: Option<(bool, bool)>,
    pub simplified_chunks: HashSet<(i32, i32)>,
    last_lod_origin: Option<((i32, i32), Option<i32>)>,
}

impl ChunkEntityMap {
    pub fn queue_rebuild(&mut self, key: (i32, i32)) {
        if self.rebuild_set.insert(key) {
            self.rebuild_queue.push_back(key);
        }
    }

    fn invalidate_rebuild(&mut self, key: (i32, i32)) {
        let revision = self.edit_revisions.entry(key).or_default();
        *revision = revision.wrapping_add(1);
        self.queue_rebuild(key);
    }

    pub fn clear(&mut self) {
        self.opaque.clear();
        self.water.clear();
        self.rebuild_queue.clear();
        self.rebuild_set.clear();
        self.deferred_rebuilds.clear();
        self.edit_revisions.clear();
        self.last_shadow_caster_origin = None;
        self.last_evict_chunk = None;
        self.last_evict_radius = 0;
        self.all_loaded_at = None;
        self.last_world_id = None;
        self.last_texture_layout_revision = None;
        self.simplified_chunks.clear();
        self.last_lod_origin = None;
    }
}

// A small session-local cache of evicted voxel data (~37 MiB at 96 chunks).
// Render meshes are not cached: their borders, LOD and pipeline may change.
const CHUNK_CACHE_CAPACITY: usize = 96;

#[derive(Default)]
struct ChunkDataCache {
    recent: VecDeque<ChunkData>,
    hits: u64,
}

impl ChunkDataCache {
    fn remember(&mut self, chunk: ChunkData) {
        let key = (chunk.cx, chunk.cz);
        if let Some(index) = self.recent.iter().position(|c| (c.cx, c.cz) == key) {
            self.recent.remove(index);
        }
        if self.recent.len() >= CHUNK_CACHE_CAPACITY {
            self.recent.pop_front();
        }
        self.recent.push_back(chunk);
    }

    fn take(&mut self, key: (i32, i32)) -> Option<ChunkData> {
        let index = self.recent.iter().position(|c| (c.cx, c.cz) == key)?;
        let chunk = self.recent.remove(index)?;
        self.hits = self.hits.saturating_add(1);
        Some(chunk)
    }
}

enum ChunkJob {
    Generate {
        cx: i32,
        cz: i32,
        seed: u64,
        tile_size: u32,
        texture_layout: Arc<world::BlockTextureLayout>,
        world_id: Option<String>,
        server_address: Option<String>,
        cached: Option<ChunkData>,
        generation: u64,
        mesh_signature: (bool, bool),
        simplified: bool,
    },
    Rebuild {
        cx: i32,
        cz: i32,
        tile_size: u32,
        texture_layout: Arc<world::BlockTextureLayout>,
        generation: u64,
        mesh_signature: (bool, bool),
        simplified: bool,
        revision: u64,
        center: ChunkData,
        borders: world::ChunkBorders,
    },
}

impl ChunkJob {
    fn generation(&self) -> u64 {
        match self {
            Self::Generate { generation, .. } | Self::Rebuild { generation, .. } => *generation,
        }
    }
}

struct PreparedStreamMeshes {
    simplified: bool,
    opaque: Option<world::PreparedChunkMesh>,
    water: Option<world::PreparedChunkMesh>,
}

impl PreparedStreamMeshes {
    fn new(
        ChunkMeshes { opaque, water }: ChunkMeshes,
        (solari, rt_bvh): (bool, bool),
        simplified: bool,
    ) -> Self {
        Self {
            simplified,
            opaque: (!opaque.is_empty()).then(|| opaque.prepare_opaque_for(solari, rt_bvh)),
            water: (!water.is_empty()).then(|| water.prepare_water_for(rt_bvh)),
        }
    }
}

struct GeneratedChunk {
    ready_since: Option<Instant>,
    cx: i32,
    cz: i32,
    data: ChunkData,
    mesh: PreparedStreamMeshes,
}

struct RebuiltChunk {
    ready_since: Option<Instant>,
    cx: i32,
    cz: i32,
    revision: u64,
    mesh: PreparedStreamMeshes,
}

enum ChunkResult {
    Generated {
        cx: i32,
        cz: i32,
        generation: u64,
        data: ChunkData,
        blocks_are_air: bool,
        mesh: PreparedStreamMeshes,
    },
    Rebuilt {
        cx: i32,
        cz: i32,
        generation: u64,
        revision: u64,
        mesh: PreparedStreamMeshes,
    },
}

#[derive(Resource)]
pub struct ChunkStreamer {
    jobs: mpsc::Sender<ChunkJob>,
    results: Mutex<mpsc::Receiver<ChunkResult>>,
    ready: Vec<GeneratedChunk>,
    ready_set: HashSet<(i32, i32)>,
    ready_rebuilds: Vec<RebuiltChunk>,
    cache: ChunkDataCache,
    pub pending: HashSet<(i32, i32)>,
    pub rebuilding: HashSet<(i32, i32)>,
    pub generation: u64,
    active_generation: Arc<AtomicU64>,
    pub worker_count: usize,
    activity: streaming_policy::WorkerActivity,
}

impl ChunkStreamer {
    pub fn active_workers(&self) -> usize {
        self.activity.active()
    }

    pub fn ready_count(&self) -> usize {
        self.ready.len()
    }

    pub fn ready_rebuild_count(&self) -> usize {
        self.ready_rebuilds.len()
    }

    pub fn cache_stats(&self) -> (usize, u64) {
        (self.cache.recent.len(), self.cache.hits)
    }

    pub fn reset(&mut self) {
        self.cache = ChunkDataCache::default();
        self.reset_jobs();
    }

    fn reset_jobs(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.active_generation.store(self.generation, Ordering::Relaxed);
        self.pending.clear();
        self.rebuilding.clear();
        self.ready.clear();
        self.ready_set.clear();
        self.ready_rebuilds.clear();
        if let Ok(receiver) = self.results.lock() {
            while receiver.try_recv().is_ok() {}
        }
    }

    fn new(worker_count: usize) -> Self {
        let (job_tx, job_rx) = mpsc::channel::<ChunkJob>();
        let (result_tx, result_rx) = mpsc::channel::<ChunkResult>();
        let shared_jobs = Arc::new(Mutex::new(job_rx));
        let active_generation = Arc::new(AtomicU64::new(0));
        let worker_count = worker_count.max(1);
        let activity = streaming_policy::WorkerActivity::default();
        for index in 0..worker_count {
            let activity = activity.clone();
            let jobs = Arc::clone(&shared_jobs);
            let results = result_tx.clone();
            let current_generation = Arc::clone(&active_generation);
            let _worker = thread::Builder::new()
                .name(format!("pbc-chunk-{index}"))
                .spawn(move || loop {
                    let job = match jobs.lock() {
                        Ok(receiver) => receiver.recv(),
                        Err(_) => return,
                    };
                    let Ok(job) = job else { return };
                    let job_generation = job.generation();
                    if job_generation != current_generation.load(Ordering::Relaxed) {
                        continue;
                    }
                    let _active_job = activity.enter();
                    let out = match job {
                        ChunkJob::Generate {
                            cx,
                            cz,
                            seed,
                            tile_size,
                            texture_layout,
                            world_id,
                            server_address,
                            cached,
                            generation,
                            mesh_signature,
                            simplified,
                        } => {
                            let generator = VoxelWorld::new(seed, Default::default());
                            let data = {
                                let _profile =
                                    crate::cpu_profile::span("chunk_worker_generate_or_load");
                                if let Some(mut cached) = cached {
                                    // The old light arrays include incoming light from the previous
                                    // neighbours. Start with local light and stitch the current borders
                                    // after insertion, rather than retaining old torches/sky shadows.
                                    lighting::compute_chunk_light(&mut cached);
                                    cached
                                } else {
                                    server_address
                                        .as_deref()
                                        .and_then(|address| server::fetch_chunk(address, cx, cz).ok())
                                        .unwrap_or_else(|| {
                                            save_load::generate_or_load_chunk(
                                                world_id.as_deref(), &generator, cx, cz,
                                            )
                                        })
                                }
                            };
                            // Generation/loading may finish after a world switch.
                            // Avoid spending CPU on meshing a result we must discard.
                            if generation != current_generation.load(Ordering::Relaxed) {
                                continue;
                            }
                            let blocks_are_air =
                                data.blocks.iter().all(|b| *b == world::Block::AIR);
                            let mesh = if blocks_are_air {
                                PreparedStreamMeshes { simplified, opaque: None, water: None }
                            } else {
                                let mesh = {
                                    let _profile =
                                        crate::cpu_profile::span("chunk_worker_mesh_build");
                                    world::build_stream_chunk_mesh(
                                        &data,
                                        &generator,
                                        tile_size,
                                        texture_layout.as_ref(),
                                        simplified,
                                    )
                                };
                                let _profile = crate::cpu_profile::span("chunk_worker_mesh_prepare");
                                PreparedStreamMeshes::new(mesh, mesh_signature, simplified)
                            };
                            ChunkResult::Generated {
                                cx,
                                cz,
                                generation,
                                data,
                                blocks_are_air,
                                mesh,
                            }
                        }
                        ChunkJob::Rebuild {
                            cx,
                            cz,
                            tile_size,
                            texture_layout,
                            generation,
                            mesh_signature,
                            simplified,
                            revision,
                            center,
                            borders,
                        } => {
                            let mesh = {
                                let _profile =
                                    crate::cpu_profile::span("chunk_worker_rebuild_mesh");
                                world::build_chunk_mesh_with_borders(
                                    &center,
                                    &borders,
                                    tile_size,
                                    texture_layout.as_ref(),
                                    simplified,
                                )
                            };
                            let _profile = crate::cpu_profile::span("chunk_worker_rebuild_prepare");
                            let mesh = PreparedStreamMeshes::new(mesh, mesh_signature, simplified);
                            ChunkResult::Rebuilt {
                                cx,
                                cz,
                                generation,
                                revision,
                                mesh,
                            }
                        }
                    };
                    if job_generation == current_generation.load(Ordering::Relaxed)
                        && results.send(out).is_err()
                    {
                        return;
                    }
                })
                .expect("failed to start chunk worker");
        }
        Self {
            jobs: job_tx,
            results: Mutex::new(result_rx),
            ready: Vec::new(),
            ready_set: HashSet::new(),
            ready_rebuilds: Vec::new(),
            cache: ChunkDataCache::default(),
            pending: HashSet::new(),
            rebuilding: HashSet::new(),
            generation: 0,
            active_generation,
            worker_count,
            activity,
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if server::should_start(&args) {
        if let Err(error) = server::run_from_args(&args) {
            eprintln!("server error: {error}");
            std::process::exit(1);
        }
        return;
    }

    let asset_path = match runtime_paths::initialize() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("Cannot start PalmBeachCraft: {error}");
            std::process::exit(1);
        }
    };
    if cpu_profile::enabled() {
        cpu_profile::write_line("[cpu-profile] Session started; automatic diagnostic log enabled.");
    }
    eprintln!("[player] Display name: {}", player_identity::display_name());
    let settings = GameSettings::load_or_default("settings.json");
    let chosen_backends = render_backends(&settings);
    let mut rt_config = RayTracingConfig::from_settings(&settings);
    if chosen_backends == Backends::GL {
        rt_config.allow_hardware_rt = false;
        rt_config.enabled = false;
    }
    let mod_registry = modding::ModManager::discover("mods");
    for issue in &mod_registry.issues {
        warn!("mod loader: {issue}");
    }
    let pack_dir = settings
        .resource_pack
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("resourcepacks"));
    let pack =
        resource_pack::ResourcePack::load_selected(&pack_dir, settings.selected_pack.as_deref());
    for warning in &pack.warnings {
        warn!("resource pack: {warning}");
    }
    let shader_state = shader_pack::ShaderPackState::discover(
        &shader_pack::shader_pack_dir(settings.resource_pack.as_deref()),
        settings.shaders_enabled,
        &settings.shader_profile,
    );
    info!(
        "Shader pack: {} (enabled={}, profile={}, api={}, rt={})",
        shader_state.pack_title,
        shader_state.enabled,
        shader_state.profile.as_str(),
        settings.graphics_api_enum().as_str(),
        rt_config.enabled
    );
    let music_library = audio::MusicLibrary::discover("assets/music");
    info!(
        "Music library: {} album(s) discovered",
        music_library.albums.len()
    );
    let initial_muted = settings.muted;

    let available_cpus = thread::available_parallelism().map_or(1, |n| n.get());
    let streamer_threads = streaming_policy::worker_count(settings.chunk_threads, available_cpus);
    info!("Chunk workers: {streamer_threads}, available logical CPUs: {available_cpus}");

    let initial_shadow_size = shadow_layout(&settings, shader_state.profile).0;

    let init_w = settings.window_width.clamp(640, 7680);
    let init_h = settings.window_height.clamp(480, 4320);
    let init_mode = if settings.fullscreen {
        WindowMode::BorderlessFullscreen(MonitorSelection::Primary)
    } else {
        WindowMode::Windowed
    };
    let init_present = match settings.frame_limit_mode() {
        FrameLimit::VSync => PresentMode::AutoVsync,
        FrameLimit::Fps(_) | FrameLimit::Unlimited => PresentMode::AutoNoVsync,
    };
    let manual_gui_scale = ui_mc::gui_manual_scale(settings.gui_scale_step);

    let mut app = App::new();
    app
        .insert_resource(rt_config)
        .insert_resource(RuntimeSettings(settings))
        .insert_resource(ui_mc::GuiScaleMode { manual_scale: manual_gui_scale })
        .insert_resource(WorldState(VoxelWorld::new(
            0xC0FFEE,
            mod_registry.blocks.clone(),
        )))
        .insert_resource(MultiplayerBlockMirror::default())
        .insert_resource(world::FluidSimulationClock::default())
        .insert_resource(GameSession::default())
        .insert_resource(MenuState::default())
        .insert_resource(MenuMicroscene::default())
        .insert_resource(PhotoModeState::default())
        .insert_resource(InventoryState::default())
        .insert_resource(player::MiningState::default())
        .insert_resource(item_debug::ItemDebugState::default())
        .insert_resource(wand::WandState::default())
        .insert_resource(ui_hud::FpsTracker::default())
        .insert_resource(ui_hud::CpuThreadTracker::default())
        .insert_resource(gpu_telemetry::GpuTelemetry::default())
        .insert_resource(weather::WeatherState::default())
        .insert_resource(DayTime(1080.0))
        .insert_resource(ChunkStreamer::new(streamer_threads))
        .insert_resource(ChunkEntityMap::default())
        .insert_resource(GlobalAmbientLight {
            color: Color::WHITE,
            brightness: 16.0,
            ..default()
        })
        .insert_resource(ClearColor(Color::srgb(0.025, 0.035, 0.075)))
        .insert_resource(DirectionalLightShadowMap {
            size: initial_shadow_size,
        })
        .insert_resource(mod_registry)
        .insert_resource(pack)
        .insert_resource(shader_state)
        .insert_resource(music_library)
        .insert_resource(audio::AudioState {
            muted: initial_muted,
            ..default()
        })
        .insert_resource(audio::MusicPlayerState::default())
        .insert_resource(audio::AmbientSoundState::default())
        .init_resource::<ui_mc::McUiState>()
        .init_resource::<benchmark::BenchmarkState>()
        .add_plugins(render_engine::ffx_vk::FfxVulkanInitPlugin)
        .add_plugins(
            DefaultPlugins
                .build()
                .disable::<bevy::ui_widgets::MenuPlugin>()
                .set(frame_profile::log_plugin())
                .set(bevy::asset::AssetPlugin {
                    file_path: asset_path.to_string_lossy().into_owned(),
                    ..default()
                })
                .set(RenderPlugin {
                    render_creation: render_engine::ffx_vk::build_render_creation(
                        chosen_backends,
                        PowerPreference::HighPerformance,
                    ),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "PalmBeachCraft - PalmBeach Engine".into(),
                        resolution: WindowResolution::new(init_w, init_h),
                        mode: init_mode,
                        present_mode: init_present,
                        ..default()
                    }),
                    ..default()
                }),
        )
        .insert_gizmo_config(
            ChunkWireframeGizmos,
            GizmoConfig {
                depth_bias: -0.0002,
                ..default()
            },
        )
        .add_systems(
            PostUpdate,
            draw_chunk_wireframe.after(VisibilitySystems::CheckVisibility),
        )
        .add_plugins(render_engine::RenderEnginePlugin)
        .add_plugins(frame_profile::FrameProfilePlugin)
        .add_plugins(rain::RainPlugin)
        .add_plugins(MaterialPlugin::<shader_pack::VoxelMaterial>::default())
        .add_plugins(MaterialPlugin::<sky::SkyMaterial>::default())
        .add_plugins((
            bevy::diagnostic::FrameTimeDiagnosticsPlugin::default(),
            ui_hud::PerformanceMonitorPlugin,
            bevy::diagnostic::SystemInformationDiagnosticsPlugin,
            bevy::render::diagnostic::MeshAllocatorDiagnosticPlugin,
        ))
        .add_observer(ui_hud::handle_world_card_scroll)
        .add_systems(
            Startup,
            (
                render_engine::initialize,
                setup,
                ui_hud::setup_ui,
                ui_mc::setup_mc_font,
                ui_mc::setup_logo_splash,
                ui_mc::setup_option_tooltip,
            )
                .chain(),
        )
        .add_systems(
            Update,
            (
                ui_hud::update_loading_screen,
                ui_hud::main_menu_actions,
                ui_hud::pause_menu_actions,
                ui_hud::options_actions,
                ui_hud::toggle_pause,
                ui_hud::handle_hotbar,
                ui_hud::inventory_interactions,
                ui_hud::scroll_creative_catalog.after(ui_hud::inventory_interactions),
                ui_hud::refresh_hud.after(benchmark::finish_requested),
                ui_hud::update_title_effects,
                ui_hud::update_stone_buttons,
                ui_hud::sync_menu_visibility
                    .after(ui_hud::update_loading_screen)
                    .after(ui_hud::main_menu_actions)
                    .after(ui_hud::pause_menu_actions)
                    .after(ui_hud::options_actions)
                    .after(ui_hud::toggle_pause)
                    .after(benchmark::start_requested)
                    .after(benchmark::finish_requested)
                    .after(ui_hud::handle_hotbar)
                    .after(ui_hud::inventory_interactions)
                    .after(ui_hud::refresh_hud),
                ui_hud::update_photo_mode_hud,
                ui_mc::play_logo_splash.before(ui_hud::update_loading_screen),
                ui_mc::mc_button_hover,
                ui_hud::update_option_tooltip.after(ui_mc::sync_mc_visibility),
                ui_mc::apply_mc_font,
                ui_mc::mc_nav_actions,

                ui_mc::sync_mc_visibility
                    .after(ui_mc::mc_nav_actions)
                    .after(ui_hud::toggle_pause)
                    .after(ui_hud::sync_menu_visibility),
                ui_hud::apply_fov,
            ),
        )
        .add_systems(Update, ui_mc::update_mc_nav_labels)
        .add_systems(Update, (
            ui_mc::sync_graphics_sliders.after(ui_mc::sync_mc_visibility),
            ui_mc::scroll_settings_panel.after(ui_mc::sync_mc_visibility),
        ))
        .add_systems(
            Update,
            (
                ui_hud::sync_inventory_overlay
                    .after(ui_hud::toggle_pause)
                    .after(ui_hud::main_menu_actions)
                    .after(ui_hud::pause_menu_actions)
                    .before(ui_hud::refresh_hud)
                    .before(ui_mc::apply_mc_font),
                ui_hud::inventory_ui_interactions.before(ui_hud::inventory_interactions),
            ).chain(),
        )
        .add_systems(
            Update,
            (
                ui_hud::sync_inventory_catalog
                    .after(ui_hud::inventory_ui_interactions)
                    .after(ui_hud::scroll_creative_catalog),
                ui_hud::layout_compact_inventory.after(ui_hud::inventory_ui_interactions),
            ),
        )
        .add_systems(
            Update,
            (
                benchmark::start_requested,
                benchmark::tick.after(ui_hud::toggle_pause),
                benchmark::finish_requested,
            )
                .chain()
                .after(ui_hud::main_menu_actions),
        )
        .add_systems(
            Update,
            ui_mc::update_auto_gui_scale
                .after(ui_mc::sync_graphics_sliders)
                .after(ui_hud::main_menu_actions),
        )
        .add_systems(
            Update,
            (
                ui_hud::sync_world_cards.after(ui_hud::main_menu_actions),
                ui_hud::send_world_card_scroll,
                capture_world_thumbnail
                    .after(ui_hud::main_menu_actions)
                    .after(ui_hud::pause_menu_actions)
                    .after(ui_hud::sync_menu_visibility),
            ),
        )
        .add_systems(
            Update,
            (
                update_menu_microscene_camera,
                sync_menu_showcase_lights,
                player::photo_mode_controls
                    .after(ui_hud::toggle_pause)
                    .after(ui_hud::sync_menu_visibility),
                player::mouse_look,
                player::move_player,
                player::block_interaction,
                player::sync_block_crack_overlay.after(player::block_interaction),
                player::update_held_torch_light
                    .after(player::mouse_look)
                    .after(player::move_player)
                    .after(ui_hud::handle_hotbar),
                audio::update_ambient_sounds.after(player::move_player),
                audio::update_audio_and_music
                    .after(player::move_player)
                    .after(player::block_interaction)
                    .after(audio::update_ambient_sounds)
                    .after(weather::update_weather)
                    .after(ui_hud::main_menu_actions)
                    .after(ui_hud::pause_menu_actions)
                    .after(ui_hud::options_actions)
                    .after(ui_hud::inventory_interactions),
                simulate_fluids
                    .after(player::block_interaction)
                    .before(stream_chunks),
                update_day_night,
                weather::update_weather,
                update_object_shadow_and_lod,
            ),
        )
        .add_systems(
            Update,
            (
                sky::update_sky_dome,
                update_shader_uniforms.after(weather::update_weather),
                sync_quality_profile.after(render_engine::RenderEngineSyncSet),
                sync_window_settings,
                quick_save_shortcut,
                stream_chunks
                    .after(benchmark::finish_requested)
                    .after(player::block_interaction)
                    .after(render_engine::RenderEngineSyncSet)
                    .after(ui_hud::toggle_pause)
                    .after(ui_hud::pause_menu_actions),
                item_debug::handle_report_input.after(ui_hud::toggle_pause),
                item_debug::sync_dialog_ui,
                wand::handle_wand_hotkeys.after(player::block_interaction),
                wand::sync_wand_box.after(player::block_interaction),
                wand::draw_wand_box.after(player::block_interaction),
            ),
        )
        .add_systems(
            Update,
            sync_multiplayer_block_edits
                .after(player::block_interaction)
                .after(simulate_fluids)
                .before(stream_chunks),
        )
        .add_systems(First, profile_frame_interval)
        .add_systems(Last, pace_frame_rate);
    // Startup-only A/B switch. Keep CPU/RAM/VRAM telemetry and default benchmark
    // behavior intact; plugin hot-unloading at F3 toggles is not supported.
    if std::env::var("PBC_RENDER_DIAGNOSTICS").as_deref() != Ok("0") {
        app.add_plugins(bevy::render::diagnostic::RenderDiagnosticsPlugin);
    }
    frame_profile::configure_comparison(&mut app);
    app.run();
}

fn render_backends(settings: &GameSettings) -> Backends {
    if let Ok(requested) = std::env::var("VOXEL_WGPU_BACKEND") {
        match requested.to_ascii_lowercase().as_str() {
            "vulkan" | "vk" => return Backends::VULKAN,
            "dx12" | "directx12" => return Backends::DX12,
            "gl" | "opengl" => return Backends::GL,
            // Resolve auto through the same explicit adapter probe below so BC formats can be
            // enabled only after selecting Vulkan/DX12; PRIMARY could silently choose OpenGL.
            "auto" | "primary" => {}
            other => {
                eprintln!("Unknown VOXEL_WGPU_BACKEND='{other}', defaulting to Vulkan");
                return Backends::VULKAN;
            }
        }
    }
    let requested = match settings.graphics_api_enum() {
        GraphicsApi::Vulkan => Backends::VULKAN,
        GraphicsApi::Dx12 => Backends::DX12,
        GraphicsApi::OpenGl => Backends::GL,
        GraphicsApi::Auto => Backends::PRIMARY,
    };
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    if requested != Backends::GL {
        // Probe the primary backends before Bevy's renderer initialization,
        // which otherwise aborts if the requested instance has no adapter.
        // Keep the existing FidelityFX raw Vulkan path whenever it is available.
        let available = |backends| {
            let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
            descriptor.backends = backends;
            let instance = wgpu::Instance::new(descriptor);
            bevy::tasks::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })).is_ok()
        };
        #[cfg(target_os = "windows")]
        let candidates = if requested == Backends::DX12 {
            [Backends::DX12, Backends::VULKAN]
        } else {
            [Backends::VULKAN, Backends::DX12]
        };
        #[cfg(target_os = "linux")]
        let candidates = [Backends::VULKAN];
        if let Some(backend) = candidates.into_iter().find(|&backend| available(backend)) {
            return backend;
        }
        eprintln!("No Vulkan/DX12 adapter found; trying OpenGL Compatibility Mode.");
        return Backends::GL;
    }
    requested
}

fn setup(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<shader_pack::VoxelMaterial>>,
    mut std_materials: ResMut<Assets<StandardMaterial>>,
    mut sky_materials: ResMut<Assets<sky::SkyMaterial>>,
    mut images: ResMut<Assets<Image>>,
    compressed_image_formats: Res<bevy::image::CompressedImageFormatSupport>,
    mut world: ResMut<WorldState>,
    mut entity_map: ResMut<ChunkEntityMap>,
    settings: Res<RuntimeSettings>,
    pack: Res<resource_pack::ResourcePack>,
    shader_state: Res<shader_pack::ShaderPackState>,
    mut windows: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    if let Ok(mut window) = windows.single_mut() {
        window.visible = true;
        window.grab_mode = CursorGrabMode::None;
    }

    let microscene = setup_menu_microscene_chunks(&mut world.0);
    commands.insert_resource(microscene);
    let glowstone = world::Block::from_item_id("glowstone").unwrap_or(world::Block::TORCH);
    for (x, color) in [
        (3, Color::srgb(1.0, 0.66, 0.34)),
        (14, Color::srgb(0.52, 0.76, 1.0)),
    ] {
        let lamp_y = (48..=100)
            .rev()
            .find(|&y| world.0.block_at_world(x, y, 11) == glowstone)
            .unwrap_or(71);
        commands.spawn((
            MenuShowcaseLight,
            PointLight {
                color,
                intensity: 2_400.0,
                range: 18.0,
                radius: 0.35,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_xyz(x as f32 + 0.5, lamp_y as f32 + 0.5, 11.5),
            Visibility::Visible,
        ));
    }

    let (wave, warmth, sat, shadow, bloom_intensity) = shader_state.profile.params();
    let (ao_strength, hemisphere_intensity, _fog_density, profile_level) =
        shader_state.profile.extended_params();
    let enabled_flag = u32::from(settings.0.active_shader_effects() != 0);

    let cam_pos = microscene.focus + microscene.base_offset;
    let cam_look = microscene.focus + Vec3::new(0.0, -0.4, 2.5);
    let mut cam = commands.spawn((
        Camera3d::default(),
        sky::SkyUniform::default(),
        Transform::from_translation(cam_pos).looking_at(cam_look, Vec3::Y),
        Msaa::Off,
        if render_engine::active_mode().uses_solari_gi() {
            match settings.0.rt_fx_tonemapper {
                crate::settings::RtTonemapper::Aces => Tonemapping::AcesFitted,
                crate::settings::RtTonemapper::AgX => Tonemapping::AgX,
            }
        } else {
            Tonemapping::None
        },
        bevy::render::view::DebandDither::Disabled,
        bevy::camera::Hdr,
        render_engine::bsl_post::BslPostSettings {
            shader_effects: enabled_flag,
            exposure: settings.0.bsl_exposure.clamp(-6.0, 6.0),
            gamma: settings.0.gamma.clamp(0.4, 2.5),
            saturation: settings.0.saturation.clamp(0.3, 1.8),
            vignette: if enabled_flag != 0 && settings.0.shader_effect(ShaderEffect::Vignette) {
                1.06
            } else {
                0.0
            },
            lens_flare: if enabled_flag != 0 && settings.0.shader_effect(ShaderEffect::LensFlare) {
                1.0
            } else {
                0.0
            },
            ..default()
        },
        Bloom {
            intensity: if render_engine::rt_active() && settings.0.rt_fx_bloom_enabled {
                f32::from(settings.0.rt_fx_bloom_strength) / 100.0
            } else if render_engine::rt_active() {
                0.0
            } else if shader_state.enabled
                && settings.0.bloom_enabled
                && !settings.0.render_engine_mode().uses_raytracing()
                && !render_engine::ultra_active()
            {
                bloom_intensity
            } else {
                0.0
            },
            low_frequency_boost: 0.5,
            prefilter: BloomPrefilter {
                threshold: 1.12,
                threshold_softness: 0.35,
            },
            ..Bloom::NATURAL
        },
        DistanceFog {
            color: Color::srgba(0.025, 0.035, 0.075, 1.0),
            falloff: FogFalloff::Linear {
                start: 18.0,
                end: 68.0,
            },
            ..default()
        },
        shadow_filter(settings.0.shadow_budget),
        Player::default(),
        PlayerInput::default(),
    ));

    render_engine::configure_camera(&mut cam, &settings.0);
    let fsr_active = render_engine::fsr_active_for(&settings.0);
    let mb_mode = settings.0.motion_blur_mode();
    if render_engine::raster_motion_blur(&settings.0, render_engine::active_mode(), fsr_active) {
        cam.insert(MotionBlur {
            shutter_angle: mb_mode.shutter_angle(),
            samples: mb_mode.samples(),
        });
    }

    if !fsr_active
        && shader_state.enabled
        && shader_state.profile.use_volumetric_fog()
        && settings.0.shader_effect(ShaderEffect::VolumetricFog)
    {
        cam.insert(VolumetricFog {
            ambient_intensity: 0.008,
            step_count: if profile_level >= 3 { 48 } else { 32 },
            jitter: 0.5,
            ..default()
        });
    }
    if !fsr_active
        && shader_state.enabled
        && shader_state.profile.use_dof()
        && settings.0.shader_effect(ShaderEffect::DepthOfField)
    {
        cam.insert(DepthOfField {
            mode: DepthOfFieldMode::Gaussian,
            focal_distance: 28.0,
            aperture_f_stops: 11.0,
            max_circle_of_confusion_diameter: 4.0,
            max_depth: 180.0,
            ..default()
        });
    }

    let sun_shadows = settings.0.shadows_enabled
        && !render_engine::ultra_active()
        && !settings.0.render_engine_mode().uses_raytracing();
    let mut sun = commands.spawn((
        DirectionalLight {
            illuminance: 6000.0,
            shadow_maps_enabled: sun_shadows,
            shadow_depth_bias: 0.018,
            shadow_normal_bias: 0.25,
            ..default()
        },
        shadow_cascade_builder(&settings.0, shader_state.profile).build(),
        Transform::from_rotation(Quat::from_euler(EulerRot::XYZ, -0.9, -0.7, 0.0)),
    ));
    if render_engine::rt_active() {
        // Solari samples this angular diameter as an area light, producing
        // softer distance-dependent penumbrae without removing tree shadows.
        sun.insert(bevy::light::SunDisk { angular_size: RT_SUN_ANGULAR_DIAMETER, intensity: 1.0 });
    }
    if sun_shadows
        && !fsr_active
        && settings.0.shader_effect(ShaderEffect::SunShafts)
        && shader_state.enabled
        && shader_state.profile.use_volumetric_fog()
        && settings.0.shader_effect(ShaderEffect::VolumetricFog)
    {
        sun.insert(VolumetricLight);
    }

    commands.spawn((
        FogVolume {
            density_factor: if !fsr_active
                && shader_state.enabled
                && shader_state.profile.use_volumetric_fog()
                && settings.0.shader_effect(ShaderEffect::VolumetricFog)
            {
                0.003
            } else {
                0.0
            },
            scattering: 0.32,
            absorption: 0.02,
            scattering_asymmetry: 0.72,
            fog_color: Color::srgb(0.04, 0.06, 0.12),
            light_tint: Color::srgb(0.75, 0.80, 0.95),
            light_intensity: 0.65,
            ..default()
        },
        Transform::from_translation(cam_pos).with_scale(Vec3::new(160.0, 96.0, 160.0)),
    ));

    let star_map = render_engine::environment_textures::load_starmap(
        &mut images,
        compressed_image_formats.0,
    );
    let water_normal =
        render_engine::environment_textures::load(&mut images, "water_normal.jpg", false);
    sky::spawn_sky_dome(
        &mut commands,
        &mut meshes,
        &mut sky_materials,
        &shader_state,
        star_map,
    );

    let item_icons = pack.build_item_icons(&mut images);
    commands.insert_resource(item_icons);
    let hud_sprites = pack.build_hud_sprites(&mut images);
    commands.insert_resource(hud_sprites);
    let crack_assets = pack.build_block_cracks(&mut images);
    let mut crack_materials = Vec::with_capacity(crack_assets.stages.len());
    for tex in &crack_assets.stages {
        crack_materials.push(std_materials.add(StandardMaterial {
            base_color: Color::srgba(0.62, 0.62, 0.62, 0.90),
            base_color_texture: Some(tex.clone()),
            alpha_mode: AlphaMode::Blend,
            perceptual_roughness: 0.95,
            reflectance: 0.05,
            ..default()
        }));
    }
    commands.insert_resource(crack_assets);
    commands.insert_resource(audio::AudioBank::load(&asset_server));

    let mut atlas = pack.build_block_atlas(&settings.0.pbr_format);
    atlas.compress_bc7(compressed_image_formats.0.contains(CompressedImageFormats::BC));
    let atlas_cell = atlas.tile_size;
    let texture_layout = Arc::new(atlas.texture_layout);
    let texture_handle = images.add(atlas.image);
    let normal_handle = images.add(atlas.normal_height_image);
    let orm_handle = images.add(atlas.orm_image);
    let specular_handle = images.add(atlas.specular_image);
    let animation_handle = images.add(atlas.animation_image);

    let ambient_light = settings.0.ambient_light.clamp(0.0, 2.0);
    let active_effects = settings.0.active_shader_effects();
    let caustics_threshold = f32::from(settings.0.caustics_threshold.clamp(12, 70)) / 100.0;
    let caustics_speed = f32::from(settings.0.caustics_speed.clamp(50, 400)) / 100.0;
    let caustics_brightness = f32::from(settings.0.caustics_brightness.min(100)) / 100.0;
    let rt_colored_glass = render_engine::rt_active()
        && settings
            .0
            .solari_quality(render_engine::active_mode())
            .rt_colored_glass;
    let material = materials.add(shader_pack::VoxelMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(texture_handle.clone()),
            alpha_mode: AlphaMode::Mask(0.5),
            perceptual_roughness: 0.96,
            reflectance: 0.08,
            ..default()
        },
        extension: shader_pack::VoxelShaderExtension {
            settings: shader_pack::VoxelShaderUniform {
                caustics_threshold,
                enabled: enabled_flag,
                is_water: 0,
                sun_factor: 1.0,
                water_wave_strength: wave,
                warmth,
                saturation: sat,
                shadow_boost: shadow,
                ao_strength,
                hemisphere_intensity,
                caustics_speed,
                profile_level,
                ambient_light,
                freeze_geometry: 0.0,
                effects: active_effects,
                caustics_brightness,
                lightweight: u32::from(render_engine::lightweight_terrain_for(&settings.0)),
                // Start sucho — deszcz przyjdzie losowo via WeatherState
                overdrive_wetness: 0.0,
                rain_intensity: 0.0,
                rt_colored_glass: u32::from(rt_colored_glass),
                rt_mode: u32::from(render_engine::rt_active()),
                lightning: 0.0,
            },
            normal_height_atlas: Some(normal_handle.clone()),
            orm_atlas: Some(orm_handle.clone()),
            animation_metadata_atlas: Some(animation_handle.clone()),
            specular_atlas: Some(specular_handle.clone()),
            water_normal: Some(water_normal.clone()),
        },
    });

    let use_water_ssr = shader_state.enabled
        && settings.0.shader_effect(ShaderEffect::WaterSsr)
        && !render_engine::fsr_active_for(&settings.0);
    let water_effects = if use_water_ssr {
        active_effects
    } else {
        active_effects & !ShaderEffect::WaterSsr.bit()
    };
    let water_material = materials.add(shader_pack::VoxelMaterial {
        base: StandardMaterial {
            base_color: Color::srgba(1.0, 1.0, 1.0, 0.72),
            base_color_texture: Some(texture_handle),
            alpha_mode: AlphaMode::Blend,
            perceptual_roughness: 0.12,
            reflectance: 0.5,
            specular_transmission: if use_water_ssr || render_engine::rt_active() {
                0.01
            } else {
                0.0
            },
            ior: 1.333,
            ..default()
        },
        extension: shader_pack::VoxelShaderExtension {
            settings: shader_pack::VoxelShaderUniform {
                caustics_threshold,
                enabled: enabled_flag,
                is_water: 1,
                sun_factor: 1.0,
                water_wave_strength: wave,
                warmth,
                saturation: sat,
                shadow_boost: shadow,
                ao_strength,
                hemisphere_intensity,
                caustics_speed,
                profile_level,
                ambient_light,
                freeze_geometry: 0.0,
                effects: water_effects,
                caustics_brightness,
                lightweight: u32::from(render_engine::lightweight_terrain_for(&settings.0)),
                overdrive_wetness: 0.0,
                rain_intensity: 0.0,
                rt_colored_glass: u32::from(rt_colored_glass),
                rt_mode: u32::from(render_engine::rt_active()),
                lightning: 0.0,
            },
            normal_height_atlas: Some(normal_handle),
            orm_atlas: Some(orm_handle),
            animation_metadata_atlas: Some(animation_handle),
            specular_atlas: Some(specular_handle),
            water_normal: Some(water_normal),
        },
    });

    commands.insert_resource(ChunkRenderAssets {
        material: material.clone(),
        water_material: water_material.clone(),
        tile_size: atlas_cell,
        texture_layout: Arc::clone(&texture_layout),
        texture_layout_revision: 0,
        crack_materials: crack_materials.clone(),
    });

    if let Some(first_crack) = crack_materials.first() {
        commands.spawn((
            player::BlockCrackOverlay,
            Mesh3d(meshes.add(Mesh::from(Cuboid::new(1.0, 1.0, 1.0)))),
            MeshMaterial3d(first_crack.clone()),
            Transform::default(),
            Visibility::Hidden,
            NotShadowCaster,
        ));
    }

    commands.spawn((
        player::HeldTorchLight,
        PointLight {
            color: Color::srgb(1.0, 0.73, 0.42),
            intensity: 0.0,
            range: 16.0,
            radius: 0.25,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::default(),
        Visibility::Hidden,
    ));

    spawn_loaded_chunk_meshes(
        &mut commands,
        &mut meshes,
        &world.0,
        &mut entity_map,
        &material,
        &water_material,
        atlas_cell,
        texture_layout.as_ref(),
    );
}

fn setup_menu_microscene_chunks(world: &mut VoxelWorld) -> MenuMicroscene {
    // Keep the title scene composition stable between launches; randomized seeds
    // were shifting the camera and making the glass lamps appear to move or vanish.
    let scene_index = 0;
    const MENU_SCENE_SEEDS: [u64; 1] = [0xC0FFEE];

    world.loaded.clear();
    world.known_empty.clear();
    world.dirty_chunks.clear();
    world.clear_fluid_updates();
    world.seed = MENU_SCENE_SEEDS[scene_index];

    for cz in -1..=3 {
        for cx in -2..=2 {
            let data = world.generate_chunk(cx, cz);
            world.loaded.insert((cx, cz), data);
        }
    }

    // Find a solid reference height near the middle of chunk (0, 0) so the foreground
    // slope transitions naturally into the distant forest/hill terrain.
    let mut base_y = 66i32;
    for y in (45..100).rev() {
        let b = world.block_at_world(8, y, 12);
        if b.solid() && b != world::Block::LEAVES && b != world::Block::SPRUCE_LEAVES {
            base_y = y.clamp(60, 72);
            break;
        }
    }

    // Carve an unobstructed viewing corridor from the high camera side down toward the
    // slope and distant hills, with a jagged terraced cliff on the left (high X) descending
    // diagonally down to the right/valley.
    for z in -4i32..=21 {
        for x in -2i32..=17 {
            let dx = x - 8;
            let dz = z - 12;
            let slope = ((dx as f32) * 0.58 - (dz as f32) * 0.42).round() as i32;
            let jagged = if x >= 10 {
                match (z.rem_euclid(5), x.rem_euclid(3)) {
                    (0, _) | (_, 0) => 1,
                    (2, 1) => -1,
                    _ => 0,
                }
            } else {
                0
            };
            let target_h = if (7..=9).contains(&x) && (11..=13).contains(&z) {
                base_y
            } else {
                (base_y + slope + jagged).clamp(52, 82)
            };

            for y in 46..target_h {
                let blk = if y == target_h - 1 {
                    world::Block::GRASS
                } else if y >= target_h - 3 {
                    world::Block::DIRT
                } else {
                    world::Block::STONE
                };
                world.set_block_world(x, y, z, blk);
            }
            for y in target_h..world::H as i32 {
                world.set_block_world(x, y, z, world::Block::AIR);
            }
        }
    }

    // Ensure the center ledge and jagged left step stay crisp and place a single torch.
    world.set_block_world(8, base_y - 1, 12, world::Block::DIRT);
    world.set_block_world(8, base_y, 12, world::Block::GRASS);
    world.set_block_world(8, base_y + 1, 12, world::Block::TORCH);

    // Add a subtle tuft of grass and a boulder step on the lower slope for blocky detail.
    let low_y = (base_y - 2).max(52);
    if world.block_at_world(5, low_y, 14).solid() {
        world.set_block_world(5, low_y + 1, 14, world::Block::COBBLESTONE);
    }
    if world.block_at_world(10, base_y, 10) == world::Block::GRASS {
        world.set_block_world(10, base_y + 1, 10, world::Block::TALL_GRASS);
    }

    // Two glass lanterns frame the menu panorama and give Solari clear, nearby
    // emissive surfaces to reflect. Their point lights are spawned separately.
    let glowstone = world::Block::from_item_id("glowstone").unwrap_or(world::Block::TORCH);
    let bricks = world::Block::from_item_id("polished_diorite")
        .unwrap_or(world::Block::COBBLESTONE);
    let lanterns = [
        (3i32, 11i32, world::Block::from_item_id("orange_stained_glass").unwrap_or(world::Block::ICE)),
        (14i32, 11i32, world::Block::from_item_id("cyan_stained_glass").unwrap_or(world::Block::ICE)),
    ];
    for (x, z, glass) in lanterns {
        let mut ground = base_y;
        for y in (48..=90).rev() {
            let block = world.block_at_world(x, y, z);
            if block.solid() && block != world::Block::LEAVES && block != world::Block::SPRUCE_LEAVES {
                ground = y;
                break;
            }
        }
        // A broad, pale plinth gives the colored glass a clear silhouette against
        // the dark terrain and keeps the showcase readable from the title camera.
        for dz in -2..=2 {
            for dx in -2..=2 {
                world.set_block_world(x + dx, ground + 1, z + dz, bricks);
            }
        }
        for y in ground + 2..=ground + 4 {
            for dz in -1i32..=1 {
                for dx in -1i32..=1 {
                    let block = if dx == 0 && dz == 0 && y == ground + 3 {
                        glowstone
                    } else if dx.abs() == 1 || dz.abs() == 1 {
                        glass
                    } else {
                        world::Block::AIR
                    };
                    world.set_block_world(x + dx, y, z + dz, block);
                }
            }
        }
        for dz in -1..=1 {
            for dx in -1..=1 {
                world.set_block_world(x + dx, ground + 5, z + dz, bricks);
            }
        }
    }

    // Anchor a few dark forest silhouettes on the background hills (z = 26..48) in fog.
    for &(tx, tz, height) in &[
        (4i32, 27i32, 7i32),
        (13, 30, 8),
        (-3, 33, 8),
        (19, 36, 9),
        (8, 39, 9),
        (-8, 42, 8),
        (15, 45, 9),
    ] {
        let mut sy = None;
        for y in (48..105).rev() {
            let b = world.block_at_world(tx, y, tz);
            if b.solid() && b != world::Block::LEAVES && b != world::Block::SPRUCE_LEAVES {
                sy = Some(y);
                break;
            }
        }
        if let Some(gy) = sy {
            for h in 1..=height {
                world.set_block_world(tx, gy + h, tz, world::Block::SPRUCE_LOG);
            }
            for ly in (gy + 3)..=(gy + height + 1) {
                let rad: i32 = if ly >= gy + height { 1 } else { 2 };
                for dz in -rad..=rad {
                    for dx in -rad..=rad {
                        if dx == 0 && dz == 0 && ly <= gy + height {
                            continue;
                        }
                        if dx.abs() + dz.abs() <= rad + 1
                            && world.block_at_world(tx + dx, ly, tz + dz) == world::Block::AIR
                        {
                            world.set_block_world(
                                tx + dx,
                                ly,
                                tz + dz,
                                world::Block::SPRUCE_LEAVES,
                            );
                        }
                    }
                }
            }
        }
    }

    lighting::propagate_world(&mut world.loaded);

    MenuMicroscene {
        focus: Vec3::new(8.5, base_y as f32 + 1.0, 12.5),
        base_offset: match scene_index % 4 {
            0 => Vec3::new(-7.8, 7.6, -11.5),
            1 => Vec3::new(-11.5, 8.2, -7.8),
            2 => Vec3::new(7.8, 7.0, -11.5),
            _ => Vec3::new(11.5, 8.0, -7.8),
        },
    }
}

fn sync_menu_showcase_lights(
    session: Res<GameSession>,
    mut lights: Query<&mut Visibility, With<MenuShowcaseLight>>,
    mut last_show: Local<Option<bool>>,
) {
    let show = session.screen != AppScreen::Playing;
    if *last_show == Some(show) {
        return;
    }
    *last_show = Some(show);
    for mut visibility in &mut lights {
        *visibility = if show { Visibility::Visible } else { Visibility::Hidden };
    }
}

fn update_menu_microscene_camera(
    time: Res<Time>,
    session: Res<GameSession>,
    microscene: Res<MenuMicroscene>,
    mut cameras: Query<&mut Transform, With<Camera3d>>,
) {
    if session.screen == AppScreen::Playing {
        return;
    }
    let Ok(mut transform) = cameras.single_mut() else {
        return;
    };
    let t = time.elapsed_secs();
    let yaw = (t * 0.14).sin() * 0.22;
    let pitch_bob = (t * 0.10).sin() * 0.40;
    let rotated = Quat::from_rotation_y(yaw) * microscene.base_offset;
    let cam_pos = microscene.focus + rotated + Vec3::Y * pitch_bob;
    let look_target = microscene.focus + Vec3::new(0.0, -0.45, 2.2);
    *transform = Transform::from_translation(cam_pos).looking_at(look_target, Vec3::Y);
}

#[allow(clippy::too_many_arguments)]
pub fn enter_main_menu_microscene(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    world: &mut WorldState,
    streamer: &mut ChunkStreamer,
    entity_map: &mut ChunkEntityMap,
    render_assets: &ChunkRenderAssets,
    microscene: &mut MenuMicroscene,
    day_time: &mut DayTime,
    session: &mut GameSession,
    menu: &mut MenuState,
    inventory: &mut InventoryState,
    chunk_entities: &Query<Entity, With<ChunkMesh>>,
    water_entities: &Query<Entity, With<ChunkWaterMesh>>,
    windows: &mut Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    for entity in chunk_entities.iter() {
        commands.entity(entity).despawn();
    }
    for entity in water_entities.iter() {
        commands.entity(entity).despawn();
    }
    world.0.loaded.clear();
    world.0.known_empty.clear();
    world.0.dirty_chunks.clear();
    streamer.reset();
    entity_map.clear();

    *microscene = setup_menu_microscene_chunks(&mut world.0);
    spawn_loaded_chunk_meshes(
        commands,
        meshes,
        &world.0,
        entity_map,
        &render_assets.material,
        &render_assets.water_material,
        render_assets.tile_size,
        render_assets.texture_layout.as_ref(),
    );

    day_time.0 = 1080.0;
    session.active_world = None;
    session.returning_to_title = false;
    session.thumbnail_capture_requested = false;
    session.thumbnail_capture_in_flight = false;
    session.thumbnail_capture_attempts = 0;
    session.thumbnail_capture_elapsed = 0.0;
    session.thumbnail_capture_retry_delay = 0.0;
    session.return_thumbnail_ready = false;
    session.photo_mode_active = false;
    session.connected_server = None;
    session.screen = AppScreen::MainMenu;
    session.menu_page = MainMenuPage::Title;
    session.status_message.clear();
    menu.open = false;
    menu.options_open = false;
    menu.draft_settings = None;
    inventory.open = false;

    if let Ok(mut window) = windows.single_mut() {
        window.visible = true;
        window.grab_mode = CursorGrabMode::None;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn reload_resource_pack_assets(
    settings: &GameSettings,
    pack: &mut resource_pack::ResourcePack,
    item_icons: &mut resource_pack::ItemIconAssets,
    hud_sprites: &mut resource_pack::HudSpriteAssets,
    render_assets: &mut ChunkRenderAssets,
    images: &mut Assets<Image>,
    compressed_formats: bevy::image::CompressedImageFormats,
    materials: &mut Assets<shader_pack::VoxelMaterial>,
    std_materials: &mut Assets<StandardMaterial>,
) {
    let pack_dir = settings
        .resource_pack
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("resourcepacks"));
    *pack =
        resource_pack::ResourcePack::load_selected(&pack_dir, settings.selected_pack.as_deref());

    let mut atlas = pack.build_block_atlas(&settings.pbr_format);
    atlas.compress_bc7(compressed_formats.contains(CompressedImageFormats::BC));
    render_assets.tile_size = atlas.tile_size;
    render_assets.texture_layout = Arc::new(atlas.texture_layout);
    render_assets.texture_layout_revision = render_assets.texture_layout_revision.wrapping_add(1);
    let tex_handle = images.add(atlas.image);
    let norm_handle = images.add(atlas.normal_height_image);
    let orm_handle = images.add(atlas.orm_image);
    let specular_handle = images.add(atlas.specular_image);
    let animation_handle = images.add(atlas.animation_image);

    for handle in [&render_assets.material, &render_assets.water_material] {
        if let Some(mut mat) = materials.get_mut(handle) {
            mat.base.base_color_texture = Some(tex_handle.clone());
            mat.extension.normal_height_atlas = Some(norm_handle.clone());
            mat.extension.orm_atlas = Some(orm_handle.clone());
            mat.extension.specular_atlas = Some(specular_handle.clone());
            mat.extension.animation_metadata_atlas = Some(animation_handle.clone());
        }
    }

    *item_icons = pack.build_item_icons(images);
    *hud_sprites = pack.build_hud_sprites(images);
    let crack_assets = pack.build_block_cracks(images);
    for (mat_handle, tex) in render_assets
        .crack_materials
        .iter()
        .zip(crack_assets.stages.iter())
    {
        if let Some(mut mat) = std_materials.get_mut(mat_handle) {
            mat.base_color_texture = Some(tex.clone());
        }
    }
}

pub fn find_surface_spawn(world: &VoxelWorld, cx: i32, cz: i32) -> Vec3 {
    let target_x = cx * world::W as i32 + world::W as i32 / 2;
    let target_z = cz * world::D as i32 + world::D as i32 / 2;
    let allow_below_sea = matches!(
        world.seed,
        world::DEBUG_SHOWCASE_SEED | world::SKYBLOCK_SEED | world::SUPERFLAT_SEED
    );
    let mut best = None;

    for chunk_z in (cz - 1)..=(cz + 1) {
        for chunk_x in (cx - 1)..=(cx + 1) {
            let Some(chunk) = world.loaded.get(&(chunk_x, chunk_z)) else {
                continue;
            };
            for local_z in 0..world::D {
                for local_x in 0..world::W {
                    let block_x = chunk_x * world::W as i32 + local_x as i32;
                    let block_z = chunk_z * world::D as i32 + local_z as i32;
                    let surface_y = world.terrain_height_at(block_x, block_z);
                    if surface_y + 2 >= world::H
                        || (!allow_below_sea && surface_y <= world::SEA_LEVEL)
                    {
                        continue;
                    }

                    let ground = chunk.get(local_x as i32, surface_y as i32, local_z as i32);
                    if !ground.solid()
                        || matches!(
                            ground,
                            world::Block::LEAVES
                                | world::Block::SPRUCE_LEAVES
                                | world::Block::BIRCH_LEAVES
                                | world::Block::ACACIA_LEAVES
                                | world::Block::JUNGLE_LEAVES
                                | world::Block::CHERRY_LEAVES
                                | world::Block::DARK_OAK_LEAVES
                                | world::Block::CACTUS
                        )
                        || chunk.get(local_x as i32, surface_y as i32 + 1, local_z as i32)
                            != world::Block::AIR
                        || chunk.get(local_x as i32, surface_y as i32 + 2, local_z as i32)
                            != world::Block::AIR
                    {
                        continue;
                    }

                    let dx = block_x - target_x;
                    let dz = block_z - target_z;
                    let candidate = (dx * dx + dz * dz, block_z, block_x, surface_y);
                    if best.map_or(true, |current| candidate < current) {
                        best = Some(candidate);
                    }
                }
            }
        }
    }

    if let Some((_, block_z, block_x, surface_y)) = best {
        return Vec3::new(
            block_x as f32 + 0.5,
            surface_y as f32 + 2.8,
            block_z as f32 + 0.5,
        );
    }

    let fallback_y = if allow_below_sea {
        world.terrain_height_at(target_x, target_z)
    } else {
        world::SEA_LEVEL
    };
    Vec3::new(
        target_x as f32 + 0.5,
        fallback_y as f32 + 2.8,
        target_z as f32 + 0.5,
    )
}

#[cfg(test)]
mod spawn_tests {
    use super::*;

    #[test]
    fn surface_spawn_never_selects_an_air_cave_below_ocean() {
        let seed = 0xC0FFEE;
        let world = VoxelWorld::new(seed, std::collections::BTreeMap::new());
        let mut found = None;
        'search: for chunk_z in -1..=1 {
            for chunk_x in -1..=1 {
                for local_z in 0..world::D {
                    for local_x in 0..world::W {
                        let block_x = chunk_x * world::W as i32 + local_x as i32;
                        let block_z = chunk_z * world::D as i32 + local_z as i32;
                        let height = world.terrain_height_at(block_x, block_z);
                        if height > 2 && height <= world::SEA_LEVEL {
                            found = Some((chunk_x, chunk_z, local_x, local_z, height));
                            break 'search;
                        }
                    }
                }
            }
        }
        let (chunk_x, chunk_z, local_x, local_z, height) =
            found.expect("test seed should include an ocean column near spawn");
        let mut ocean_chunk = ChunkData::new(chunk_x, chunk_z);
        ocean_chunk.set(local_x, height, local_z, world::Block::STONE);
        for y in (height + 1)..=world::SEA_LEVEL {
            ocean_chunk.set(local_x, y, local_z, world::Block::WATER);
        }
        ocean_chunk.set(local_x, height + 1, local_z, world::Block::AIR);
        ocean_chunk.set(local_x, height + 2, local_z, world::Block::AIR);
        let mut world = world;
        world.loaded.insert((chunk_x, chunk_z), ocean_chunk);

        let spawn = find_surface_spawn(&world, chunk_x, chunk_z);

        assert!(spawn.y > world::SEA_LEVEL as f32 + 1.0);
    }
}

pub(crate) fn spawn_loaded_chunk_meshes(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    world: &VoxelWorld,
    entity_map: &mut ChunkEntityMap,
    material: &Handle<shader_pack::VoxelMaterial>,
    water_material: &Handle<shader_pack::VoxelMaterial>,
    tile_size: u32,
    texture_layout: &world::BlockTextureLayout,
) {
    entity_map.simplified_chunks.clear();
    entity_map.last_lod_origin = None;
    for (&(cx, cz), data) in &world.loaded {
        let built = world::build_chunk_mesh(data, world, tile_size, texture_layout);
        if !built.opaque.is_empty() {
            let prep = built.opaque.prepare_opaque();
            let mesh_handle = meshes.add(prep.primary);
            let mut ec = commands.spawn((
                Mesh3d(mesh_handle),
                MeshMaterial3d(material.clone()),
                Transform::from_xyz(cx as f32 * 16.0, 0.0, cz as f32 * 16.0),
                ChunkMesh { cx, cz },
            ));
            if let Some(rt_mesh) = prep.rt_proxy {
                ec.insert(world::ChunkRtSourceMesh(meshes.add(rt_mesh)));
            }
            entity_map.opaque.insert((cx, cz), ec.id());
        }
        if !built.water.is_empty() {
            let prep = built.water.prepare_water();
            let water_handle = meshes.add(prep.primary);
            let mut ec = commands.spawn((
                Mesh3d(water_handle),
                MeshMaterial3d(water_material.clone()),
                Transform::from_xyz(cx as f32 * 16.0, 0.0, cz as f32 * 16.0),
                ChunkWaterMesh { cx, cz },
                NotShadowCaster,
            ));
            if let Some(rt_mesh) = prep.rt_proxy {
                ec.insert(world::ChunkRtSourceMesh(meshes.add(rt_mesh)));
            }
            entity_map.water.insert((cx, cz), ec.id());
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn enter_world(
    meta: save_load::WorldMetadata,
    is_new_world: bool,
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    world: &mut WorldState,
    streamer: &mut ChunkStreamer,
    entity_map: &mut ChunkEntityMap,
    render_assets: &ChunkRenderAssets,
    settings: &mut RuntimeSettings,
    day_time: &mut DayTime,
    inventory: &mut InventoryState,
    session: &mut GameSession,
    menu: &mut MenuState,
    player_query: &mut Query<(&mut Transform, &mut Player)>,
    chunk_entities: &Query<Entity, With<ChunkMesh>>,
    water_entities: &Query<Entity, With<ChunkWaterMesh>>,
    windows: &mut Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    for entity in chunk_entities.iter() {
        commands.entity(entity).despawn();
    }
    for entity in water_entities.iter() {
        commands.entity(entity).despawn();
    }
    world.0.loaded.clear();
    world.0.known_empty.clear();
    world.0.dirty_chunks.clear();
    world.0.clear_fluid_updates();
    streamer.reset();
    entity_map.clear();
    world.0.seed = meta.seed;
    // Stan struktur (własność wiosek: wieśniacy / gracz-Pan) — z zapisu.
    world.0.structure_meta = meta.structures.clone();
    let is_benchmark2 = meta.seed == world::BENCHMARK2_SEED;
    entity_map.last_world_id = (!is_benchmark2).then(|| meta.id.clone());
    settings.0.creative = meta.creative || is_benchmark2;
    if is_benchmark2 {
        day_time.0 = 1080.0;
    } else {
        day_time.0 = meta.day_time;
    }

    let center_cx = (meta.player_pos[0] / 16.0).floor() as i32;
    let center_cz = (meta.player_pos[2] / 16.0).floor() as i32;
    let init_cx = if is_new_world { 0 } else { center_cx };
    let init_cz = if is_new_world { 1 } else { center_cz };

    for cz in (init_cz - 1)..=(init_cz + 1) {
        for cx in (init_cx - 1)..=(init_cx + 1) {
            let data = session
                .connected_server
                .as_deref()
                .and_then(|address| server::fetch_chunk(address, cx, cz).ok())
                .unwrap_or_else(|| {
                    save_load::generate_or_load_chunk(
                        (!is_benchmark2).then_some(meta.id.as_str()),
                        &world.0,
                        cx,
                        cz,
                    )
                });
            if world.0.insert_streamed_chunk(data, session.connected_server.is_none()) {
                world.0.activate_fluid_updates_in_chunk(cx, cz);
            }
        }
    }
    lighting::propagate_world(&mut world.0.loaded);

    spawn_loaded_chunk_meshes(
        commands,
        meshes,
        &world.0,
        entity_map,
        &render_assets.material,
        &render_assets.water_material,
        render_assets.tile_size,
        render_assets.texture_layout.as_ref(),
    );

    let is_debug_showcase = meta.seed == world::DEBUG_SHOWCASE_SEED;
    let use_debug_spawn = is_new_world && is_debug_showcase;
    let spawn_pos = if is_benchmark2 {
        Vec3::from_array(meta.player_pos)
    } else if use_debug_spawn {
        Vec3::from_array(world::DEBUG_SHOWCASE_SPAWN)
    } else if is_new_world {
        find_surface_spawn(&world.0, 0, 1)
    } else {
        Vec3::from_array(meta.player_pos)
    };
    let spawn_yaw = if use_debug_spawn {
        world::DEBUG_SHOWCASE_YAW
    } else {
        meta.player_yaw
    };
    let spawn_pitch = if use_debug_spawn {
        world::DEBUG_SHOWCASE_PITCH
    } else {
        meta.player_pitch
    };

    if let Ok((mut transform, mut player)) = player_query.single_mut() {
        transform.translation = spawn_pos;
        player.yaw = spawn_yaw;
        player.pitch = spawn_pitch;
        transform.rotation = Quat::from_euler(EulerRot::YXZ, player.yaw, player.pitch, 0.0);
        player.velocity = Vec3::ZERO;
        player.health = meta.health;
        player.hunger = meta.hunger;
        player.xp_level = meta.xp_level;
        player.xp_progress = meta.xp_progress;
        player.mining = 0.0;
        player.step_dist = 0.0;
        player.was_in_water = false;
    }

    if is_new_world {
        inventory.inventory = inventory_crafting::Inventory::default();
    } else if !meta.inventory.is_empty() {
        let len = inventory.inventory.slots.len();
        inventory.inventory.slots = save_load::deserialize_inventory(&meta.inventory, len);
    }
    inventory.equipment = save_load::deserialize_inventory(&meta.equipment, 8);
    inventory.open = false;

    let mut saved_meta = meta;
    saved_meta.player_pos = spawn_pos.to_array();
    saved_meta.player_yaw = spawn_yaw;
    saved_meta.player_pitch = spawn_pitch;
    saved_meta.last_played_epoch = save_load::current_epoch();
    saved_meta.creative = settings.0.creative;
    if !is_benchmark2 {
        let _ = save_load::save_world_meta(&saved_meta);
    }

    session.active_world = if is_benchmark2 { None } else { Some(saved_meta) };
    session.worlds_cache = save_load::list_worlds();
    session.screen = AppScreen::Playing;
    session.photo_mode_active = false;
    session.status_message.clear();
    menu.open = false;
    menu.options_open = false;
    menu.draft_settings = None;

    if let Ok(mut window) = windows.single_mut() {
        window.visible = false;
        window.grab_mode = CursorGrabMode::Locked;
    }
}

pub fn save_current_world(
    world: &mut WorldState,
    session: &mut GameSession,
    settings: &RuntimeSettings,
    day_time: &DayTime,
    inventory: &InventoryState,
    player_state: Option<(&Transform, &Player)>,
) -> Result<(), String> {
    let Some(mut meta) = session.active_world.clone() else {
        return Err("No active world to save".to_string());
    };
    if let Some((transform, player)) = player_state {
        meta.player_pos = transform.translation.to_array();
        meta.player_yaw = player.yaw;
        meta.player_pitch = player.pitch;
        meta.health = player.health;
        meta.hunger = player.hunger;
        meta.xp_level = player.xp_level;
        meta.xp_progress = player.xp_progress;
    }
    meta.creative = settings.0.creative;
    meta.day_time = day_time.0;
    meta.inventory = save_load::serialize_inventory(&inventory.inventory.slots);
    meta.equipment = save_load::serialize_inventory(&inventory.equipment);
    meta.last_played_epoch = save_load::current_epoch();
    // Własność struktur (wioski) z powrotem do zapisu.
    meta.structures = world.0.structure_meta.clone();

    save_load::save_all_dirty_chunks(&meta.id, &mut world.0)?;
    save_load::save_world_meta(&meta)?;
    session.active_world = Some(meta);
    session.worlds_cache = save_load::list_worlds();
    Ok(())
}

fn capture_world_thumbnail(
    time: Res<Time>,
    mut session: ResMut<GameSession>,
    menu: Res<MenuState>,
    mut commands: Commands,
    mut capture: Local<Option<(String, f32, bool)>>,
) {
    const INITIAL_CAPTURE_DELAY: f32 = 3.0;

    if session.thumbnail_capture_in_flight {
        session.thumbnail_capture_elapsed += time.delta_secs();
        if session.thumbnail_capture_elapsed >= 8.0 {
            eprintln!("World thumbnail screenshot timed out");
            session.thumbnail_capture_in_flight = false;
            session.thumbnail_capture_elapsed = 0.0;
            session.thumbnail_capture_attempts =
                session.thumbnail_capture_attempts.saturating_add(1);
            if session.thumbnail_capture_attempts < 3 {
                session.thumbnail_capture_requested = true;
                session.thumbnail_capture_retry_delay = 1.0;
            } else {
                session.thumbnail_capture_requested = false;
                session.thumbnail_capture_attempts = 0;
                session.status_message = "Thumbnail capture timed out.".to_string();
                if session.returning_to_title {
                    session.return_thumbnail_ready = true;
                }
            }
        }
    }

    if session.thumbnail_capture_requested {
        if session.thumbnail_capture_retry_delay > 0.0 {
            session.thumbnail_capture_retry_delay -= time.delta_secs();
            if session.thumbnail_capture_retry_delay > 0.0 {
                return;
            }
            session.thumbnail_capture_retry_delay = 0.0;
        }
        if session.thumbnail_capture_in_flight {
            return;
        }

        let Some(world_id) = session.active_world.as_ref().map(|meta| meta.id.clone()) else {
            session.thumbnail_capture_requested = false;
            if session.returning_to_title {
                session.return_thumbnail_ready = true;
            }
            return;
        };
        match capture.as_mut() {
            Some((captured_world_id, elapsed, captured)) if captured_world_id == &world_id => {
                *elapsed = 0.0;
                *captured = true;
            }
            _ => *capture = Some((world_id.clone(), 0.0, true)),
        }
        let directory = save_load::world_dir(&world_id);
        if let Err(err) = std::fs::create_dir_all(&directory) {
            eprintln!("Could not create world thumbnail directory: {err}");
            session.thumbnail_capture_requested = false;
            if session.returning_to_title {
                session.return_thumbnail_ready = true;
            }
            return;
        }

        let path = directory.join("thumbnail.png");
        commands
            .spawn(bevy::render::view::screenshot::Screenshot::primary_window())
            .observe(
                move |event: On<bevy::render::view::screenshot::ScreenshotCaptured>,
                      mut session: ResMut<GameSession>| {
                    let result = match event.image.clone().try_into_dynamic() {
                        Ok(image) => {
                            let image = save_load::screenshot_to_rgb(image);
                            if save_load::thumbnail_has_scene(&image) {
                                let thumbnail = image.resize_to_fill(
                                    480,
                                    270,
                                    image::imageops::FilterType::Triangle,
                                );
                                thumbnail.save(&path).map_err(|err| err.to_string())
                            } else {
                                Err("captured frame did not contain a visible scene".into())
                            }
                        }
                        Err(err) => Err(err.to_string()),
                    };
                    session.thumbnail_capture_in_flight = false;
                    session.thumbnail_capture_requested = false;
                    session.thumbnail_capture_elapsed = 0.0;
                    match result {
                        Ok(()) => {
                            session.thumbnail_capture_attempts = 0;
                            session.thumbnail_capture_retry_delay = 0.0;
                            println!("Saved world thumbnail to {}", path.display());
                            if session.returning_to_title {
                                session.return_thumbnail_ready = true;
                            }
                        }
                        Err(err) => {
                            eprintln!(
                                "Could not save world thumbnail to {}: {err}",
                                path.display()
                            );
                            session.status_message = format!("Thumbnail capture failed: {err}");
                            session.thumbnail_capture_attempts =
                                session.thumbnail_capture_attempts.saturating_add(1);
                            if session.thumbnail_capture_attempts < 3 {
                                session.thumbnail_capture_requested = true;
                                session.thumbnail_capture_retry_delay = 1.0;
                            } else {
                                session.thumbnail_capture_attempts = 0;
                                if session.returning_to_title {
                                    session.return_thumbnail_ready = true;
                                }
                            }
                        }
                    }
                },
            );
        session.thumbnail_capture_in_flight = true;
        session.thumbnail_capture_elapsed = 0.0;
        session.thumbnail_capture_requested = false;
        return;
    }

    if session.thumbnail_capture_in_flight {
        return;
    }

    if session.returning_to_title {
        if !session.return_thumbnail_ready && !session.thumbnail_capture_in_flight {
            session.thumbnail_capture_requested = true;
        }
        return;
    }

    if session.screen != AppScreen::Playing {
        *capture = None;
        return;
    }

    let Some(meta) = session.active_world.as_ref() else {
        *capture = None;
        return;
    };
    if capture.as_ref().map(|(id, _, _)| id.as_str()) != Some(meta.id.as_str()) {
        *capture = Some((meta.id.clone(), 0.0, false));
        return;
    }

    let Some((_, elapsed, captured)) = capture.as_mut() else {
        return;
    };
    if menu.open {
        return;
    }

    if *captured {
        return;
    }

    *elapsed += time.delta_secs();
    if *elapsed < INITIAL_CAPTURE_DELAY {
        return;
    }

    *captured = true;
    *elapsed = 0.0;
    session.thumbnail_capture_requested = true;
}

fn quick_save_shortcut(
    keys: Res<ButtonInput<KeyCode>>,
    mut world: ResMut<WorldState>,
    mut session: ResMut<GameSession>,
    mut settings: ResMut<RuntimeSettings>,
    mut day_time: ResMut<DayTime>,
    inventory: Res<InventoryState>,
    player_query: Query<(&Transform, &Player)>,
) {
    if session.screen != AppScreen::Playing || session.photo_mode_active {
        return;
    }
    if keys.just_pressed(KeyCode::F6) {
        day_time.0 = 36.0;
        session.status_message = "Time set to Dawn (F6)".to_string();
    } else if keys.just_pressed(KeyCode::F7) {
        day_time.0 = 360.0;
        session.status_message = "Time set to Noon (F7)".to_string();
    } else if keys.just_pressed(KeyCode::F8) {
        day_time.0 = 696.0;
        session.status_message = "Time set to Sunset (F8)".to_string();
    } else if keys.just_pressed(KeyCode::F9) {
        day_time.0 = 1080.0;
        session.status_message = "Time set to Night (F9)".to_string();
    } else if keys.just_pressed(KeyCode::F10) {
        settings.0.day_speed = if settings.0.day_speed > 0.01 {
            0.0
        } else {
            1.0
        };
        let label = if settings.0.day_speed == 0.0 {
            "Frozen"
        } else {
            "Resumed (1.0x)"
        };
        session.status_message = format!("Time: {label} (F10)");
    }
    if keys.just_pressed(KeyCode::F5) {
        match save_current_world(
            &mut world,
            &mut session,
            &settings,
            &day_time,
            &inventory,
            player_query.single().ok(),
        ) {
            Ok(()) => session.status_message = "World saved!".to_string(),
            Err(err) => session.status_message = format!("Save error: {err}"),
        }
    }
}

fn overdrive_preset_selected(settings: &GameSettings) -> bool {
    let mode = settings.render_engine_mode();
    mode == crate::settings::RenderEngineMode::Overdrive
        || (mode == crate::settings::RenderEngineMode::Raytracing
            && settings.solari_quality(mode).preset == 3)
        || (mode == crate::settings::RenderEngineMode::Pathtracing
            && settings.solari_quality(mode).preset == 3)
}

// Bevy 0.20.1's transmissive pass ignores MainPassResolutionOverride when
// transmission steps are nonzero. Its zero-step path honors the override.
// Use the zero-step environment fallback only while FSR actually scales down.
fn transmission_steps_for_fsr(fsr_active: bool, fsr_mode: settings::FsrMode) -> usize {
    if fsr_active && fsr_mode.scale() < 1.0 { 0 } else { 1 }
}

#[cfg(test)]
#[test]
fn scaled_fsr_uses_transmission_viewport_workaround() {
    use settings::FsrMode;
    assert_eq!(transmission_steps_for_fsr(false, FsrMode::Quality), 1);
    assert_eq!(transmission_steps_for_fsr(true, FsrMode::NativeAa), 1);
    for mode in [FsrMode::UltraQuality, FsrMode::Quality, FsrMode::Balanced, FsrMode::Performance, FsrMode::UltraPerformance] {
        assert_eq!(transmission_steps_for_fsr(true, mode), 0);
    }
}

// Only the selected Pathtracing Overdrive quality preset enables rain puddles.
fn update_shader_uniforms(
    mut commands: Commands,
    day_time: Res<DayTime>,
    shader_state: Res<shader_pack::ShaderPackState>,
    settings: Res<RuntimeSettings>,
    weather: Res<weather::WeatherState>,
    render_assets: Res<ChunkRenderAssets>,
    mut materials: ResMut<Assets<shader_pack::VoxelMaterial>>,
    mut blooms: Query<&mut Bloom>,
    cameras: Query<(Entity, Option<&bevy::pbr::ScreenSpaceTransmission>), With<Camera3d>>,
    mut last_sun: Local<f32>,
    mut last_water_ssr: Local<Option<bool>>,
    mut last_rt_colored_glass: Local<Option<bool>>,
    mut last_rt_mode: Local<Option<bool>>,
    mut last_wet: Local<f32>,
    mut last_rain: Local<f32>,
    mut last_lightning: Local<f32>,
) {
    let _cpu_span = crate::cpu_profile::span("update_shader_uniforms");
    let sun_factor = lighting::day_factor(day_time.0, lighting::DAY_LENGTH_SECS);
    let (wave, warmth, sat, shadow, bloom_intensity) = shader_state.profile.params();
    let (ao_strength, hemisphere_intensity, _fog_density, profile_level) =
        shader_state.profile.extended_params();
    let effects = settings.0.active_shader_effects();
    let enabled = u32::from(effects != 0);
    let ambient_light = settings.0.ambient_light.clamp(0.0, 2.0);
    let use_water_ssr = shader_state.enabled
        && settings.0.shader_effect(ShaderEffect::WaterSsr)
        && !render_engine::fsr_active_for(&settings.0);
    let rt_mode = render_engine::rt_active();
    let transmission_steps = transmission_steps_for_fsr(
        render_engine::fsr_active_for(&settings.0),
        settings.0.fsr_mode_enum(),
    );
    let rt_colored_glass = rt_mode
        && transmission_steps > 0
        && settings
            .0
            .solari_quality(render_engine::active_mode())
            .rt_colored_glass;
    // W RT woda i szkło zawsze potrzebują tekstury transmisji — to z niej
    // SSR pobiera kolor odbijanych obiektów.
    let use_screen_transmission = use_water_ssr || rt_colored_glass || rt_mode;

    // Kałuże: w RT działają na każdym presecie (Lite/Balance/Max), a w rastrze
    // zachowują dotychczasowy charakter Overdrive (Max). W RT rysuje je
    // screen-space pass w cloud_post, bo tamtejszy teren to StandardMaterial.
    let is_overdrive = overdrive_preset_selected(&settings.0);
    let wetness_active = rt_mode || is_overdrive;
    let wet_raw = if wetness_active { weather.wetness * 0.78 } else { 0.0 };
    let rain_raw = if wetness_active { weather.intensity } else { 0.0 };
    let wet_changed = (wet_raw - *last_wet).abs() >= 0.005;
    let rain_changed = (rain_raw - *last_rain).abs() >= 0.005;
    let lightning_now = weather.lightning();
    let lightning_changed = (lightning_now - *last_lightning).abs() >= 0.01;

    if shader_state.is_changed()
        || settings.is_changed()
        || wet_changed
        || rain_changed
        || lightning_changed
        || *last_water_ssr != Some(use_water_ssr)
        || *last_rt_colored_glass != Some(rt_colored_glass)
        || *last_rt_mode != Some(rt_mode)
        || (sun_factor - *last_sun).abs() >= 0.002
    {
        *last_sun = sun_factor;
        *last_water_ssr = Some(use_water_ssr);
        *last_rt_colored_glass = Some(rt_colored_glass);
        *last_rt_mode = Some(rt_mode);
        *last_wet = wet_raw;
        *last_rain = rain_raw;
        *last_lightning = lightning_now;
        // Water SSR samples the screen-space transmission texture, which Bevy only
        // populates (and binds as `view_transmission_texture`) when the camera has
        // `ScreenSpaceTransmission`.
        for (cam_entity, transmission) in &cameras {
            if use_screen_transmission {
                if transmission.is_none_or(|current| current.steps != transmission_steps) {
                    let mut config = transmission.cloned().unwrap_or_default();
                    config.steps = transmission_steps;
                    commands.entity(cam_entity).insert(config);
                }
            } else if transmission.is_some() {
                commands
                    .entity(cam_entity)
                    .remove::<bevy::pbr::ScreenSpaceTransmission>();
            }
        }
        let wet = wet_raw;
        let rain = rain_raw;
        for handle in [&render_assets.material, &render_assets.water_material] {
            if let Some(mut mat) = materials.get_mut(handle) {
                mat.extension.settings.enabled = enabled;
                mat.extension.settings.lightweight =
                    u32::from(render_engine::lightweight_terrain_for(&settings.0));
                mat.extension.settings.sun_factor = sun_factor;
                mat.extension.settings.water_wave_strength = wave;
                mat.extension.settings.warmth = warmth;
                mat.extension.settings.saturation = sat;
                mat.extension.settings.shadow_boost = shadow;
                mat.extension.settings.ao_strength = ao_strength;
                mat.extension.settings.hemisphere_intensity = hemisphere_intensity;
                mat.extension.settings.profile_level = profile_level;
                mat.extension.settings.effects = if mat.extension.settings.is_water != 0 {
                    if transmission_steps > 0 && (use_water_ssr || rt_mode) {
                        effects | ShaderEffect::WaterSsr.bit()
                    } else {
                        effects & !ShaderEffect::WaterSsr.bit()
                    }
                } else {
                    effects
                };
                mat.extension.settings.caustics_threshold =
                    f32::from(settings.0.caustics_threshold.clamp(12, 70)) / 100.0;
                mat.extension.settings.caustics_brightness =
                    f32::from(settings.0.caustics_brightness.min(100)) / 100.0;
                mat.extension.settings.caustics_speed =
                    f32::from(settings.0.caustics_speed.clamp(50, 400)) / 100.0;
                mat.extension.settings.ambient_light = ambient_light;
                mat.extension.settings.overdrive_wetness = wet;
                mat.extension.settings.rain_intensity = rain;
                mat.extension.settings.rt_colored_glass = u32::from(rt_colored_glass);
                mat.extension.settings.rt_mode = u32::from(rt_mode);
                mat.extension.settings.lightning = lightning_now;
                if mat.extension.settings.is_water != 0 {
                    mat.base.specular_transmission =
                        if use_screen_transmission { 0.01 } else { 0.0 };
                }
            }
        }
    }

    if shader_state.is_changed() || settings.is_changed() {
        if let Ok(mut bloom) = blooms.single_mut() {
            bloom.intensity = if render_engine::rt_active() && settings.0.rt_fx_bloom_enabled {
                f32::from(settings.0.rt_fx_bloom_strength) / 100.0
            } else if render_engine::rt_active() {
                0.0
            } else if shader_state.enabled
                && settings.0.bloom_enabled
                && !settings.0.render_engine_mode().uses_raytracing()
                && !render_engine::ultra_active()
            {
                bloom_intensity
            } else {
                0.0
            };
        }
    }
}

/// Diameter in radians; Solari's directional-light sampler uses half as its cone radius.
const RT_SUN_ANGULAR_DIAMETER: f32 = 0.06;

fn shadow_layout(
    settings: &GameSettings,
    profile: shader_pack::ShaderProfile,
) -> (usize, usize, f32) {
    let size = if settings.active_shader_effects() != 0 {
        profile.shadow_map_size()
    } else {
        1024
    };
    settings.shadow_budget.layout(size)
}

fn shadow_filter(budget: ShadowBudget) -> ShadowFilteringMethod {
    match budget {
        ShadowBudget::Profile => ShadowFilteringMethod::Gaussian,
        _ => ShadowFilteringMethod::Hardware2x2,
    }
}

fn shadow_cascade_builder(
    settings: &GameSettings,
    profile: shader_pack::ShaderProfile,
) -> CascadeShadowConfigBuilder {
    let (_, num_cascades, maximum_distance) = shadow_layout(settings, profile);
    CascadeShadowConfigBuilder {
        num_cascades,
        minimum_distance: 0.5,
        maximum_distance,
        first_cascade_far_bound: 12.0,
        overlap_proportion: if settings.shadow_budget == ShadowBudget::Profile {
            0.25
        } else {
            0.15
        },
        ..default()
    }
}

fn shadow_caster_radius_sq(budget: ShadowBudget) -> i32 {
    if budget == ShadowBudget::Profile {
        return 7 * 7;
    }
    let (_, _, depth) = budget.layout(2048);
    // Add two chunks of slack for geometry straddling chunk boundaries.
    let radius = (depth / 16.0).ceil() as i32 + 2;
    radius * radius
}

fn update_object_shadow_and_lod(
    mut commands: Commands,
    settings: Res<RuntimeSettings>,
    cameras: Query<&GlobalTransform, With<Camera3d>>,
    mut objects: Query<
        (Entity, &GlobalTransform, &mut Visibility, Option<&NotShadowCaster>),
        (With<Mesh3d>, With<player::PhotoModeAvatar>),
    >,
) {
    let _cpu_span = crate::cpu_profile::span("update_object_shadow_and_lod");
    let Ok(cam_tf) = cameras.single() else {
        return;
    };
    let cam_pos = cam_tf.translation();
    let shadow_dist = settings.0.object_shadow_distance;
    let lod_dist = settings.0.object_lod_distance;

    for (entity, tf, mut vis, has_no_shadow) in &mut objects {
        let dist_sq = cam_pos.distance_squared(tf.translation());
        if lod_dist > 0 {
            let max_sq = f32::from(lod_dist) * f32::from(lod_dist);
            let target_vis = if dist_sq <= max_sq {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
            if *vis != target_vis {
                *vis = target_vis;
            }
        } else if *vis == Visibility::Hidden {
            *vis = Visibility::Inherited;
        }

        let want_no_shadow = if shadow_dist == 0 {
            true
        } else {
            let max_sq = f32::from(shadow_dist) * f32::from(shadow_dist);
            dist_sq > max_sq
        };
        if want_no_shadow && has_no_shadow.is_none() {
            commands.entity(entity).insert(NotShadowCaster);
        } else if !want_no_shadow && has_no_shadow.is_some() {
            commands.entity(entity).remove::<NotShadowCaster>();
        }
    }
}

fn update_day_night(
    time: Res<Time>,
    settings: Res<RuntimeSettings>,
    weather: Res<weather::WeatherState>,
    menu: Res<MenuState>,
    session: Res<GameSession>,
    shader_state: Res<shader_pack::ShaderPackState>,
    mut day_time: ResMut<DayTime>,
    mut storm_level: Local<f32>,
    mut update_accumulator: Local<f32>,
    mut clear_color: ResMut<ClearColor>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut suns: Query<(&mut DirectionalLight, &mut Transform), (Without<Player>, Without<FogVolume>)>,
    world: Res<WorldState>,
    mut fogs: Query<(
        &mut DistanceFog,
        &mut render_engine::bsl_post::BslPostSettings,
    )>,
    player_query: Query<&Transform, (With<Player>, Without<FogVolume>)>,
    mut fog_volumes: Query<(&mut FogVolume, &mut Transform), Without<Player>>,
) {
    let _cpu_span = crate::cpu_profile::span("update_day_night");
    *update_accumulator += time.delta_secs();
    if *update_accumulator < 1.0 / 30.0 {
        return;
    }
    let update_dt = std::mem::take(&mut *update_accumulator).min(0.1);

    let in_menu_scene = session.screen != AppScreen::Playing;
    let target_storm = if in_menu_scene {
        0.0
    } else {
        weather.intensity.clamp(0.0, 1.0)
            * f32::from(settings.0.storm_darkening.min(100))
            / 100.0
    };
    *storm_level += (target_storm - *storm_level) * (1.0 - (-1.6 * update_dt).exp());
    let storm = *storm_level;
    let lightning = if in_menu_scene {
        0.0
    } else {
        weather.lightning()
    };
    let benchmark2 = world.0.seed == world::BENCHMARK2_SEED;
    if benchmark2 {
        day_time.0 = 1080.0;
    } else if !in_menu_scene && !session.photo_mode_active && !menu.open && !menu.options_open {
        day_time.0 += update_dt * settings.0.day_speed;
    } else if in_menu_scene {
        // Keep the main menu backdrop atmospheric at midnight.
        day_time.0 = 1080.0;
    }
    let factor = lighting::day_factor(day_time.0, lighting::DAY_LENGTH_SECS);
    let sun_dir = sky::sun_direction(day_time.0);

    let (mut horizon, _zenith) = sky::sky_colors(factor);
    if in_menu_scene {
        horizon = Color::srgb(0.022, 0.032, 0.072);
    }
    let horizon_linear = horizon.to_linear();
    let storm_sky = Vec3::new(horizon_linear.red, horizon_linear.green, horizon_linear.blue)
        .lerp(Vec3::new(0.09, 0.105, 0.13), storm * 0.62)
        + Vec3::new(0.35, 0.40, 0.55) * lightning;
    clear_color.0 = Color::linear_rgb(storm_sky.x, storm_sky.y, storm_sky.z);
    let ambient_mul = settings.0.ambient_light.clamp(0.0, 2.0);
    ambient.brightness = if in_menu_scene {
        220.0 * ambient_mul
    } else {
        (14.0 + 186.0 * factor) * ambient_mul * (1.0 - storm * 0.55) + lightning * 500.0
    };

    let golden = (1.0 - (factor - 0.55).abs() * 3.5).clamp(0.0, 1.0);
    let sun_col = Color::srgb(
        1.0,
        (0.86 + 0.14 * factor) - golden * 0.14,
        (0.72 + 0.28 * factor) - golden * 0.28,
    );

    if let Ok((mut light, mut transform)) = suns.single_mut() {
        let light_dir = if in_menu_scene {
            Vec3::new(-0.35, 0.72, -0.59).normalize()
        } else if sun_dir.y > 0.0 {
            sun_dir
        } else {
            // Overhead moonlight so caves and overhangs never get lit upward through the terrain.
            Vec3::new(-sun_dir.x, (-sun_dir.y).max(0.28), -sun_dir.z).normalize()
        };
        let horizon_fade = if sun_dir.y > 0.0 {
            (sun_dir.y / 0.16).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let moon_fade = if sun_dir.y <= 0.0 {
            ((-sun_dir.y) / 0.22).clamp(0.0, 1.0)
        } else {
            0.0
        };
        light.illuminance = if in_menu_scene {
            // Solari ignores GlobalAmbientLight (the raster menu's main fill
            // light), so the menu backdrop needs a brighter key light there.
            if render_engine::rt_active() {
                220.0
            } else {
                45.0
            }
        } else if sun_dir.y > 0.0 {
            (2000.0 * factor * factor + 6000.0 * factor) * horizon_fade
                * (1.0 - storm * 0.78)
        } else {
            95.0 * moon_fade * (1.0 - storm * 0.28)
        } + lightning * 35_000.0;
        let base_light_color = if in_menu_scene || sun_dir.y <= 0.0 {
            Color::srgb(0.55, 0.68, 0.96)
        } else {
            sun_col
        };
        let base_linear = base_light_color.to_linear();
        light.color = Color::linear_rgb(
            base_linear.red + (0.72 - base_linear.red) * lightning,
            base_linear.green + (0.80 - base_linear.green) * lightning,
            base_linear.blue + (1.00 - base_linear.blue) * lightning,
        );
        let up = if light_dir.y.abs() < 0.9 {
            Vec3::Y
        } else {
            Vec3::X
        };
        transform.look_to(-light_dir, up);
    }
    let underwater = shader_state.enabled
        && settings.0.shader_effect(ShaderEffect::Underwater)
        && !in_menu_scene
        && player_query.single().is_ok_and(|camera| {
            let position = camera.translation;
            let cell = position.floor().as_ivec3();
            world.0.block_at_world(cell.x, cell.y, cell.z).is_water()
                && (position.y - (cell.y as f32) < 0.88
                    || world
                        .0
                        .block_at_world(cell.x, cell.y + 1, cell.z)
                        .is_water())
        });
    if let Ok((mut fog, mut post)) = fogs.single_mut() {
        let target = if underwater { 1.0 } else { 0.0 };
        post.underwater += (target - post.underwater) * (1.0 - (-12.0 * update_dt).exp());
        fog.color = if shader_state.enabled && settings.0.shader_effect(ShaderEffect::DistanceFog) {
            let fog_horizon = Vec3::new(horizon_linear.red, horizon_linear.green, horizon_linear.blue)
                .lerp(Vec3::new(0.105, 0.12, 0.145), storm * 0.58);
            Color::linear_rgb(fog_horizon.x, fog_horizon.y, fog_horizon.z)
        } else {
            Color::NONE
        };
        if underwater {
            fog.color = Color::linear_rgb(0.018, 0.12, 0.16);
            fog.falloff = FogFalloff::Exponential { density: 0.085 };
        } else if in_menu_scene {
            let drift = (time.elapsed_secs() * 0.35).sin() * 2.5;
            fog.falloff = FogFalloff::Linear {
                start: 16.0 + drift,
                end: 64.0 + drift * 1.5,
            };
        } else {
            let end = (f32::from(settings.0.render_distance.clamp(2, 32)) * 16.0 * 0.96).max(48.0);
            fog.falloff = FogFalloff::ExponentialSquared {
                density: (1.8 / end) * (1.0 + storm * 0.65),
            };
        }
    }
    if let Ok((mut vol, mut vol_tf)) = fog_volumes.single_mut() {
        if let Ok(ptf) = player_query.single() {
            vol_tf.translation = ptf.translation;
        }
        vol.fog_color = horizon;
        vol.light_tint = sun_col;
        vol.light_intensity = 0.65 * settings.0.sunshafts_multiplier();
        vol.density_factor = if !render_engine::fsr_active_for(&settings.0)
            && shader_state.enabled
            && shader_state.profile.use_volumetric_fog()
            && settings.0.shader_effect(ShaderEffect::VolumetricFog)
        {
            0.003 + golden * 0.003
        } else {
            0.0
        };
    }
}

fn sync_quality_profile(
    mut commands: Commands,
    shader_state: Res<shader_pack::ShaderPackState>,
    settings: Res<RuntimeSettings>,
    mut shadow_map: ResMut<DirectionalLightShadowMap>,
    cameras: Query<Entity, With<Camera3d>>,
    mut suns: Query<(Entity, &mut DirectionalLight)>,
) {
    let _cpu_span = crate::cpu_profile::span("sync_quality_profile");
    if !shader_state.is_changed() && !settings.is_changed() {
        return;
    }
    let size = shadow_layout(&settings.0, shader_state.profile).0;
    if shadow_map.size != size {
        shadow_map.size = size;
    }
    let (_, _, _, profile_level) = shader_state.profile.extended_params();
    let fsr_active = render_engine::fsr_active_for(&settings.0);
    let mb_mode = settings.0.motion_blur_mode();

    for cam_entity in &cameras {
        let mut ec = commands.entity(cam_entity);
        ec.insert(shadow_filter(settings.0.shadow_budget));

        if render_engine::raster_motion_blur(&settings.0, render_engine::active_mode(), fsr_active) {
            ec.insert(MotionBlur {
                shutter_angle: mb_mode.shutter_angle(),
                samples: mb_mode.samples(),
            });
        } else {
            ec.remove::<MotionBlur>();
        }

        if !fsr_active
            && shader_state.enabled
            && shader_state.profile.use_volumetric_fog()
            && settings.0.shader_effect(ShaderEffect::VolumetricFog)
        {
            ec.insert(VolumetricFog {
                ambient_intensity: 0.008,
                step_count: if profile_level >= 3 { 48 } else { 32 },
                jitter: 0.5,
                ..default()
            });
        } else {
            ec.remove::<VolumetricFog>();
        }

        let rt_active = crate::render_engine::active_mode().uses_solari_gi();
        let want_dof = if rt_active {
            settings.0.rt_fx_dof_enabled
        } else {
            !fsr_active
                && shader_state.enabled
                && shader_state.profile.use_dof()
                && settings.0.shader_effect(ShaderEffect::DepthOfField)
        };
        if want_dof {
            ec.insert(DepthOfField {
                mode: DepthOfFieldMode::Gaussian,
                focal_distance: if rt_active { f32::from(settings.0.rt_fx_focus_distance) } else { 28.0 },
                aperture_f_stops: if rt_active { 16.0 } else { 11.0 },
                max_circle_of_confusion_diameter: if rt_active { 1.5 } else { 4.0 },
                max_depth: 180.0,
                ..default()
            });
        } else {
            ec.remove::<DepthOfField>();
        }
    }

    let sun_shadows = settings.0.shadows_enabled
        && !render_engine::ultra_active()
        && !settings.0.render_engine_mode().uses_raytracing();
    for (sun_entity, mut light) in &mut suns {
        // In Solari RT/PT modes sun shadows come from the ray-traced lighting,
        // and in Ultra Performance the shadow pass is skipped entirely — in both
        // cases Bevy's cascade raster shadow maps stay off.
        light.shadow_maps_enabled = sun_shadows;
        let mut ec = commands.entity(sun_entity);
        if render_engine::rt_active() {
            ec.insert(bevy::light::SunDisk { angular_size: RT_SUN_ANGULAR_DIAMETER, intensity: 1.0 });
        } else {
            ec.remove::<bevy::light::SunDisk>();
        }
        // Sync cascade layout with the selected raster shadow budget.
        ec.insert(shadow_cascade_builder(&settings.0, shader_state.profile).build());
        if sun_shadows
            && !fsr_active
            && settings.0.shader_effect(ShaderEffect::SunShafts)
            && shader_state.enabled
            && shader_state.profile.use_volumetric_fog()
            && settings.0.shader_effect(ShaderEffect::VolumetricFog)
        {
            ec.insert(VolumetricLight);
        } else {
            ec.remove::<VolumetricLight>();
        }
    }
}

fn sync_window_settings(
    settings: Res<RuntimeSettings>,
    mut last_applied: Local<Option<(u32, u32, bool, FrameLimit)>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    let _cpu_span = crate::cpu_profile::span("sync_window_settings");
    let want = (
        settings.0.window_width.clamp(640, 7680),
        settings.0.window_height.clamp(480, 4320),
        settings.0.fullscreen,
        settings.0.frame_limit_mode(),
    );
    if last_applied.as_ref() == Some(&want) {
        return;
    }
    let Ok(mut window) = windows.single_mut() else {
        return;
    };
    let (w, h, fullscreen, limit) = want;
    if fullscreen {
        if !matches!(window.mode, WindowMode::BorderlessFullscreen(_)) {
            window.mode = WindowMode::BorderlessFullscreen(MonitorSelection::Primary);
        }
    } else if !matches!(window.mode, WindowMode::Windowed) {
        window.mode = WindowMode::Windowed;
    }
    if !fullscreen {
        let prev_size_or_mode = last_applied.map(|(pw, ph, pf, _)| (pw, ph, pf));
        if prev_size_or_mode != Some((w, h, false)) {
            window.resolution.set_physical_resolution(w, h);
        }
    }
    let target_present = match limit {
        FrameLimit::VSync => PresentMode::AutoVsync,
        FrameLimit::Fps(_) | FrameLimit::Unlimited => PresentMode::AutoNoVsync,
    };
    if window.present_mode != target_present {
        window.present_mode = target_present;
    }
    if cpu_profile::enabled() {
        cpu_profile::write_line(&format!("[cpu-profile] frame_limit={limit:?} present_mode={:?}", window.present_mode));
    }
    *last_applied = Some(want);
}

// Start-to-start wall time includes rendering/presentation waits and pacing;
// individual system spans below measure bodies, not scheduler queue time.
fn profile_frame_interval(mut previous: Local<Option<Instant>>) {
    if !cpu_profile::enabled() {
        return;
    }
    let now = Instant::now();
    if let Some(start) = previous.replace(now) {
        cpu_profile::record("frame_interval", now.duration_since(start).as_secs_f64() * 1000.0);
    }
}

fn pace_frame_rate(settings: Res<RuntimeSettings>, mut next_deadline: Local<Option<Instant>>) {
    let _cpu_span = crate::cpu_profile::span("pace_frame_rate");
    let FrameLimit::Fps(target_fps) = settings.0.frame_limit_mode() else {
        *next_deadline = None;
        return;
    };
    let target_period = Duration::from_secs_f64(1.0 / f64::from(target_fps.max(30)));
    let now = Instant::now();
    let deadline = match *next_deadline {
        Some(prev) => {
            if now > prev + target_period * 2 {
                now + target_period
            } else {
                prev
            }
        }
        None => {
            *next_deadline = Some(now + target_period);
            return;
        }
    };
    if deadline > now {
        let remaining = deadline - now;
        let spin_margin = Duration::from_micros(1_200);
        if remaining > spin_margin {
            thread::sleep(remaining - spin_margin);
        }
        while Instant::now() < deadline {
            std::hint::spin_loop();
        }
    }
    let after = Instant::now();
    *next_deadline = Some(if after > deadline + target_period {
        after + target_period
    } else {
        deadline + target_period
    });
}

fn simulate_fluids(
    time: Res<Time>,
    mut world: ResMut<WorldState>,
    mut clock: ResMut<crate::world::FluidSimulationClock>,
    mut entity_map: ResMut<ChunkEntityMap>,
    session: Res<GameSession>,
    menu: Res<MenuState>,
) {
    let _cpu_span = crate::cpu_profile::span("simulate_fluids");
    if session.screen != AppScreen::Playing || menu.open || menu.options_open {
        return;
    }
    let Some(advance_lava) = clock.advance(time.delta_secs()) else {
        return;
    };
    let result = crate::world::simulate_fluid_updates(&mut world.0, 64, advance_lava);
    if !result.needs_light_recompute {
        return;
    }

    let mut changed_chunks = HashSet::new();
    let mut rebuild_chunks = HashSet::new();
    for &(x, _y, z) in &result.changed_positions {
        let cx = x.div_euclid(crate::world::W as i32);
        let cz = z.div_euclid(crate::world::D as i32);
        let local_x = x.rem_euclid(crate::world::W as i32);
        let local_z = z.rem_euclid(crate::world::D as i32);
        changed_chunks.insert((cx, cz));
        rebuild_chunks.insert((cx, cz));
        let x_edge = if local_x == 0 {
            Some(-1)
        } else if local_x == crate::world::W as i32 - 1 {
            Some(1)
        } else {
            None
        };
        let z_edge = if local_z == 0 {
            Some(-1)
        } else if local_z == crate::world::D as i32 - 1 {
            Some(1)
        } else {
            None
        };
        if let Some(dx) = x_edge {
            rebuild_chunks.insert((cx + dx, cz));
        }
        if let Some(dz) = z_edge {
            rebuild_chunks.insert((cx, cz + dz));
        }
        if let (Some(dx), Some(dz)) = (x_edge, z_edge) {
            rebuild_chunks.insert((cx + dx, cz + dz));
        }
    }

    for (cx, cz) in changed_chunks {
        rebuild_chunks.extend(lighting::propagate_local(&mut world.0.loaded, cx, cz));
    }
    for key in rebuild_chunks {
        if !world.0.loaded.contains_key(&key) {
            continue;
        }
        let revision = entity_map.edit_revisions.entry(key).or_insert(0);
        *revision = revision.wrapping_add(1);
        entity_map.queue_rebuild(key);
    }
}

/// Chunk is inside the on-screen processing zone: the camera frustum expanded
/// by `margin` blocks on the X/Z axes, so the loading/rebuild frontier sits
/// slightly off-screen ("only visible chunks + a border"). Without a camera
/// everything counts as in-zone (old behavior).
fn chunk_in_view_zone(frustum: Option<&Frustum>, cx: i32, cz: i32, margin: f32) -> bool {
    let Some(frustum) = frustum else {
        return true;
    };
    let world_aabb = Aabb {
        center: Vec3A::new(cx as f32 * 16.0 + 8.0, 64.0, cz as f32 * 16.0 + 8.0),
        half_extents: Vec3A::new(8.0 + margin, 64.0, 8.0 + margin),
    };
    frustum.intersects_obb_identity(&world_aabb)
}

/// View-zone border width in blocks (2 chunks around the screen edge).
const VIEW_ZONE_MARGIN: f32 = 32.0;

/// Keep one chunk of hysteresis when downgrading an existing full-detail mesh.
fn wants_simplified_mesh(
    distance_sq: i32,
    full_detail_radius: Option<i32>,
    already_simplified: bool,
) -> bool {
    full_detail_radius.is_some_and(|radius| {
        let threshold = radius + i32::from(!already_simplified);
        distance_sq > threshold * threshold
    })
}

#[cfg(test)]
#[test]
fn terrain_lod_upgrades_inside_full_radius_and_has_hysteresis_outside_it() {
    assert!(!wants_simplified_mesh(8 * 8, Some(8), true));
    assert!(wants_simplified_mesh(9 * 9, Some(8), true));
    assert!(!wants_simplified_mesh(9 * 9, Some(8), false));
    assert!(wants_simplified_mesh(10 * 10, Some(8), false));
    assert!(!wants_simplified_mesh(10 * 10, None, true));
}

#[cfg(test)]
#[test]
fn repeated_edits_coalesce_and_invalidate_in_flight_meshes() {
    let mut map = ChunkEntityMap::default();
    let key = (-1, 2);
    map.invalidate_rebuild(key);
    let worker_revision = map.edit_revisions[&key];
    // Simulate dispatch, followed by several edits before the worker finishes.
    assert_eq!(map.rebuild_queue.pop_front(), Some(key));
    map.rebuild_set.remove(&key);
    for _ in 0..10 {
        map.invalidate_rebuild(key);
    }
    assert_ne!(map.edit_revisions[&key], worker_revision);
    assert_eq!(map.edit_revisions[&key], 11);
    assert_eq!(map.rebuild_queue.len(), 1);
    assert_eq!(map.rebuild_set.len(), 1);
    map.clear();
    assert!(map.rebuild_queue.is_empty());
    assert!(map.edit_revisions.is_empty());
}

const NEAR_REBUILD_RADIUS_SQ: i32 = 4;

fn chunk_rebuild_priority(distance_sq: i32, detail_upgrade: bool, on_screen: bool) -> (u8, i32) {
    let band = if distance_sq <= NEAR_REBUILD_RADIUS_SQ {
        0
    } else if detail_upgrade {
        1
    } else if !on_screen {
        2
    } else {
        3
    };
    (band, distance_sq)
}

#[cfg(test)]
#[test]
fn chunk_rebuilds_under_the_player_beat_distant_detail_upgrades() {
    let underfoot = chunk_rebuild_priority(0, false, false);
    let nearby_offscreen = chunk_rebuild_priority(2, false, false);
    let distant_upgrade = chunk_rebuild_priority(25, true, true);
    let distant_normal = chunk_rebuild_priority(25, false, true);
    assert!(underfoot < nearby_offscreen);
    assert!(nearby_offscreen < distant_upgrade);
    assert!(distant_upgrade < distant_normal);
}

#[cfg(test)]
#[test]
fn chunk_ram_cache_is_bounded_and_returns_the_most_recent_voxel_data() {
    let mut cache = ChunkDataCache::default();
    for x in 0..=CHUNK_CACHE_CAPACITY as i32 {
        cache.remember(ChunkData::new(x, 0));
    }
    assert_eq!(cache.recent.len(), CHUNK_CACHE_CAPACITY);
    assert!(cache.take((0, 0)).is_none());

    let mut edited = ChunkData::new(1, 0);
    edited.set(0, 0, 0, world::Block::STONE);
    cache.remember(edited);
    assert_eq!(cache.recent.len(), CHUNK_CACHE_CAPACITY);
    let restored = cache.take((1, 0)).unwrap();
    assert!(restored.blocks[0] == world::Block::STONE);
    assert!(cache.take((1, 0)).is_none());
    assert_eq!(cache.hits, 1);
}

#[allow(clippy::too_many_arguments)]
fn stream_chunks(
    mut commands: Commands,
    mut world: ResMut<WorldState>,
    mut streamer: ResMut<ChunkStreamer>,
    mut entity_map: ResMut<ChunkEntityMap>,
    render_assets: Res<ChunkRenderAssets>,
    settings: Res<RuntimeSettings>,
    benchmark: Res<benchmark::BenchmarkState>,
    session: Res<GameSession>,
    menu: Res<MenuState>,
    mut meshes: ResMut<Assets<Mesh>>,
    player: Query<&Transform, With<Player>>,
    cam_query: Query<&Frustum, With<Camera3d>>,
    chunk_entities: Query<(Entity, &ChunkMesh), Without<ChunkWaterMesh>>,
    water_entities: Query<(Entity, &ChunkWaterMesh), Without<ChunkMesh>>,
    non_casters: Query<(), With<NotShadowCaster>>,
    (adapter, mut rt_chunk_budget, mut apply_profile): (
        Option<Res<bevy::render::renderer::RenderAdapter>>,
        Local<rt_chunk_budget::RtChunkBudget>,
        Local<chunk_apply_profile::ApplyProfile>,
    ),
) {
    let _cpu_span = crate::cpu_profile::span("stream_chunks");
    if benchmark.pauses_streaming() {
        return;
    }
    let rt_mesh_sig = (render_engine::rt_active(), render_engine::rt_bvh_active());
    if session.screen != AppScreen::Playing {
        if entity_map
            .last_rt_mesh_signature
            .is_some_and(|prev| prev != rt_mesh_sig)
            && !world.0.loaded.is_empty()
        {
            for (entity, _) in &chunk_entities {
                commands.entity(entity).despawn();
            }
            for (entity, _) in &water_entities {
                commands.entity(entity).despawn();
            }
            entity_map.opaque.clear();
            entity_map.water.clear();
            spawn_loaded_chunk_meshes(
                &mut commands,
                &mut meshes,
                &world.0,
                &mut entity_map,
                &render_assets.material,
                &render_assets.water_material,
                render_assets.tile_size,
                render_assets.texture_layout.as_ref(),
            );
        }
        entity_map.last_rt_mesh_signature = Some(rt_mesh_sig);
        return;
    }
    let Ok(player_transform) = player.single() else {
        return;
    };
    let frame_start = Instant::now();
    let before_apply = chunk_apply_profile::start();
    apply_profile.count("frames", 1);
    let paused = (menu.open || menu.options_open) && !benchmark.streaming_active();
    let stream_budget = if paused {
        Duration::from_millis(8)
    } else {
        Duration::from_micros(2_200)
    };
    let worker_count = streamer.worker_count;
    let (base_spawn, base_rebuild, base_pending) = settings.0.chunk_update_caps();
    let mut spawn_limit = if paused { worker_count.clamp(4, 12) } else { base_spawn };
    let pending_limit = streaming_policy::pending_limit(
        worker_count,
        if paused { base_pending.max(10) } else { base_pending },
    );
    let rebuild_limit = streaming_policy::rebuild_dispatch_limit(worker_count, base_rebuild);
    let view_fwd = player_transform.forward();
    let fwd_len = (view_fwd.x * view_fwd.x + view_fwd.z * view_fwd.z).sqrt();
    let (fx, fz) = if fwd_len > 1e-4 {
        (view_fwd.x / fwd_len, view_fwd.z / fwd_len)
    } else {
        (0.0, 0.0)
    };
    let player_cx = (player_transform.translation.x / 16.0).floor() as i32;
    let player_cz = (player_transform.translation.z / 16.0).floor() as i32;
    let frustum = cam_query.single().ok();
    let requested_radius = i32::from(settings.0.render_distance.clamp(2, 32));
    let (radius, pause_uploads) = if rt_mesh_sig.1 {
        // Slab growth and BLAS creation can briefly keep both allocations
        // alive. Limit the number of new meshes before the next budget sample.
        spawn_limit = spawn_limit.min(2);
        let loaded_radius = entity_map.all_loaded_at.and_then(|(cx, cz, radius)| {
            ((cx, cz) == (player_cx, player_cz)).then_some(radius)
        });
        rt_chunk_budget.update(requested_radius, loaded_radius, adapter.as_deref())
    } else {
        *rt_chunk_budget = Default::default();
        (requested_radius, false)
    };
    let radius_sq = radius * radius;
    let lod_radius = if rt_mesh_sig.0 {
        None
    } else {
        settings.0.terrain_lod_radius()
    };
    let chunk_distance_sq = |(cx, cz): (i32, i32)| (cx - player_cx).pow(2) + (cz - player_cz).pow(2);
    let retain_radius = radius + if rt_mesh_sig.1 { 1 } else { 2 };
    let retain_sq = retain_radius * retain_radius;
    let shadow_radius_sq = shadow_caster_radius_sq(settings.0.shadow_budget);
    let active_world_id = session.active_world.as_ref().map(|w| w.id.clone());
    let world_changed = entity_map.last_world_id != active_world_id;

    if world_changed {
        entity_map.simplified_chunks.clear();
        entity_map.last_lod_origin = None;
    }
    // A void (or water-only) view is valid, not a reason to reset streaming
    // bookkeeping every frame. Recover maps only if real entities need indexing.
    if world_changed
        || (entity_map.opaque.is_empty() && !chunk_entities.is_empty())
        || (entity_map.water.is_empty() && !water_entities.is_empty())
    {
        entity_map.opaque.clear();
        entity_map.water.clear();
        entity_map.rebuild_queue.clear();
        entity_map.rebuild_set.clear();
        entity_map.deferred_rebuilds.clear();
        entity_map.last_shadow_caster_origin = None;
        entity_map.last_evict_chunk = None;
        entity_map.all_loaded_at = None;
        if entity_map.last_world_id != active_world_id {
            streamer.reset();
        }
        entity_map.last_world_id = active_world_id.clone();
        for (entity, chunk) in &chunk_entities {
            entity_map.opaque.insert((chunk.cx, chunk.cz), entity);
        }
        for (entity, water) in &water_entities {
            entity_map.water.insert((water.cx, water.cz), entity);
        }
    }

    let texture_layout_changed = !world_changed
        && entity_map
            .last_texture_layout_revision
            .is_some_and(|revision| revision != render_assets.texture_layout_revision);
    let rt_sig_changed = !world_changed
        && entity_map
            .last_rt_mesh_signature
            .is_some_and(|prev| prev != rt_mesh_sig);
    if texture_layout_changed || rt_sig_changed {
        // Chunk meshes are baked for the current RT mesh format (bevy vs solari
        // vertex layout and RT proxies) and texture slot layout, so stale meshes
        // render as garbage once either changes. Invalidate in-flight worker
        // results and discard the old meshes before rebuilding.
        streamer.reset_jobs();
        for (entity, _) in &chunk_entities {
            commands.entity(entity).despawn();
        }
        for (entity, _) in &water_entities {
            commands.entity(entity).despawn();
        }
        entity_map.opaque.clear();
        entity_map.water.clear();
        entity_map.rebuild_queue.clear();
        entity_map.rebuild_set.clear();
        entity_map.deferred_rebuilds.clear();
        if rt_mesh_sig.1 {
            // Going from Raster at long range to Solari must use the same
            // bounded upload path as ordinary streaming.
            entity_map.simplified_chunks.clear();
            entity_map.last_lod_origin = None;
            entity_map.last_evict_chunk = None;
            for &key in world.0.loaded.keys() {
                if chunk_distance_sq(key) <= retain_sq {
                    entity_map.queue_rebuild(key);
                }
            }
        } else {
            spawn_loaded_chunk_meshes(
                &mut commands,
                &mut meshes,
                &world.0,
                &mut entity_map,
                &render_assets.material,
                &render_assets.water_material,
                render_assets.tile_size,
                render_assets.texture_layout.as_ref(),
            );
        }
    }
    entity_map.last_texture_layout_revision = Some(render_assets.texture_layout_revision);
    entity_map.last_rt_mesh_signature = Some(rt_mesh_sig);

    let caster_origin = (player_cx, player_cz, shadow_radius_sq);
    if entity_map.last_shadow_caster_origin != Some(caster_origin)
        || texture_layout_changed
        || rt_sig_changed
    {
        entity_map.last_shadow_caster_origin = Some(caster_origin);
        // Sweep all resident opaque meshes, not only the neighbourhood of the
        // new position. A camera teleport can strand old casters outside it.
        for (&(cx, cz), &entity) in &entity_map.opaque {
            let dx = cx - player_cx;
            let dz = cz - player_cz;
            let disable = dx * dx + dz * dz > shadow_radius_sq;
            if disable != non_casters.contains(entity) {
                if let Ok(mut ec) = commands.get_entity(entity) {
                    if disable {
                        ec.insert(NotShadowCaster);
                    } else {
                        ec.remove::<NotShadowCaster>();
                    }
                }
            }
        }
    }

    let eviction_profile = crate::cpu_profile::span("stream_chunks_evict_residents");
    if entity_map.last_evict_chunk != Some((player_cx, player_cz))
        || entity_map.last_evict_radius != radius
    {
        entity_map.last_evict_chunk = Some((player_cx, player_cz));
        entity_map.last_evict_radius = radius;
        entity_map.all_loaded_at = None;

        world.0.known_empty.retain(|&key| chunk_distance_sq(key) <= retain_sq);
        let mut candidates: Vec<_> = world.0.loaded.keys().copied()
            .filter(|&key| chunk_distance_sq(key) > retain_sq)
            .collect();
        // If many leave at once, keep the closest of that batch in RAM.
        candidates.sort_unstable_by_key(|&key| std::cmp::Reverse(chunk_distance_sq(key)));
        let mut removed_chunks = Vec::new();
        for key in candidates {
            if world.0.dirty_chunks.contains(&key) {
                if let (Some(world_id), Some(data)) =
                    (active_world_id.as_deref(), world.0.loaded.get(&key))
                {
                    if let Err(err) = save_load::save_chunk_delta(world_id, &world.0, data) {
                        eprintln!("Could not save chunk {key:?} before eviction: {err}");
                        continue;
                    }
                }
                world.0.dirty_chunks.remove(&key);
            }
            if let Some(entity) = entity_map.opaque.remove(&key) {
                commands.entity(entity).despawn();
            }
            if let Some(entity) = entity_map.water.remove(&key) {
                commands.entity(entity).despawn();
            }
            world.0.deactivate_fluid_updates_in_chunk(key.0, key.1);
            if let Some(data) = world.0.loaded.remove(&key) {
                // A server remains authoritative; do not replace fetches with old local copies.
                if session.connected_server.is_none() {
                    streamer.cache.remember(data);
                }
            }
            streamer.ready_rebuilds.retain(|r| (r.cx, r.cz) != key);
            if streamer.rebuilding.contains(&key) {
                let revision = entity_map.edit_revisions.entry(key).or_default();
                *revision = revision.wrapping_add(1);
            } else {
                entity_map.edit_revisions.remove(&key);
            }
            entity_map.simplified_chunks.remove(&key);
            removed_chunks.push(key);
        }
        for (cx, cz) in removed_chunks {
            for (dx, dz) in [
                (-1, 0),
                (1, 0),
                (0, -1),
                (0, 1),
                (-1, -1),
                (-1, 1),
                (1, -1),
                (1, 1),
            ] {
                let neighbour_key = (cx + dx, cz + dz);
                let ndx = neighbour_key.0 - player_cx;
                let ndz = neighbour_key.1 - player_cz;
                if ndx * ndx + ndz * ndz <= 12 * 12 && world.0.loaded.contains_key(&neighbour_key) {
                    entity_map.invalidate_rebuild(neighbour_key);
                }
            }
        }
    }

    drop(eviction_profile);
    if pause_uploads {
        return;
    }
    let lod_origin = ((player_cx, player_cz), lod_radius);
    if entity_map.last_lod_origin != Some(lod_origin) {
        entity_map.last_lod_origin = Some(lod_origin);
        if lod_radius.is_some() || !entity_map.simplified_chunks.is_empty() {
            for &key in world.0.loaded.keys() {
                let current = entity_map.simplified_chunks.contains(&key);
                if wants_simplified_mesh(chunk_distance_sq(key), lod_radius, current) != current {
                    entity_map.queue_rebuild(key);
                }
            }
        }
    }

    let streamer_mut = &mut *streamer;
    if let Ok(receiver) = streamer_mut.results.lock() {
        // Workers can finish together. Bound integration even when the result
        // channel holds a burst (including obsolete results after a reset).
        for _ in 0..streaming_policy::result_batch(worker_count) {
            let Ok(result) = receiver.try_recv() else { break };
            match result {
                ChunkResult::Generated {
                    cx,
                    cz,
                    generation,
                    data,
                    blocks_are_air,
                    mesh,
                } => {
                    if generation != streamer_mut.generation {
                        continue;
                    }
                    let key = (cx, cz);
                    streamer_mut.pending.remove(&key);
                    let dx = cx - player_cx;
                    let dz = cz - player_cz;
                    let in_retained_area = dx * dx + dz * dz <= retain_sq;
                    if !world.0.is_chunk_known(key)
                        && in_retained_area
                        && world.0.try_store_empty_marker(
                            &data,
                            session.connected_server.is_none(),
                            blocks_are_air,
                        )
                    {
                        apply_profile.count("generated_empty_markers", 1);
                    } else if !world.0.is_chunk_known(key)
                        && in_retained_area
                        && streamer_mut.ready_set.insert(key)
                    {
                        streamer_mut
                            .ready
                            .push(GeneratedChunk { cx, cz, data, mesh, ready_since: chunk_apply_profile::start() });
                    }
                }
                ChunkResult::Rebuilt {
                    cx,
                    cz,
                    generation,
                    revision,
                    mesh,
                } => {
                    if generation != streamer_mut.generation {
                        continue;
                    }
                    let key = (cx, cz);
                    streamer_mut.rebuilding.remove(&key);
                    let cur_rev = entity_map.edit_revisions.get(&key).copied().unwrap_or(0);
                    if revision == cur_rev && world.0.loaded.contains_key(&key) {
                        streamer_mut.ready_rebuilds.push(RebuiltChunk {
                            ready_since: chunk_apply_profile::start(),
                            cx,
                            cz,
                            revision,
                            mesh,
                        });
                    }
                }
            }
        }
    }

    if !streamer_mut.ready.is_empty() {
        let ready = &mut streamer_mut.ready;
        let ready_set = &mut streamer_mut.ready_set;
        ready.retain(|r| {
            let dx = r.cx - player_cx;
            let dz = r.cz - player_cz;
            let keep =
                !world.0.is_chunk_known((r.cx, r.cz)) && dx * dx + dz * dz <= retain_sq;
            if !keep {
                ready_set.remove(&(r.cx, r.cz));
            }
            keep
        });
        ready.sort_unstable_by(|a, b| {
            let score = |r: &GeneratedChunk| {
                let dx = (r.cx - player_cx) as f32;
                let dz = (r.cz - player_cz) as f32;
                let d2 = dx * dx + dz * dz;
                if paused || d2 <= 16.0 || fwd_len <= 1e-4 {
                    d2
                } else {
                    let dot = (dx * fx + dz * fz) / d2.sqrt();
                    d2 * (1.25 - 0.50 * dot)
                }
            };
            score(b).total_cmp(&score(a))
        });
    }

    apply_profile.elapsed("before_generated_apply", before_apply);
    let mut generated_attempts = 0;
    let mut border_rebuilds = HashSet::new();
    for _ in 0..spawn_limit {
        if frame_start.elapsed() >= stream_budget {
            if !streamer.ready.is_empty() {
                apply_profile.count("generated_budget_stops", 1);
            }
            break;
        }
        let Some(result) = streamer.ready.pop() else {
            break;
        };
        generated_attempts += 1;
        let key = (result.cx, result.cz);
        apply_profile.elapsed("generated_ready_wait", result.ready_since);
        streamer.ready_set.remove(&key);
        if world.0.is_chunk_known(key) {
            apply_profile.count("generated_duplicate_drops", 1);
            continue;
        }
        let chunk_started = chunk_apply_profile::start();
        let dx = result.cx - player_cx;
        let dz = result.cz - player_cz;
        let dist_sq = dx * dx + dz * dz;
        let GeneratedChunk {
            ready_since: _,
            cx,
            cz,
            data,
            mesh: built,
        } = result;
        let phase_started = chunk_apply_profile::start();
        if !world.0.insert_streamed_chunk(data, session.connected_server.is_none()) {
            apply_profile.elapsed("insert_and_fluid_activation", phase_started);
            apply_profile.count("generated_empty_markers", 1);
            continue;
        }
        let has_water = built.water.is_some();
        if built.simplified {
            entity_map.simplified_chunks.insert(key);
        }
        if wants_simplified_mesh(dist_sq, lod_radius, built.simplified) != built.simplified {
            entity_map.queue_rebuild(key);
        }
        world.0.activate_fluid_updates_in_chunk(cx, cz);
        apply_profile.elapsed("insert_and_fluid_activation", phase_started);

        let phase_started = chunk_apply_profile::start();
        let lit_dirty = lighting::propagate_border_for_chunk(&mut world.0.loaded, cx, cz);
        apply_profile.elapsed("border_lighting", phase_started);
        apply_profile.count("lighting_changed_chunks", lit_dirty.len());
        let phase_started = chunk_apply_profile::start();
        for (lx, lz) in lit_dirty {
            // Corner light also samples adjacent chunks, so changing one light
            // array can invalidate a neighbour's already prepared mesh.
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let affected = (lx + dx, lz + dz);
                    if world.0.loaded.contains_key(&affected) {
                        border_rebuilds.insert(affected);
                    }
                }
            }
        }

        apply_profile.elapsed("light_invalidation_collect", phase_started);
        let phase_started = chunk_apply_profile::start();
        if let Some(prep) = built.opaque {
            let mesh_handle = meshes.add(prep.primary);
            let mut ec = commands.spawn((
                Mesh3d(mesh_handle),
                MeshMaterial3d(render_assets.material.clone()),
                Transform::from_xyz(cx as f32 * 16.0, 0.0, cz as f32 * 16.0),
                ChunkMesh { cx, cz },
            ));
            if let Some(rt_mesh) = prep.rt_proxy {
                ec.insert(world::ChunkRtSourceMesh(meshes.add(rt_mesh)));
            }
            if dist_sq > shadow_radius_sq {
                ec.insert(NotShadowCaster);
            }
            entity_map.opaque.insert(key, ec.id());
        }
        if let Some(prep) = built.water {
            let water_handle = meshes.add(prep.primary);
            let mut ec = commands.spawn((
                Mesh3d(water_handle),
                MeshMaterial3d(render_assets.water_material.clone()),
                Transform::from_xyz(cx as f32 * 16.0, 0.0, cz as f32 * 16.0),
                ChunkWaterMesh { cx, cz },
                NotShadowCaster,
            ));
            if let Some(rt_mesh) = prep.rt_proxy {
                ec.insert(world::ChunkRtSourceMesh(meshes.add(rt_mesh)));
            }
            entity_map.water.insert(key, ec.id());
        }

        apply_profile.elapsed("generated_assets_and_commands", phase_started);
        let phase_started = chunk_apply_profile::start();
        let near_border = dist_sq <= 12 * 12;
        let mut any_important_neighbour = false;
        for (ndx, ndz) in [
            (-1, 0),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (-1, 1),
            (1, -1),
            (1, 1),
        ] {
            let neighbour_key = (cx + ndx, cz + ndz);
            if world.0.loaded.contains_key(&neighbour_key) {
                let n_dx = neighbour_key.0 - player_cx;
                let n_dz = neighbour_key.1 - player_cz;
                let n_near = n_dx * n_dx + n_dz * n_dz <= 12 * 12;
                let n_water = entity_map.water.contains_key(&neighbour_key);
                if near_border || n_near || has_water || n_water {
                    border_rebuilds.insert(neighbour_key);
                    any_important_neighbour = true;
                }
            }
        }
        if any_important_neighbour {
            border_rebuilds.insert(key);
        }
        apply_profile.elapsed("neighbor_invalidation_collect", phase_started);
        apply_profile.elapsed("generated_apply_total", chunk_started);
        apply_profile.count("generated_applied", 1);
        if frame_start.elapsed() > stream_budget {
            apply_profile.count("generated_over_budget_finishes", 1);
        }
    }
    if generated_attempts == spawn_limit && !streamer.ready.is_empty() {
        apply_profile.count("generated_count_cap_stops", 1);
    }
    apply_profile.count("rebuild_keys_invalidated", border_rebuilds.len());
    for key in border_rebuilds {
        entity_map.invalidate_rebuild(key);
    }

    let needs_detail_upgrade = |key: (i32, i32), map: &ChunkEntityMap| {
        map.simplified_chunks.contains(&key)
            && !wants_simplified_mesh(chunk_distance_sq(key), lod_radius, true)
    };
    // Never leave the chunk under the player (or its immediate neighbours)
    // waiting for camera visibility. Pause uses the time to catch up in all directions.
    let in_zone = |key: (i32, i32)| chunk_in_view_zone(frustum, key.0, key.1, VIEW_ZONE_MARGIN);
    let in_interior = |key: (i32, i32)| chunk_in_view_zone(frustum, key.0, key.1, 0.75);
    let eligible = |key| {
        paused || chunk_distance_sq(key) <= NEAR_REBUILD_RADIUS_SQ || in_zone(key)
    };
    let priority = |key, map: &ChunkEntityMap| {
        chunk_rebuild_priority(
            chunk_distance_sq(key),
            needs_detail_upgrade(key, map),
            paused || in_interior(key),
        )
    };
    let rebuild_queue_profile = crate::cpu_profile::span("stream_chunks_rebuild_queue");
    if !entity_map.deferred_rebuilds.is_empty() {
        let mut newly_eligible = Vec::with_capacity(entity_map.deferred_rebuilds.len());
        entity_map.deferred_rebuilds.retain(|&key| {
            if !world.0.loaded.contains_key(&key) {
                return false;
            }
            if eligible(key) {
                newly_eligible.push(key);
                false
            } else {
                true
            }
        });
        for key in newly_eligible {
            entity_map.queue_rebuild(key);
        }
    }
    if !entity_map.rebuild_queue.is_empty() {
        let queued: Vec<(i32, i32)> = entity_map.rebuild_queue.drain(..).collect();
        let mut in_view = Vec::with_capacity(queued.len());
        for key in queued {
            if !world.0.loaded.contains_key(&key) {
                entity_map.rebuild_set.remove(&key);
                continue;
            }
            if eligible(key) {
                in_view.push(key);
            } else {
                entity_map.rebuild_set.remove(&key);
                entity_map.deferred_rebuilds.insert(key);
            }
        }
        // Frustum intersection is relatively expensive; compute each priority
        // once instead of recalculating it in every comparison during sorting.
        in_view.sort_by_cached_key(|&key| priority(key, &entity_map));
        for key in in_view {
            entity_map.rebuild_queue.push_back(key);
        }
    }

    drop(rebuild_queue_profile);
    // Even with deferred updates, repair close light/borders and visible detail
    // upgrades. In pause, allow the rest of the rebuild queue to catch up.
    let defer_active = !paused && settings.0.defer_chunk_updates
        && (!streamer.pending.is_empty() || !streamer.ready.is_empty());
    let dispatch_started = chunk_apply_profile::start();
    let mut dispatched = 0usize;
    let mut dispatched_urgent = false;
    // A fixed eight attempts can all hit snapshots already in flight and
    // leave useful jobs behind them untouched on larger worker pools.
    let max_attempts =
        streaming_policy::rebuild_scan_limit(worker_count, entity_map.rebuild_queue.len());
    for _ in 0..max_attempts {
        let Some(&key) = entity_map.rebuild_queue.front() else {
            break;
        };
        let urgent = chunk_distance_sq(key) <= NEAR_REBUILD_RADIUS_SQ;
        if dispatched >= rebuild_limit
            || streamer.rebuilding.len() + streamer.ready_rebuilds.len() >= pending_limit
            || (frame_start.elapsed() >= stream_budget && (!urgent || dispatched_urgent))
            || (defer_active && !urgent && !needs_detail_upgrade(key, &entity_map))
        {
            break;
        }
        entity_map.rebuild_queue.pop_front();
        entity_map.rebuild_set.remove(&key);
        let Some(data) = world.0.loaded.get(&key) else {
            continue;
        };
        if streamer.rebuilding.contains(&key) {
            entity_map.queue_rebuild(key);
            continue;
        }
        let revision = entity_map.edit_revisions.get(&key).copied().unwrap_or(0);
        let job = ChunkJob::Rebuild {
            cx: key.0,
            cz: key.1,
            tile_size: render_assets.tile_size,
            texture_layout: Arc::clone(&render_assets.texture_layout),
            generation: streamer.generation,
            mesh_signature: rt_mesh_sig,
            simplified: wants_simplified_mesh(
                chunk_distance_sq(key), lod_radius, entity_map.simplified_chunks.contains(&key),
            ),
            revision,
            center: data.clone(),
            borders: world::ChunkBorders::from_world(&world.0, key.0, key.1),
        };
        if streamer.jobs.send(job).is_ok() {
            streamer.rebuilding.insert(key);
            dispatched += 1;
            dispatched_urgent |= urgent;
        } else {
            entity_map.queue_rebuild(key);
            break;
        }
    }

    apply_profile.elapsed("rebuild_snapshot_dispatch", dispatch_started);
    apply_profile.count("rebuilds_dispatched", dispatched);
    // Apply the closest finished repairs first, not in reverse completion order.
    streamer.ready_rebuilds.sort_by_cached_key(|r| {
        std::cmp::Reverse(priority((r.cx, r.cz), &entity_map))
    });
    let mut uploaded_urgent = false;
    let mut rebuild_attempts = 0;
    for _ in 0..spawn_limit {
        let urgent = streamer.ready_rebuilds.last()
            .is_some_and(|r| chunk_distance_sq((r.cx, r.cz)) <= NEAR_REBUILD_RADIUS_SQ);
        if frame_start.elapsed() >= stream_budget && (!urgent || uploaded_urgent) {
            if !streamer.ready_rebuilds.is_empty() {
                apply_profile.count("rebuild_budget_stops", 1);
            }
            break;
        }
        let Some(res) = streamer.ready_rebuilds.pop() else {
            break;
        };
        rebuild_attempts += 1;
        apply_profile.elapsed("rebuild_ready_wait", res.ready_since);
        let key = (res.cx, res.cz);
        let cur_rev = entity_map.edit_revisions.get(&key).copied().unwrap_or(0);
        if res.revision != cur_rev || !world.0.loaded.contains_key(&key) {
            apply_profile.count("rebuild_stale_drops", 1);
            continue;
        }
        let current = entity_map.simplified_chunks.contains(&key);
        let PreparedStreamMeshes { opaque, water, simplified } = res.mesh;
        if wants_simplified_mesh(chunk_distance_sq(key), lod_radius, current) != simplified {
            entity_map.queue_rebuild(key);
            apply_profile.count("rebuild_lod_drops", 1);
            continue;
        }
        let chunk_started = chunk_apply_profile::start();
        uploaded_urgent |= urgent;
        if simplified {
            entity_map.simplified_chunks.insert(key);
        } else {
            entity_map.simplified_chunks.remove(&key);
        }
        if let Some(&entity) = entity_map.opaque.get(&key) {
            if opaque.is_none() {
                commands.entity(entity).despawn();
                entity_map.opaque.remove(&key);
            } else if let (Some(prep), Ok(mut ec)) = (opaque, commands.get_entity(entity)) {
                let replacement = meshes.add(prep.primary);
                ec.insert(Mesh3d(replacement));
                if let Some(rt_mesh) = prep.rt_proxy {
                    ec.insert(world::ChunkRtSourceMesh(meshes.add(rt_mesh)));
                } else {
                    ec.remove::<world::ChunkRtSourceMesh>();
                }
            } else {
                entity_map.opaque.remove(&key);
            }
        } else if let Some(prep) = opaque {
            let mesh_handle = meshes.add(prep.primary);
            let mut ec = commands.spawn((
                Mesh3d(mesh_handle),
                MeshMaterial3d(render_assets.material.clone()),
                Transform::from_xyz(key.0 as f32 * 16.0, 0.0, key.1 as f32 * 16.0),
                ChunkMesh {
                    cx: key.0,
                    cz: key.1,
                },
            ));
            if let Some(rt_mesh) = prep.rt_proxy {
                ec.insert(world::ChunkRtSourceMesh(meshes.add(rt_mesh)));
            }
            let dx = key.0 - player_cx;
            let dz = key.1 - player_cz;
            if dx * dx + dz * dz > shadow_radius_sq {
                ec.insert(NotShadowCaster);
            }
            entity_map.opaque.insert(key, ec.id());
        }

        if let Some(&water_entity) = entity_map.water.get(&key) {
            if water.is_none() {
                commands.entity(water_entity).despawn();
                entity_map.water.remove(&key);
            } else if let (Some(prep), Ok(mut ec)) = (water, commands.get_entity(water_entity)) {
                let water_rep = meshes.add(prep.primary);
                ec.insert(Mesh3d(water_rep));
                if let Some(rt_mesh) = prep.rt_proxy {
                    ec.insert(world::ChunkRtSourceMesh(meshes.add(rt_mesh)));
                } else {
                    ec.remove::<world::ChunkRtSourceMesh>();
                }
            } else {
                entity_map.water.remove(&key);
            }
        } else if let Some(prep) = water {
            let water_handle = meshes.add(prep.primary);
            let mut ec = commands.spawn((
                Mesh3d(water_handle),
                MeshMaterial3d(render_assets.water_material.clone()),
                Transform::from_xyz(key.0 as f32 * 16.0, 0.0, key.1 as f32 * 16.0),
                ChunkWaterMesh {
                    cx: key.0,
                    cz: key.1,
                },
                NotShadowCaster,
            ));
            if let Some(rt_mesh) = prep.rt_proxy {
                ec.insert(world::ChunkRtSourceMesh(meshes.add(rt_mesh)));
            }
            entity_map.water.insert(key, ec.id());
        }
        apply_profile.elapsed("rebuild_assets_and_commands", chunk_started);
        apply_profile.count("rebuild_applied", 1);
    }
    if rebuild_attempts == spawn_limit && !streamer.ready_rebuilds.is_empty() {
        apply_profile.count("rebuild_count_cap_stops", 1);
    }

    if entity_map.cached_spiral_radius != radius {
        entity_map.cached_spiral_radius = radius;
        entity_map.cached_spiral.clear();
        entity_map.all_loaded_at = None;
        for dz in -radius..=radius {
            for dx in -radius..=radius {
                if dx * dx + dz * dz <= radius_sq {
                    entity_map.cached_spiral.push((dx, dz));
                }
            }
        }
        entity_map
            .cached_spiral
            .sort_unstable_by_key(|&(dx, dz)| dx * dx + dz * dz);
    }

    let dispatch_candidates_profile =
        crate::cpu_profile::span("stream_chunks_dispatch_candidates");
    if entity_map.all_loaded_at != Some((player_cx, player_cz, radius))
        && streamer.pending.len() + streamer.ready.len() < pending_limit
        && frame_start.elapsed() < stream_budget
    {
        let mut candidates = [(0, 0, f32::INFINITY); streaming_policy::MAX_WORKERS];
        // Finished results still occupy capacity until uploaded. Otherwise a
        // fast CPU can build an unbounded backlog behind the frame-time budget.
        let free_slots = streaming_policy::dispatch_batch(
            worker_count,
            pending_limit - streamer.pending.len() - streamer.ready.len(),
        );
        let best = &mut candidates[..free_slots];
        let mut any_missing = false;
        for &(dx, dz) in &entity_map.cached_spiral {
            let cx = player_cx + dx;
            let cz = player_cz + dz;
            let key = (cx, cz);
            if !world.0.is_chunk_known(key)
                && !streamer.pending.contains(&key)
                && !streamer.ready_set.contains(&key)
            {
                any_missing = true;
                let d2 = (dx * dx + dz * dz) as f32;
                let score = if paused || d2 <= 16.0 || fwd_len <= 1e-4 {
                    d2
                } else {
                    let dot = (dx as f32 * fx + dz as f32 * fz) / d2.sqrt();
                    d2 * (1.25 - 0.50 * dot)
                };
                // Fill holes on screen + border first, so the loading frontier
                // sits just off-screen; out-of-zone chunks generate afterwards
                // (keeps terrain ready ahead without pop-in in view).
                let score = if paused || d2 <= NEAR_REBUILD_RADIUS_SQ as f32 || in_zone((cx, cz)) {
                    score
                } else {
                    score + 4096.0
                };
                if score < best[free_slots - 1].2 {
                    let mut insert_at = free_slots - 1;
                    while insert_at > 0 && score < best[insert_at - 1].2 {
                        best[insert_at] = best[insert_at - 1];
                        insert_at -= 1;
                    }
                    best[insert_at] = (cx, cz, score);
                }
            }
        }
        for &(cx, cz, score) in best.iter() {
            if !score.is_finite() || frame_start.elapsed() >= stream_budget {
                break;
            }
            let key = (cx, cz);
            let cached = if session.connected_server.is_none() {
                streamer.cache.take(key)
            } else {
                None
            };
            let job = ChunkJob::Generate {
                cx,
                cz,
                seed: world.0.seed,
                tile_size: render_assets.tile_size,
                texture_layout: Arc::clone(&render_assets.texture_layout),
                world_id: active_world_id.clone(),
                server_address: session.connected_server.clone(),
                cached,
                generation: streamer.generation,
                mesh_signature: rt_mesh_sig,
                simplified: lod_radius.is_some_and(|r| chunk_distance_sq(key) > r * r),
            };
            if streamer.jobs.send(job).is_ok() {
                streamer.pending.insert(key);
            }
        }
        if !any_missing && streamer.pending.is_empty() && streamer.ready.is_empty() {
            entity_map.all_loaded_at = Some((player_cx, player_cz, radius));
        }
    }
    drop(dispatch_candidates_profile);
    apply_profile.report(
        streamer.ready.len(), streamer.ready_rebuilds.len(), spawn_limit, stream_budget,
    );
}


fn sync_multiplayer_block_edits(
    time: Res<Time>,
    session: Res<GameSession>,
    mut world: ResMut<WorldState>,
    mut mirror: ResMut<MultiplayerBlockMirror>,
    player: Query<&Transform, With<Player>>,
) {
    let _cpu_span = crate::cpu_profile::span("sync_multiplayer_block_edits");
    let Some(address) = session.connected_server.as_ref() else {
        mirror.server_address = None;
        mirror.snapshots.clear();
        mirror.pending_fetches.clear();
        mirror.fetch_sender = None;
        mirror.fetch_results = None;
        return;
    };
    if mirror.server_address.as_ref() != Some(address) {
        mirror.server_address = Some(address.clone());
        mirror.snapshots.clear();
        mirror.pending_fetches.clear();
        let (request_tx, request_rx) = mpsc::channel::<(i32, i32)>();
        let (result_tx, result_rx) = mpsc::channel::<(i32, i32, Result<ChunkData, String>)>();
        let worker_address = address.clone();
        thread::spawn(move || {
            while let Ok((cx, cz)) = request_rx.recv() {
                let result = server::fetch_chunk(&worker_address, cx, cz);
                if result_tx.send((cx, cz, result)).is_err() {
                    break;
                }
            }
        });
        mirror.fetch_sender = Some(request_tx);
        mirror.fetch_results = Some(Mutex::new(result_rx));
        mirror.next_poll_at = 0.0;
        mirror.poll_cursor = 0;
    }

    // Newly streamed chunks become the baseline before a subsequent player edit.
    for (&key, chunk) in &world.0.loaded {
        mirror.snapshots.entry(key).or_insert_with(|| chunk.blocks.clone());
    }

    let dirty: Vec<_> = world.0.dirty_chunks.iter().copied().collect();
    let mut updates = Vec::new();
    for key in dirty {
        let Some(chunk) = world.0.loaded.get(&key) else {
            continue;
        };
        let Some(previous) = mirror.snapshots.get(&key) else {
            continue;
        };
        if previous.len() != chunk.blocks.len() {
            mirror.snapshots.insert(key, chunk.blocks.clone());
            continue;
        }
        for (index, (before, after)) in previous.iter().zip(&chunk.blocks).enumerate() {
            if before == after {
                continue;
            }
            let layer = world::W * world::D;
            let y = index / layer;
            let rem = index % layer;
            let z = rem / world::W;
            let x = rem % world::W;
            updates.push((
                key.0 * world::W as i32 + x as i32,
                y as i32,
                key.1 * world::D as i32 + z as i32,
                after.0,
            ));
        }
        mirror.snapshots.insert(key, chunk.blocks.clone());
    }
    if !updates.is_empty() {
        let address = address.clone();
        thread::spawn(move || {
            if let Err(error) = server::send_block_updates(&address, &updates) {
                eprintln!("multiplayer block sync failed: {error}");
            }
        });
    }

    let mut fetched = Vec::new();
    if let Some(results) = mirror.fetch_results.as_ref() {
        if let Ok(results) = results.lock() {
            fetched.extend(results.try_iter());
        }
    }
    for (cx, cz, result) in fetched {
        let key = (cx, cz);
        mirror.pending_fetches.remove(&key);
        let Ok(remote) = result else {
            continue;
        };
        // Do not overwrite a local edit before its async upload has reached
        // the server; it will be observed on the next poll.
        if world.0.dirty_chunks.contains(&key) {
            continue;
        }
        let changed = if let Some(local) = world.0.loaded.get_mut(&key) {
            if local.blocks != remote.blocks {
                local.blocks = remote.blocks.clone();
                local.sky = remote.sky;
                local.block_light = remote.block_light;
                true
            } else {
                false
            }
        } else {
            false
        };
        if changed {
            world.0.dirty_chunks.insert(key);
            mirror.snapshots.insert(key, remote.blocks);
        }
    }

    let now = f64::from(time.elapsed_secs());
    if now >= mirror.next_poll_at {
        if let Ok(transform) = player.single() {
            let cx = (transform.translation.x / world::W as f32).floor() as i32;
            let cz = (transform.translation.z / world::D as f32).floor() as i32;
            // Rotate over the local 3x3 area so edits from other players become
            // visible without blocking the render thread on network I/O.
            let offset = mirror.poll_cursor % 9;
            mirror.poll_cursor = mirror.poll_cursor.wrapping_add(1);
            let dx = offset as i32 % 3 - 1;
            let dz = offset as i32 / 3 - 1;
            let key = (cx + dx, cz + dz);
            if world.0.loaded.contains_key(&key)
                && !mirror.pending_fetches.contains(&key)
                && mirror
                    .fetch_sender
                    .as_ref()
                    .is_some_and(|sender| sender.send(key).is_ok())
            {
                mirror.pending_fetches.insert(key);
            }
        }
        mirror.next_poll_at = now + 0.2;
    }
}

#[derive(Default, Reflect, GizmoConfigGroup)]
struct ChunkWireframeGizmos;

fn draw_chunk_wireframe(
    keys: Res<ButtonInput<KeyCode>>,
    mut enabled: Local<bool>,
    render_assets: Option<Res<ChunkRenderAssets>>,
    mut materials: ResMut<Assets<shader_pack::VoxelMaterial>>,
    meshes: Res<Assets<Mesh>>,
    player: Query<&GlobalTransform, With<Player>>,
    chunks: Query<
        (&Mesh3d, &GlobalTransform, &ViewVisibility),
        Or<(With<ChunkMesh>, With<ChunkWaterMesh>)>,
    >,
    mut gizmos: Gizmos<ChunkWireframeGizmos>,
) {
    let _cpu_span = crate::cpu_profile::span("draw_chunk_wireframe");
    use bevy::mesh::VertexAttributeValues;

    if keys.just_pressed(KeyCode::F12) {
        *enabled = !*enabled;
        if let Some(assets) = render_assets.as_deref() {
            for handle in [&assets.material, &assets.water_material] {
                if let Some(mut material) = materials.get_mut(handle) {
                    material.extension.settings.freeze_geometry = if *enabled { 1.0 } else { 0.0 };
                }
            }
        }
    }
    if !*enabled {
        return;
    }
    let Ok(camera) = player.single() else {
        return;
    };
    let camera_xz = camera.translation().xz();
    let color = Color::srgb(0.25, 0.92, 0.85);
    for (handle, transform, visibility) in &chunks {
        let center = transform.transform_point(Vec3::new(8.0, 0.0, 8.0));
        if !visibility.get() || center.xz().distance_squared(camera_xz) > 48.0 * 48.0 {
            continue;
        }
        let Some(mesh) = meshes.get(&handle.0) else {
            continue;
        };
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            continue;
        };
        let Some(indices) = mesh.indices() else {
            continue;
        };
        let mut indices = indices.iter();
        while let (Some(a), Some(b), Some(c)) = (indices.next(), indices.next(), indices.next()) {
            let [a, b, c] = [a, b, c]
                .map(|index| transform.transform_point(Vec3::from_array(positions[index])));
            gizmos.line(a, b, color);
            gizmos.line(b, c, color);
            gizmos.line(c, a, color);
        }
    }
}
