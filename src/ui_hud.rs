use bevy::{
    app::{AppExit, MainScheduleOrder},
    asset::RenderAssetUsages,
    diagnostic::{DiagnosticsStore, SystemInfo, SystemInformationDiagnosticsPlugin},
    ecs::{schedule::ScheduleLabel, system::SystemParam},
    image::{CompressedImageFormats, ImageSampler, ImageType},
    input::mouse::{MouseScrollUnit, MouseWheel},
    input::{
        keyboard::{Key, KeyboardInput},
        ButtonState,
    },
    picking::hover::HoverMap,
    prelude::*,
    render::renderer::{RenderAdapterInfo, RenderDevice},
    ui_widgets::Button,
    window::{CursorGrabMode, CursorOptions, PrimaryWindow},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::{
    audio::{AudioState, Cue},
    gpu_telemetry::{GpuMetrics, GpuTelemetry},
    inventory_crafting::{
        all_creative_items, display_name, is_single_stack_item, match_grid, ItemStack,
    },
    modding::ModManager,
    player::Player,
    resource_pack::{HudSpriteAssets, ItemIconAssets, ResourcePack},
    save_load,
    settings::{GameSettings, ShaderEffect, UiLanguage},
    shader_pack::ShaderPackState,
    world::{ChunkMesh, ChunkWaterMesh},
    AppScreen, ChunkEntityMap, ChunkRenderAssets, ChunkStreamer, DayTime, GameSession,
    InventoryState, MainMenuPage, MenuMicroscene, MenuState, MultiplayerBlockMirror,
    PhotoModeState, RuntimeSettings, WorldState,
};

#[inline]
const fn rgb_u8(r: u8, g: u8, b: u8) -> Color {
    Color::srgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
}

#[derive(Resource)]
pub struct CpuThreadTracker {
    system: sysinfo::System,
    poll_elapsed: f32,
    samples_seen: u8,
    usage_percent: Vec<f32>,
    process_cpu_elapsed: f32,
    process_cpu_frames: u32,
    previous_process_cpu_ms: Option<u64>,
    process_cpu_ms_per_frame: Option<f64>,
    process_cpu_sample_id: u64,
    process_warning_reported: bool,
}

impl Default for CpuThreadTracker {
    fn default() -> Self {
        Self {
            system: sysinfo::System::new_with_specifics(
                sysinfo::RefreshKind::nothing()
                    .with_cpu(sysinfo::CpuRefreshKind::nothing().with_cpu_usage()),
            ),
            poll_elapsed: 0.0,
            samples_seen: 0,
            usage_percent: Vec::new(),
            process_cpu_elapsed: 0.0,
            process_cpu_frames: 0,
            previous_process_cpu_ms: None,
            process_cpu_ms_per_frame: None,
            process_cpu_sample_id: 0,
            process_warning_reported: false,
        }
    }
}

impl CpuThreadTracker {
    pub fn cpu_work_ms_per_frame(&self) -> Option<f64> {
        self.process_cpu_ms_per_frame
    }

    pub fn cpu_work_sample_id(&self) -> u64 {
        self.process_cpu_sample_id
    }

    fn reset_process_cpu_sampling(&mut self) {
        self.process_cpu_elapsed = 0.0;
        self.process_cpu_frames = 0;
        self.previous_process_cpu_ms = None;
        self.process_cpu_ms_per_frame = None;
    }

    fn poll_process_cpu_time(&mut self, delta_secs: f32) {
        self.process_cpu_elapsed += delta_secs.max(0.0);
        self.process_cpu_frames = self.process_cpu_frames.saturating_add(1);
        if self.process_cpu_elapsed < 0.5 {
            return;
        }

        let frame_count = self.process_cpu_frames.max(1);
        self.process_cpu_elapsed %= 0.5;
        self.process_cpu_frames = 0;
        let pid = match sysinfo::get_current_pid() {
            Ok(pid) => pid,
            Err(error) => {
                if !self.process_warning_reported {
                    bevy::log::warn!(
                        "Could not read the current process ID for CPU timing: {error}"
                    );
                    self.process_warning_reported = true;
                }
                self.previous_process_cpu_ms = None;
                self.process_cpu_ms_per_frame = None;
                return;
            }
        };
        self.system.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::Some(&[pid]),
            true,
            sysinfo::ProcessRefreshKind::nothing().with_cpu(),
        );
        let Some(process) = self.system.process(pid) else {
            if !self.process_warning_reported {
                bevy::log::warn!("Could not read accumulated CPU time for the game process.");
                self.process_warning_reported = true;
            }
            self.previous_process_cpu_ms = None;
            self.process_cpu_ms_per_frame = None;
            return;
        };
        let accumulated_cpu_ms = process.accumulated_cpu_time();
        if let Some(previous) = self.previous_process_cpu_ms {
            self.process_cpu_ms_per_frame =
                Some(accumulated_cpu_ms.saturating_sub(previous) as f64 / f64::from(frame_count));
            self.process_cpu_sample_id = self.process_cpu_sample_id.wrapping_add(1);
        }
        self.previous_process_cpu_ms = Some(accumulated_cpu_ms);
    }
}

#[inline]
fn tr(lang: UiLanguage, en: &'static str, pl: &'static str) -> &'static str {
    match lang {
        UiLanguage::En => en,
        UiLanguage::Pl => pl,
    }
}

fn format_world_date(epoch: u64) -> String {
    if epoch == 0 {
        return "—".to_string();
    }

    let days = (epoch / 86_400) as i64;
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = month_part + if month_part < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod world_date_tests {
    use super::format_world_date;

    #[test]
    fn formats_epoch_dates_and_marks_missing_values() {
        assert_eq!(format_world_date(0), "—");
        assert_eq!(format_world_date(1_704_067_200), "2024-01-01");
        assert_eq!(format_world_date(951_782_400), "2000-02-29");
    }
}

#[cfg(test)]
mod f3_overlay_tests {
    use super::{frame_window_stats, top_render_scopes, update_f3_overlay, FpsTracker};
    use bevy::diagnostic::{Diagnostic, DiagnosticMeasurement, DiagnosticPath, DiagnosticsStore};
    use bevy::platform::time::Instant;
    use std::{collections::VecDeque, time::Duration};

    #[test]
    fn recent_frame_stats_keep_latest_separate_from_tail() {
        assert_eq!(frame_window_stats(&VecDeque::new()), None);
        let mut frames = VecDeque::from([10.0; 100]);
        frames[0] = 50.0;
        assert_eq!(frame_window_stats(&frames), Some((10.0, 10.4, 10.0, 50.0)));
    }

    #[test]
    fn render_scope_summary_ignores_stale_samples_and_does_not_sum_nested_spans() {
        let now = Instant::now();
        let mut store = DiagnosticsStore::default();
        for (path, value, age) in [
            ("render/frame/elapsed_gpu", 6.0, 0),
            ("render/frame/opaque/elapsed_gpu", 4.0, 0),
            ("render/deactivated/elapsed_gpu", 50.0, 3),
            ("render/frame/elapsed_cpu", 3.0, 0),
        ] {
            let mut diagnostic = Diagnostic::new(DiagnosticPath::new(path));
            diagnostic.add_measurement(DiagnosticMeasurement {
                time: now - Duration::from_secs(age),
                value,
            });
            store.add(diagnostic);
        }
        assert_eq!(
            top_render_scopes(Some(&store), "/elapsed_gpu", 2),
            "frame 6.00 ms | opaque 4.00 ms"
        );
        assert_eq!(top_render_scopes(Some(&store), "/elapsed_cpu", 1), "frame 3.00 ms");
    }

    #[test]
    fn held_performance_overlay_stays_open_after_release() {
        let mut tracker = FpsTracker::default();
        update_f3_overlay(&mut tracker, true, true, false, 0.3);
        assert!(tracker.performance_open);
        assert!(!tracker.debug_open);

        update_f3_overlay(&mut tracker, true, false, true, 0.01);
        update_f3_overlay(&mut tracker, true, false, false, 0.01);
        assert!(tracker.performance_open);
    }

    #[test]
    fn short_tap_toggles_debug_and_dismisses_performance() {
        let mut tracker = FpsTracker::default();
        update_f3_overlay(&mut tracker, true, true, false, 0.05);
        update_f3_overlay(&mut tracker, true, false, true, 0.01);
        assert!(tracker.debug_open);

        update_f3_overlay(&mut tracker, true, true, false, 0.05);
        update_f3_overlay(&mut tracker, true, false, true, 0.01);
        assert!(!tracker.debug_open);

        update_f3_overlay(&mut tracker, true, true, false, 0.3);
        assert!(tracker.performance_open);
        update_f3_overlay(&mut tracker, true, false, true, 0.01);
        update_f3_overlay(&mut tracker, true, true, false, 0.05);
        update_f3_overlay(&mut tracker, true, false, true, 0.01);
        assert!(!tracker.performance_open);
    }
}

pub fn sync_world_cards(
    mut commands: Commands,
    session: Res<GameSession>,
    settings: Res<RuntimeSettings>,
    mut labels: Query<(&WorldCardLabel, &mut Text)>,
    mut cards: Query<(&WorldCardSlot, &mut BackgroundColor, &mut BorderColor)>,
    mut previews: Query<(&WorldCardPreview, &mut ImageNode)>,
    mut rail: Query<
        (
            Entity,
            Option<&Children>,
            &mut ScrollPosition,
            &ComputedNode,
        ),
        With<WorldCardRail>,
    >,
    mut images: ResMut<Assets<Image>>,
    mut thumbnail_cache: Local<HashMap<String, Handle<Image>>>,
    mut failed_thumbnails: Local<HashSet<String>>,
    mut last_world_ids: Local<Option<Vec<String>>>,
    mut last_selected: Local<Option<String>>,
    mut last_viewport: Local<f32>,
) {
    if session.screen != AppScreen::MainMenu || session.menu_page != MainMenuPage::Singleplayer {
        thumbnail_cache.clear();
        failed_thumbnails.clear();
        *last_world_ids = None;
        *last_selected = None;
        *last_viewport = 0.0;
        return;
    }

    let world_ids: Vec<String> = session
        .worlds_cache
        .iter()
        .map(|world| world.id.clone())
        .collect();
    let expected_cards = world_ids.len().max(1);
    let Ok((rail_entity, children, mut position, computed)) = rail.single_mut() else {
        return;
    };
    if children.map_or(0, |children| children.len()) != expected_cards
        || last_world_ids.as_ref() != Some(&world_ids)
    {
        commands.entity(rail_entity).despawn_related::<Children>();
        commands.entity(rail_entity).with_children(|rail| {
            for slot in 0..expected_cards {
                spawn_world_card(rail, slot);
            }
        });
        *last_world_ids = Some(world_ids);
        *last_selected = None;
        *last_viewport = 0.0;
        return;
    }

    let lang = settings.0.ui_language();
    let selected_idx = session
        .selected_world_id
        .as_ref()
        .and_then(|id| {
            session
                .worlds_cache
                .iter()
                .position(|world| &world.id == id)
        })
        .unwrap_or(0);
    let viewport = computed.size().x * computed.inverse_scale_factor();
    if (*last_selected != session.selected_world_id || (viewport - *last_viewport).abs() > 0.5)
        && computed.size().x > 0.0
    {
        let card_left = selected_idx as f32 * 248.0;
        let card_right = card_left + 236.0;
        if card_left < position.0.x {
            position.0.x = card_left;
        } else if card_right > position.0.x + viewport {
            position.0.x = card_right - viewport;
        }
        let max_scroll =
            (computed.content_size().x - computed.size().x) * computed.inverse_scale_factor();
        position.0.x = position.0.x.clamp(0.0, max_scroll.max(0.0));
        *last_selected = session.selected_world_id.clone();
        *last_viewport = viewport;
    }

    for (slot, mut text) in &mut labels {
        let world = session.worlds_cache.get(slot.0);
        let next = if let Some(world) = world {
            let mode = if world.creative {
                tr(lang, "Creative", "Kreatywny")
            } else {
                tr(lang, "Survival", "Przetrwanie")
            };
            format!(
                "{}\nSeed: {}\n{}\n{}: {}\n{}: {}",
                world.name,
                world.seed,
                mode,
                tr(lang, "Created", "Utworzono"),
                format_world_date(world.created_epoch),
                tr(lang, "Last played", "Ostatnio grano"),
                format_world_date(world.last_played_epoch),
            )
        } else if session.worlds_cache.is_empty() {
            tr(
                lang,
                "No worlds yet.\nCreate your first one!",
                "Brak światów.\nStwórz swój pierwszy!",
            )
            .to_string()
        } else {
            String::new()
        };
        set_text_if_changed(&mut text, &next);
    }

    for (slot, mut background, mut border) in &mut cards {
        let selected = session
            .worlds_cache
            .get(slot.0)
            .map(|world| session.selected_world_id.as_deref() == Some(world.id.as_str()))
            == Some(true);
        background.0 = if selected {
            rgb_u8(33, 54, 68)
        } else {
            rgb_u8(22, 29, 39)
        };
        *border = BorderColor::all(if selected {
            rgb_u8(116, 209, 184)
        } else {
            rgb_u8(72, 83, 101)
        });
    }

    let visible_start = (position.0.x / 248.0).floor().max(0.0) as usize;
    let visible_end = ((position.0.x + viewport) / 248.0).ceil() as usize + 1;
    for (slot, mut image_node) in &mut previews {
        if slot.0 < visible_start.saturating_sub(1) || slot.0 > visible_end {
            image_node.image = Handle::default();
            continue;
        }
        let image_handle = session.worlds_cache.get(slot.0).and_then(|world| {
            if let Some(handle) = thumbnail_cache.get(&world.id) {
                return Some(handle.clone());
            }

            let path = crate::save_load::world_dir(&world.id).join("thumbnail.png");
            if !path.is_file() || failed_thumbnails.contains(&world.id) {
                return None;
            }

            let result = fs::read(&path)
                .map_err(|err| err.to_string())
                .and_then(|bytes| {
                    Image::from_buffer(
                        &bytes,
                        ImageType::Extension("png"),
                        CompressedImageFormats::NONE,
                        true,
                        ImageSampler::Default,
                        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
                    )
                    .map_err(|err| err.to_string())
                });
            match result {
                Ok(image) => {
                    let handle = images.add(image);
                    thumbnail_cache.insert(world.id.clone(), handle.clone());
                    Some(handle)
                }
                Err(err) => {
                    eprintln!("Could not load thumbnail for world '{}': {err}", world.name);
                    failed_thumbnails.insert(world.id.clone());
                    None
                }
            }
        });

        if let Some(handle) = image_handle {
            image_node.image = handle;
        } else {
            image_node.image = Handle::default();
        }
    }
}

const PERF_FRAME_HISTORY: usize = 240;
const PERF_CHART_HISTORY: usize = 48;
const VRAM_POLL_SECONDS: f32 = 2.0;

#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct BeforeMeasuredUpdate;

#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct AfterMeasuredUpdate;

#[derive(Resource, Default)]
pub struct UpdateWallTime {
    start: Option<Instant>,
    last_ms: Option<f64>,
}

pub struct PerformanceMonitorPlugin;

impl Plugin for PerformanceMonitorPlugin {
    fn build(&self, app: &mut App) {
        let mut order = app.world_mut().resource_mut::<MainScheduleOrder>();
        order.insert_before(Update, BeforeMeasuredUpdate);
        order.insert_after(Update, AfterMeasuredUpdate);
        app.init_resource::<UpdateWallTime>()
            .add_systems(BeforeMeasuredUpdate, begin_measured_update)
            .add_systems(AfterMeasuredUpdate, finish_measured_update);
    }
}

fn begin_measured_update(
    mut timing: ResMut<UpdateWallTime>,
    tracker: Res<FpsTracker>,
    benchmark: Res<crate::benchmark::BenchmarkState>,
) {
    timing.start = (tracker.performance_open || benchmark.is_active()).then(Instant::now);
}

fn finish_measured_update(mut timing: ResMut<UpdateWallTime>) {
    let start = timing.start.take();
    timing.last_ms = start.map(|start| start.elapsed().as_secs_f64() * 1000.0);
}

#[derive(Resource, Default)]
pub struct FpsTracker {
    pub elapsed: f32,
    pub frames: u32,
    pub displayed_fps: f32,
    rolling_avg_fps: f32,
    rolling_frame_times: VecDeque<f64>,
    rolling_elapsed_secs: f64,
    pub debug_open: bool,
    pub vram_poll_elapsed: f32,
    pub cached_vram_alloc_bytes: Option<u64>,
    pub cached_vram_reserved_bytes: Option<u64>,
    pub f3_hold_elapsed: f32,
    pub performance_open: bool,
    performance_frames_ms: VecDeque<f64>,
    performance_fps_history: VecDeque<f64>,
    performance_cpu_history: VecDeque<f64>,
    performance_gpu_history: VecDeque<f64>,
    performance_chart_elapsed: f32,
    hide_core_usage: bool,
    /// Throttle for the heavy HUD/debug text block (~10 Hz rebuilds).
    pub hud_text_refresh: f32,
}

fn update_f3_overlay(
    tracker: &mut FpsTracker,
    available: bool,
    pressed: bool,
    just_released: bool,
    delta_secs: f32,
) {
    if !available {
        tracker.f3_hold_elapsed = 0.0;
        tracker.debug_open = false;
        tracker.performance_open = false;
        return;
    }

    if pressed {
        tracker.f3_hold_elapsed += delta_secs;
        if tracker.f3_hold_elapsed >= 0.25 && !tracker.performance_open {
            tracker.vram_poll_elapsed = VRAM_POLL_SECONDS;
            tracker.performance_open = true;
            tracker.debug_open = false;
        }
    } else if just_released {
        if tracker.f3_hold_elapsed < 0.25 {
            if tracker.performance_open {
                tracker.performance_open = false;
            } else {
                tracker.debug_open = !tracker.debug_open;
                if tracker.debug_open {
                    tracker.vram_poll_elapsed = VRAM_POLL_SECONDS;
                }
            }
        }
        tracker.f3_hold_elapsed = 0.0;
    } else {
        tracker.f3_hold_elapsed = 0.0;
    }

    if tracker.performance_open {
        tracker.debug_open = false;
    }
}

fn format_bytes_iec(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn sanitize_ascii(input: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_len));
    for ch in input.chars() {
        if ch.is_ascii() && !ch.is_ascii_control() {
            out.push(ch);
        }
    }
    let trimmed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.len() <= max_len {
        trimmed
    } else {
        let mut cut = trimmed[..max_len.saturating_sub(3)].trim_end().to_string();
        cut.push_str("...");
        cut
    }
}

// ---------- Visibility / Layout Marker Components ----------

#[derive(Component)]
pub struct GameplayHud;

#[derive(Component)]
pub struct F3StatsPanel;

#[derive(Component)]
pub struct BenchmarkOverlay;

#[derive(Component)]
pub struct AdvancedStatsOverlay;

#[derive(Component)]
pub struct PhotoModeHud;

#[derive(Component)]
pub struct PhotoModeHudText;

#[derive(Component)]
pub struct SurvivalBarsRoot;

#[derive(Component)]
pub struct HeartPip(pub usize);

#[derive(Component)]
pub struct HungerPip(pub usize);

#[derive(Component)]
pub struct XpBarFill;

#[derive(Component)]
pub struct XpBarImage(pub bool);

#[derive(Component)]
pub struct StaticItemIcon(pub String);

#[derive(Component)]
pub struct MiningBarBg;

#[derive(Component)]
pub struct MiningBarFill;

#[derive(Component)]
pub struct HotbarSlotUi(pub usize);

#[derive(Component)]
pub struct SlotIcon(pub SlotKind);

#[derive(Component)]
pub struct InventoryModal;

#[derive(Component)]
pub struct CreativeCatalogPanel;

#[derive(Component)]
pub struct CompactInventoryCard;
#[derive(Component)]
pub struct InventoryCatalogToggle;
#[derive(Component)]
pub struct InventoryCatalogToggleText;
#[derive(Component)]
pub struct InventoryRecipesToggle;
#[derive(Component)]
pub struct InventoryQuickRecipes;


#[derive(Component)]
pub struct CreativeCatalogScroll;

#[derive(Component)]
pub struct CreativeCatalogBtn(pub usize);

#[derive(Component)]
pub(crate) struct CatalogVirtualCell(usize);

#[derive(Component)]
pub(crate) struct CatalogVirtualIcon(usize);

#[derive(Component)]
pub(crate) struct CatalogVirtualSpacer;

#[derive(Component)]
pub struct CatalogSearchField;

#[derive(Component)]
pub struct CatalogSearchText;

#[derive(Component)]
pub struct CatalogCategoryRow;

#[derive(Component)]
pub struct CatalogCategoryButton(pub CatalogCategory);

#[derive(Component)]
pub struct CatalogHeader;

#[derive(Component)]
pub struct CatalogHint;

#[derive(Component)]
pub struct SurvivalCraftingRow;

#[derive(Component)]
pub struct PlayerInventoryPreview;

#[derive(Component)]
pub struct SurvivalEquipmentPanel;

#[derive(Component)]
pub struct EquipmentSlotBtn(pub usize);

#[derive(Component)]
pub struct ExtraEquipmentToggle;

#[derive(Component)]
pub struct ExtraEquipmentToggleText;

#[derive(Component)]
pub struct ExtraEquipmentRow;

#[derive(Component)]
pub struct InventoryTabButton(pub InventoryTab);

#[derive(Component)]
pub struct InventoryTabStatus;

#[derive(Component)]
pub struct InventorySlotBtn(pub usize);

#[derive(Component)]
pub struct CraftGridBtn(pub usize);

#[derive(Component)]
pub struct CraftOutputBtn;

#[derive(Component)]
pub struct QuickCraftBtn(pub usize);

#[derive(Component)]
pub struct PauseModal;

#[derive(Component)]
pub struct OptionsModal;

#[derive(Component)]
pub struct OptionsPage(SettingsTab);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Shaders,
    RtFx,
    Clouds,
    Shafts,
    Water,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RtCloudOption {
    Enabled,
    BaseHeight,
    TopHeight,
    Density,
    WindSpeed,
    ShadowStrength,
    Steps,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RtFxOption {
    Tonemapper,
    Bloom,
    BloomStrength,
    DepthOfField,
    FocusDistance,
    ColorGrade,
}

#[derive(Component)]
pub struct LoadingModal;

#[derive(Component)]
pub struct LoadingBarFill;

#[derive(Component)]
pub struct MainMenuModal;

#[derive(Component)]
pub struct MainMenuTitlePage;

#[derive(Component)]
pub struct MainMenuSingleplayerPage;

#[derive(Component)]
pub struct MainMenuCreatePage;

#[derive(Component)]
pub struct MainMenuNoticePage;

#[derive(Component)]
pub struct MainMenuModsPage;

#[derive(Component)]
pub struct MainMenuBenchmarkPage;

#[derive(Component, Clone, Copy)]
pub struct WorldCardSlot(pub usize);

#[derive(Component)]
pub struct WorldCardRail;

#[derive(Component, Clone, Copy)]
pub struct WorldCardLabel(pub usize);

#[derive(Component, Clone, Copy)]
pub struct WorldCardPreview(pub usize);

#[derive(EntityEvent, Debug)]
#[entity_event(propagate, auto_propagate)]
pub struct WorldCardScroll {
    pub entity: Entity,
    pub delta: Vec2,
}

#[derive(Component)]
pub struct TitleLayoutGroup;

#[derive(Component)]
pub struct TitleSplashNode;

#[derive(Component)]
pub struct StoneButton;

#[derive(Clone, Copy)]
pub enum StonePartRole {
    Body,
    Highlight,
    Shadow,
    TextMain,
    TextShadow,
}

#[derive(Component)]
pub struct StonePart {
    pub owner: Entity,
    pub role: StonePartRole,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    Hotbar(usize),
    Inventory(usize),
    Equipment(usize),
    CraftGrid(usize),
    CraftOutput,
}

// ---------- Dynamic Text Tagging (single zero-conflict Text query) ----------

#[derive(Component, Clone, Copy)]
pub enum DynamicText {
    HudInfo,
    /// Pasek własności wioski/struktury pod HUD-em (górny element ekranu).
    VillageInfo,
    HotbarLabel,
    XpLevel,
    HeldItem,
    CreativeHover,
    SlotCount(SlotKind),
    QuickCraftLabel(usize),
    InventoryTabLabel(InventoryTab),
    CatalogCategoryLabel(CatalogCategory),
    LoadingPhase,
    UpscalingFooter,
    SingleplayerStatus,
    CreateWorldName,
    CreateWorldSeed,
    CreateWorldMode,
    NoticeTitle,
    NoticeBody,
    ServerAddress,
    ServerWorldName,
    MultiplayerStatus,
    ModsPageList,
    BenchmarkStatus,
    AdvancedStats,
    OptionsRestartNotice,
    GraphicsChunkStatus,
    GraphicsSolariMode,
    OptionValue(OptionId),
    OptionImpact(OptionId),
    TranslatedLabel(LabelKey),
    StoneLabel { key: StoneTextKey, shadow: bool },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LabelKey {
    SingleplayerTitle,
    CreateWorldTitle,
    OptionsTitle,
    OptionsGraphicsHeader,
    OptionsPacksHeader,
    OptionsAudioHeader,
    PauseTitle,
    ModsTitle,
    InventoryCraftingHeader,
    CreativeHeader,
    CreativeHint,
    DebugSeedHint,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StoneTextKey {
    Singleplayer,
    Multiplayer,
    Mods,
    Options,
    LanguageTitle,
    ExitGame,
    GenerateWorld,
    LoadWorld,
    DeleteWorld,
    Back,
    CreateAndPlay,
    HostServer,
    JoinServer,
    Cancel,
    ApplyChanges,
    GeneralOptions,
    ShaderOptions,
    RtFxOptions,
    CloudOptions,
    ShaftOptions,
    WaterOptions,
    BackToGame,
    SaveWorld,
    SaveAndQuit,
    ReloadMods,
    OpenModsFolder,
    StartBenchmark,
}

// ---------- Interactive Action Enums ----------

#[derive(Component, Clone, Copy)]
pub enum MainMenuBtn {
    OpenSingleplayer,
    OpenCreateWorld,
    OpenMultiplayer,
    OpenBenchmark,
    StartBenchmark,
    HostServer,
    JoinServer,
    EditServerAddress,
    EditServerWorld,

    OpenMods,
    OpenOptions,
    ToggleLanguage,
    BackToTitle,
    BackToSingleplayer,
    EditName,
    EditSeed,
    RandomSeed,
    ToggleMode,
    CreateAndPlay,
    PrevWorld,
    NextWorld,
    PlaySelected,
    DeleteSelected,
    ReloadMods,
    OpenModsFolder,
    Quit,
}

#[derive(Component, Clone, Copy)]
pub enum PauseBtn {
    BackToGame,
    PhotoMode,
    OpenOptions,
    SaveWorld,
    SaveAndQuitToTitle,
    Quit,
}

#[derive(Component, Clone, Copy)]
pub enum OptionAction {
    Cycle(OptionId),
    ShowSettingsTab(SettingsTab),
    Apply,
    Cancel,
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum OptionId {
    GraphicsApi,
    RenderEngine,
    TerrainLighting,
    PostProcessPreset,
    ShadowBudget,
    Fsr,
    FsrVersion,
    AntiLag,
    MotionBlur,
    Resolution,
    DisplayMode,
    FrameLimit,
    Shadows,
    Bloom,
    AmbientLight,
    ShaderProfile,
    PbrFormat,
    ResourcePack,
    ShaderPack,
    ShaderEffect(ShaderEffect),
    RtCloud(RtCloudOption),
    RtFx(RtFxOption),
    SunshaftsSamples,
    SunshaftsBlur,
    ClassicClouds,
    CloudVoronoi,
    CloudPerlin,
    CloudDensity,
    CloudThreshold,
    RainDensity,
    StormDarkening,
    CausticsThreshold,
    CausticsBrightness,
    CausticsSpeed,
    RenderDistance,
    Fov,
    GameMode,
    Language,
    DaySpeed,
    Gamma,
    Sound,
    MasterVolume,
    MusicEnabled,
    MusicVolume,
    SfxVolume,
    AmbientVolume,
    MusicAlbum,
    NextTrack,
    ChunkThreads,
    DeferChunkUpdates,
    SolariPrimary,
    SolariSecondary,
    SolariBounces,
    SolariRestir,
    SolariWorldCache,
    SolariGiDistance,
    SolariRtShadows,
    SolariRtReflections,
    SolariColoredGlass,
    SolariDenoiser,
    SolariPreset,
    ChunkUpdateLimit,
    ObjectShadowDistance,
    ObjectLodDistance,
}

/// Keep visual disabling, tooltip reasons and click handling in sync.
pub(crate) fn option_disabled_reason(id: OptionId, s: &GameSettings) -> Option<&'static str> {
    use crate::settings::RenderEngineMode;
    use OptionId::*;
    let lang = s.ui_language();
    let mode = s.render_engine_mode();
    let compatibility = mode == RenderEngineMode::UltraPerformance;
    if s.classic_clouds && matches!(id, RtCloud(_) | CloudVoronoi | CloudPerlin | CloudDensity | CloudThreshold
        | ShaderEffect(crate::settings::ShaderEffect::Clouds | crate::settings::ShaderEffect::CloudHaze)) {
        return Some(tr(lang, "Only used by volumetric clouds.", "Dotyczy tylko chmur wolumetrycznych."));
    }
    if id == Resolution && s.fullscreen {
        return Some(tr(lang,
            "Borderless fullscreen uses the primary display resolution.",
            "Pełny ekran bez ramek używa rozdzielczości głównego monitora."));
    }
    if compatibility && matches!(id, Fsr | FsrVersion | Shadows | Bloom | MotionBlur
        | ShaderPack | ShaderProfile | PbrFormat | TerrainLighting | PostProcessPreset
        | ShadowBudget | ShaderEffect(_) | CloudVoronoi | CloudPerlin | CloudDensity
        | CloudThreshold | SunshaftsSamples | SunshaftsBlur | CausticsThreshold
        | CausticsBrightness | CausticsSpeed) {
        return Some(tr(lang, "Unavailable in Compatibility Mode.", "Niedostępne w trybie kompatybilności."));
    }
    if mode.uses_raytracing() && matches!(id,
        ShaderEffect(_) | CloudVoronoi | CloudPerlin | CloudDensity | CloudThreshold) {
        return Some(tr(lang,
            "Raster shader option disabled in Solari RT; RT-specific controls will live here.",
            "Opcja shadera rasterowego wyłączona w Solari RT; tutaj znajdą się ustawienia RT."));
    }
    if matches!(id, RtCloud(_)) && (!mode.uses_raytracing() || !crate::render_engine::rt_hardware_supported()) {
        return Some(tr(lang, "Requires Solari RT on a supported GPU.", "Wymaga Solari RT na obsługiwanej karcie graficznej."));
    }
    if matches!(id, RtFx(_)) && (!mode.uses_raytracing() || !crate::render_engine::rt_hardware_supported()) {
        return Some(tr(lang, "Requires Solari RT on a supported GPU.", "Wymaga Solari RT na obsługiwanej karcie graficznej."));
    }
    if mode.uses_raytracing() && matches!(id, Shadows | Bloom | MotionBlur
        | ShaderPack | ShaderProfile | TerrainLighting | PostProcessPreset | ShadowBudget
        | SunshaftsSamples | SunshaftsBlur | CausticsThreshold | CausticsBrightness
        | CausticsSpeed) {
        return Some(tr(lang, "Unavailable in RT mode (raster shaders are disabled).",
            "Niedostępne w trybie RT (shadery rasterowe są wyłączone)."));
    }
    if id == RenderEngine && crate::render_engine::compatibility_backend() {
        return Some(tr(lang, "OpenGL uses Compatibility Mode. Change the graphics API and restart to switch modes.",
            "OpenGL działa w trybie kompatybilności. Zmień API i uruchom grę ponownie, aby zmienić tryb."));
    }
    if id == AntiLag && !crate::render_engine::anti_lag_supported() {
        return Some(tr(
            lang,
            "Requires Vulkan with VK_AMD_anti_lag support.",
            "Wymaga Vulkana z obsługą VK_AMD_anti_lag.",
        ));
    }
    if id == PostProcessPreset && crate::render_engine::fsr_active_for(s) {
        return Some(tr(lang,
            "Disabled while FSR is active (FSR handles upscaling/AA).",
            "Wyłączone, gdy aktywny jest FSR (FSR przejmuje skalowanie/wygładzanie)."));
    }
    if id == MotionBlur && s.post_process_preset == crate::settings::PostProcessPreset::Minimal {
        return Some(tr(
            lang,
            "The Minimal post-processing preset disables motion blur.",
            "Preset postprocessingu Minimal wyłącza rozmycie ruchu.",
        ));
    }
    if matches!(id, SolariPrimary | SolariSecondary | SolariBounces | SolariRestir | SolariWorldCache | SolariGiDistance | SolariRtShadows | SolariRtReflections | SolariColoredGlass | SolariDenoiser | SolariPreset)
        && (!mode.uses_solari_gi() || !crate::render_engine::rt_hardware_supported()) {
        return Some(tr(lang, "Requires an active Solari RT/PT mode and a supported GPU.", "Wymaga aktywnego Solari RT/PT i zgodnej karty graficznej."));
    }
    if !s.shaders_enabled && matches!(id, ShaderEffect(_) | CloudVoronoi | CloudPerlin
        | CloudDensity | CloudThreshold | SunshaftsSamples | SunshaftsBlur
        | CausticsThreshold | CausticsBrightness | CausticsSpeed | PbrFormat) {
        return Some(tr(lang, "Enable shaders in Shaders and Post FX.", "Włącz shadery w panelu Shadery i Post FX."));
    }
    if id == TerrainLighting && mode.uses_solari_gi() {
        return Some(tr(lang, "Solari uses PBR terrain.", "Solari używa terenu PBR."));
    }
    if matches!(id, ShaderEffect(crate::settings::ShaderEffect::Pbr
        | crate::settings::ShaderEffect::NormalMaps
        | crate::settings::ShaderEffect::AmbientOcclusion
        | crate::settings::ShaderEffect::IceNormals))
        && crate::render_engine::lightweight_terrain_for(s) {
        return Some(tr(lang, "Requires PBR terrain.", "Wymaga terenu PBR."));
    }
    if id == ShaderEffect(crate::settings::ShaderEffect::IceNormals)
        && (mode.uses_solari_gi() || crate::shader_pack::ShaderProfile::from_str(&s.shader_profile) == crate::shader_pack::ShaderProfile::Low) {
        return Some(tr(lang, "Requires Raster with shader quality Medium or higher.",
            "Wymaga trybu Raster i jakości shaderów Medium lub wyższej."));
    }
    if id == PbrFormat && (!s.shader_effect(crate::settings::ShaderEffect::Pbr)
        || crate::render_engine::lightweight_terrain_for(s)) {
        return Some(tr(lang, "Enable PBR materials on PBR terrain first.", "Najpierw włącz materiały PBR na terenie PBR."));
    }
    if matches!(id, CausticsThreshold | CausticsBrightness | CausticsSpeed)
        && !s.shader_effect(crate::settings::ShaderEffect::Caustics) {
        return Some(tr(lang, "Enable caustics first.", "Najpierw włącz kaustykę."));
    }
    if matches!(id, CloudVoronoi | CloudPerlin | CloudDensity | CloudThreshold)
        && !s.shader_effect(crate::settings::ShaderEffect::Clouds) {
        return Some(tr(lang, "Enable volumetric clouds first.", "Najpierw włącz chmury wolumetryczne."));
    }
    if id == ShadowBudget && (!s.shadows_enabled || mode.uses_solari_gi()) {
        return Some(tr(lang, "Requires enabled raster sun shadows.", "Wymaga włączonych rastrowych cieni słońca."));
    }
    None
}

#[derive(Resource, Default)]
pub struct CreativeHoverState {
    pub hovered_item: Option<&'static str>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum CatalogCategory {
    #[default]
    All,
    Blocks,
    Tools,
    Weapons,
    Armor,
    Food,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum InventoryTab {
    #[default]
    Quests,
    Party,
    Achievements,
}

#[derive(Resource, Default)]
pub struct InventoryUiState {
    pub search: String,
    pub search_focused: bool,
    pub category: CatalogCategory,
    pub selected_tab: InventoryTab,
    pub extra_equipment_open: bool,
    pub catalog_collapsed: bool,
    pub quick_recipes_open: bool,
}

#[derive(Resource, Default)]
pub struct CatalogFilterCache {
    search: String,
    category: Option<CatalogCategory>,
    creative: Option<bool>,
    visible_items: Vec<usize>,
    last_first_row: Option<usize>,
    last_columns: usize,
}

// ---------- Setup UI ----------

pub fn setup_ui(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    hud_sprites: Res<HudSpriteAssets>,
) {
    commands.init_resource::<CreativeHoverState>();
    commands.init_resource::<InventoryUiState>();
    commands.init_resource::<CatalogFilterCache>();
    let splash_lines = [
        "Also try Minecraft",
        "Forgive me, Microsoft",
        "Built for science",
        "Blocks were involved",
        "Probably not a bug",
    ];
    use std::hash::{BuildHasher, Hash, Hasher};
    let splash_random = std::collections::hash_map::RandomState::new();
    let mut splash_hasher = splash_random.build_hasher();
    std::time::SystemTime::now().hash(&mut splash_hasher);
    std::process::id().hash(&mut splash_hasher);
    let splash_index = (splash_hasher.finish() as usize) % splash_lines.len();
    let splash_text = splash_lines[splash_index];

    // 1. Top-left HUD info bar
    commands.spawn((
        GameplayHud,
        F3StatsPanel,
        DynamicText::HudInfo,
        Text::new(""),
        TextFont {
            font_size: FontSize::Px(15.0),
            ..default()
        },
        TextColor(Color::WHITE),
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(12.0),
            top: Val::Px(12.0),
            padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.72)),
    ));

    // 1b. Własność wioski/struktury — pod paskiem HUD u góry ekranu.
    commands.spawn((
        GameplayHud,
        DynamicText::VillageInfo,
        Text::new(""),
        TextFont {
            font_size: FontSize::Px(13.0),
            ..default()
        },
        TextColor(Color::srgb(0.95, 0.9, 0.72)),
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(12.0),
            top: Val::Px(44.0),
            padding: UiRect::axes(Val::Px(10.0), Val::Px(5.0)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.72)),
    ));

    commands
        .spawn((
            BenchmarkOverlay,
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(12.0),
                top: Val::Px(12.0),
                padding: UiRect::all(Val::Px(10.0)),
                width: Val::Px(360.0),
                max_width: Val::Percent(32.0),
                ..default()
            },
            GlobalZIndex(10),
            Visibility::Hidden,
            BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.82)),
        ))
        .with_children(|panel| {
            panel.spawn((
                DynamicText::BenchmarkStatus,
                Text::new("Preparing benchmark..."),
                TextFont {
                    font_size: FontSize::Px(14.0),
                    ..default()
                },
                TextColor(Color::srgb(0.98, 0.84, 0.28)),
            ));
        });

    commands
        .spawn((
            AdvancedStatsOverlay,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(12.0),
                top: Val::Px(12.0),
                width: Val::Px(620.0),
                max_width: Val::Percent(90.0),
                max_height: Val::Percent(92.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                padding: UiRect::all(Val::Px(14.0)),
                border: UiRect::all(Val::Px(1.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.012, 0.022, 0.035, 0.96)),
            BorderColor::all(Color::srgb(0.12, 0.62, 0.78)),
            GlobalZIndex(10),
            Visibility::Hidden,
        ))
        .with_children(|panel| {
            panel.spawn((
                Text::new("PALMBEACH  /  PERFORMANCE MONITOR"),
                TextFont {
                    font_size: FontSize::Px(13.0),
                    ..default()
                },
                TextColor(Color::srgb(0.32, 0.84, 0.96)),
            ));
            panel.spawn((
                DynamicText::AdvancedStats,
                Text::new("Collecting performance data..."),
                TextFont {
                    font_size: FontSize::Px(13.0),
                    ..default()
                },
                TextColor(Color::srgb(0.88, 0.93, 0.97)),
            ));
        });

    commands
        .spawn((
            PhotoModeHud,
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(14.0),
                top: Val::Px(14.0),
                max_width: Val::Px(340.0),
                padding: UiRect::all(Val::Px(12.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.82)),
        ))
        .with_children(|panel| {
            panel.spawn((
                PhotoModeHudText,
                Text::new("PhotoMode"),
                TextFont {
                    font_size: FontSize::Px(14.0),
                    ..default()
                },
                TextColor(Color::WHITE),
            ));
        });

    // 2. Center Crosshair
    commands
        .spawn((
            GameplayHud,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(50.0),
                top: Val::Percent(50.0),
                width: Val::Px(18.0),
                height: Val::Px(18.0),
                margin: UiRect {
                    left: Val::Px(-9.0),
                    top: Val::Px(-9.0),
                    ..default()
                },
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
        ))
        .with_children(|parent| {
            parent.spawn((
                Text::new("+"),
                TextFont {
                    font_size: FontSize::Px(22.0),
                    ..default()
                },
                TextColor(Color::srgba(1.0, 1.0, 1.0, 0.85)),
            ));
        });

    // 3. Mining progress bar below crosshair
    commands
        .spawn((
            MiningBarBg,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(50.0),
                top: Val::Percent(50.0),
                width: Val::Px(64.0),
                height: Val::Px(6.0),
                margin: UiRect {
                    left: Val::Px(-32.0),
                    top: Val::Px(18.0),
                    ..default()
                },
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.7)),
        ))
        .with_children(|parent| {
            parent.spawn((
                MiningBarFill,
                Node {
                    width: Val::Percent(0.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.35, 0.9, 0.4)),
            ));
        });

    // 4. Bottom HUD: Selected Item Label + Hearts/Hunger (textured) + XP Bar (textured) + Hotbar
    commands
        .spawn((
            GameplayHud,
            Node {
                position_type: PositionType::Absolute,
                bottom: Val::Px(14.0),
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(5.0),
                ..default()
            },
        ))
        .with_children(|root| {
            root.spawn((
                DynamicText::HotbarLabel,
                Text::new(""),
                TextFont {
                    font_size: FontSize::Px(16.0),
                    ..default()
                },
                TextColor(Color::srgb(1.0, 0.97, 0.82)),
                Node {
                    padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.65)),
            ));

            // Hearts & Hunger row (textured ImageNodes)
            root.spawn((
                SurvivalBarsRoot,
                Node {
                    width: Val::Px(476.0),
                    flex_direction: FlexDirection::Row,
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    ..default()
                },
            ))
            .with_children(|bars| {
                bars.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(2.0),
                    ..default()
                })
                .with_children(|h| {
                    for i in 0..10 {
                        h.spawn((
                            HeartPip(i),
                            ImageNode::new(hud_sprites.heart_full.clone()),
                            Node {
                                width: Val::Px(18.0),
                                height: Val::Px(18.0),
                                ..default()
                            },
                        ));
                    }
                });

                bars.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(2.0),
                    ..default()
                })
                .with_children(|f| {
                    for i in 0..10 {
                        f.spawn((
                            HungerPip(i),
                            ImageNode::new(hud_sprites.food_full.clone()),
                            Node {
                                width: Val::Px(18.0),
                                height: Val::Px(18.0),
                                ..default()
                            },
                        ));
                    }
                });
            });

            // Experience (XP) Bar with centered level number above the bar
            root.spawn(Node {
                width: Val::Px(476.0),
                height: Val::Px(16.0),
                position_type: PositionType::Relative,
                align_items: AlignItems::FlexEnd,
                justify_content: JustifyContent::Center,
                ..default()
            })
            .with_children(|xp_wrap| {
                // Background track
                xp_wrap
                    .spawn((
                        XpBarImage(false),
                        ImageNode::new(hud_sprites.xp_bg.clone()),
                        Node {
                            width: Val::Px(476.0),
                            height: Val::Px(10.0),
                            position_type: PositionType::Relative,
                            overflow: Overflow::clip(),
                            ..default()
                        },
                    ))
                    .with_children(|bg| {
                        // Clipped progress bar so texture tiles cleanly without horizontal squashing
                        bg.spawn((
                            XpBarFill,
                            Node {
                                width: Val::Percent(0.0),
                                height: Val::Px(10.0),
                                overflow: Overflow::clip(),
                                ..default()
                            },
                        ))
                        .with_children(|clip| {
                            clip.spawn((
                                XpBarImage(true),
                                ImageNode::new(hud_sprites.xp_fill.clone()),
                                Node {
                                    width: Val::Px(476.0),
                                    height: Val::Px(10.0),
                                    flex_shrink: 0.0,
                                    ..default()
                                },
                            ));
                        });
                    });

                xp_wrap.spawn((
                    DynamicText::XpLevel,
                    Text::new(""),
                    TextFont {
                        font_size: FontSize::Px(15.0),
                        ..default()
                    },
                    TextColor(rgb_u8(128, 255, 32)),
                    Node {
                        position_type: PositionType::Absolute,
                        top: Val::Px(-6.0),
                        ..default()
                    },
                ));
            });

            // Hotbar (9 slots)
            root.spawn((
                Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(4.0),
                    padding: UiRect::all(Val::Px(5.0)),
                    border: UiRect::all(Val::Px(2.0)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.08, 0.1, 0.14, 0.85)),
                BorderColor::all(Color::srgb(0.32, 0.36, 0.44)),
            ))
            .with_children(|bar| {
                for i in 0..9 {
                    spawn_slot_visual(bar, SlotKind::Hotbar(i), Some(i + 1), false, true);
                }
            });
        });

    setup_menu_overlays(&mut commands, &asset_server, splash_text);
}

#[derive(Default)]
pub(super) struct InventoryScroll {
    card: Vec2,
    catalog: Vec2,
}

pub fn sync_inventory_overlay(
    mut commands: Commands,
    inventory: Res<InventoryState>,
    icons: Res<ItemIconAssets>,
    windows: Query<&Window, With<PrimaryWindow>>,
    ui_scale: Res<UiScale>,
    overlay: Query<Entity, With<InventoryModal>>,
    card: Query<&ScrollPosition, With<CompactInventoryCard>>,
    catalog: Query<&ScrollPosition, With<CreativeCatalogScroll>>,
    mut saved_scroll: Local<InventoryScroll>,
    mut filter_cache: ResMut<CatalogFilterCache>,
) {
    match (inventory.open, overlay.single()) {
        (true, Err(_)) => {
            filter_cache.last_first_row = None;
            spawn_inventory_overlay(
                &mut commands,
                &inventory,
                &icons,
                windows.single().ok(),
                &ui_scale,
                &saved_scroll,
            );
        }
        (false, Ok(entity)) => {
            if let Ok(position) = card.single() {
                saved_scroll.card = position.0;
            }
            if let Ok(position) = catalog.single() {
                saved_scroll.catalog = position.0;
            }
            commands.entity(entity).despawn();
        }
        _ => {}
    }
}

fn spawn_inventory_overlay(
    commands: &mut Commands,
    inv: &InventoryState,
    icons: &ItemIconAssets,
    window: Option<&Window>,
    ui_scale: &UiScale,
    scroll: &InventoryScroll,
) {
    let (logical_width, logical_height) = window
        .map(|window| {
            let factor = ui_scale.0.max(0.01);
            (window.width() / factor, window.height() / factor)
        })
        .unwrap_or((1280.0, 720.0));
    let dock_width = crate::inventory_layout::inventory_layout(
        logical_width,
        logical_height,
    )
    .dock_width;
    let catalog_columns = (((dock_width - 28.0 + 3.0) / 43.0).floor() as usize).max(1);
    let catalog_pool_rows = (((logical_height - 170.0).max(0.0) / 43.0).ceil() as usize + 4)
        .max(6)
        .min(all_creative_items().len().div_ceil(catalog_columns));
    let catalog_pool_size = catalog_pool_rows * catalog_columns;
    commands
        .spawn((
            InventoryModal,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.58)),
        ))
        .with_children(|overlay| {
            overlay
                .spawn(Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(18.0),
                    top: Val::Px(16.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(6.0),
                    ..default()
                })
                .with_children(|tabs| {
                    tabs.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        column_gap: Val::Px(6.0),
                        ..default()
                    })
                    .with_children(|row| {
                        for (tab, label) in [
                            (InventoryTab::Quests, "Quests"),
                            (InventoryTab::Party, "Party"),
                            (InventoryTab::Achievements, "Achievements"),
                        ] {
                            row.spawn((
                                interactive_button(),
                                InventoryTabButton(tab),
                                Node {
                                    min_width: Val::Px(84.0),
                                    height: Val::Px(32.0),
                                    padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                                    justify_content: JustifyContent::Center,
                                    align_items: AlignItems::Center,
                                    border: UiRect::all(Val::Px(1.0)),
                                    ..default()
                                },
                                BackgroundColor(Color::srgba(0.10, 0.13, 0.18, 0.94)),
                                BorderColor::all(Color::srgb(0.45, 0.52, 0.62)),
                            ))
                            .with_children(|button| {
                                button.spawn((
                                    Text::new(label),
                                    DynamicText::InventoryTabLabel(tab),
                                    TextFont {
                                        font_size: FontSize::Px(13.0),
                                        ..default()
                                    },
                                    TextColor(Color::WHITE),
                                ));
                            });
                        }
                    });
                    tabs.spawn((
                        InventoryTabStatus,
                        Text::new("Quests are not configured yet."),
                        TextFont {
                            font_size: FontSize::Px(12.0),
                            ..default()
                        },
                        TextColor(Color::srgba(0.88, 0.91, 0.96, 0.78)),
                    ));
                });

            overlay
                .spawn((Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    ..default()
                }, Pickable::IGNORE))
                .with_children(|both| {
                    // The item catalog is a sibling of this centered workspace.
                    both.spawn((Pickable::IGNORE, Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(0.0), right: Val::Px(0.0),
                        top: Val::Px(64.0), bottom: Val::Px(64.0),
                        justify_content: JustifyContent::Center,
                        align_items: AlignItems::Center,
                        ..default()
                    })).with_children(|workspace| {
                    workspace.spawn((
                        CompactInventoryCard,
                        ScrollPosition(scroll.card),
                        Node {
                            width: Val::Px(492.0),
                            max_height: Val::Vh(82.0),
                            flex_shrink: 0.0,
                            flex_direction: FlexDirection::Column,
                            padding: UiRect::all(Val::Px(12.0)),
                            row_gap: Val::Px(8.0),
                            border: UiRect::all(Val::Px(3.0)),
                            overflow: Overflow::scroll_y(),
                            ..default()
                        },
                        BackgroundColor(rgb_u8(198, 198, 198)),
                        BorderColor {
                            top: rgb_u8(245, 245, 245),
                            left: rgb_u8(245, 245, 245),
                            right: rgb_u8(85, 85, 85),
                            bottom: rgb_u8(85, 85, 85),
                        },
                    ))
                    .with_children(|panel| {
                        panel
                            .spawn(Node {
                                flex_direction: FlexDirection::Row,
                                justify_content: JustifyContent::SpaceBetween,
                                align_items: AlignItems::Center,
                                ..default()
                            })
                            .with_children(|hdr| {
                                hdr.spawn((
                                    DynamicText::TranslatedLabel(LabelKey::InventoryCraftingHeader),
                                    Text::new("Crafting & Inventory"),
                                    TextFont {
                                        font_size: FontSize::Px(16.0),
                                        ..default()
                                    },
                                    TextColor(rgb_u8(56, 56, 56)),
                                ));
                                hdr.spawn((
                                    interactive_button(), InventoryRecipesToggle,
                                    Node {
                                        padding: UiRect::axes(Val::Px(8.0), Val::Px(5.0)),
                                        border: UiRect::all(Val::Px(1.0)),
                                        flex_shrink: 0.0,
                                        ..default()
                                    },
                                    BackgroundColor(rgb_u8(110, 125, 92)),
                                    BorderColor::all(rgb_u8(65, 65, 65)),
                                )).with_child((Text::new("Recipes / Receptury"),
                                    TextFont { font_size: FontSize::Px(12.0), ..default() },
                                    TextColor(Color::WHITE)));

                            });

                        // Compact top row: avatar/equipment left, crafting right.
                        panel.spawn(Node {
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(10.0),
                            flex_shrink: 0.0,
                            ..default()
                        }).with_children(|top_row| {

                        top_row
                            .spawn(Node {
                                width: Val::Px(226.0),
                                min_height: Val::Px(126.0),
                                flex_direction: FlexDirection::Row,
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                column_gap: Val::Px(10.0),
                                padding: UiRect::all(Val::Px(2.0)),
                                ..default()
                            })
                            .insert(SurvivalEquipmentPanel)
                            .with_children(|preview_row| {
                                preview_row
                                    .spawn((
                                        PlayerInventoryPreview,
                                        Node {
                                            width: Val::Px(86.0),
                                            height: Val::Px(116.0),
                                            position_type: PositionType::Relative,
                                            border: UiRect::all(Val::Px(2.0)),
                                            ..default()
                                        },
                                        BackgroundColor(rgb_u8(91, 91, 91)),
                                        BorderColor::all(rgb_u8(65, 65, 65)),
                                    ))
                                    .with_children(|model| {
                                        for (left, top, width, height, color) in [
                                            (31.0, 10.0, 22.0, 22.0, rgb_u8(205, 166, 125)),
                                            (26.0, 34.0, 32.0, 39.0, rgb_u8(45, 122, 147)),
                                            (16.0, 37.0, 9.0, 35.0, rgb_u8(45, 122, 147)),
                                            (59.0, 37.0, 9.0, 35.0, rgb_u8(45, 122, 147)),
                                            (27.0, 74.0, 12.0, 31.0, rgb_u8(55, 66, 104)),
                                            (45.0, 74.0, 12.0, 31.0, rgb_u8(55, 66, 104)),
                                        ] {
                                            model.spawn((
                                                Node {
                                                    position_type: PositionType::Absolute,
                                                    left: Val::Px(left),
                                                    top: Val::Px(top),
                                                    width: Val::Px(width),
                                                    height: Val::Px(height),
                                                    ..default()
                                                },
                                                BackgroundColor(color),
                                            ));
                                        }
                                    });

                                preview_row
                                    .spawn(Node {
                                        flex_direction: FlexDirection::Column,
                                        row_gap: Val::Px(4.0),
                                        align_items: AlignItems::Center,
                                        ..default()
                                    })
                                    .with_children(|equipment| {
                                        for row_start in [0, 2] {
                                            equipment
                                                .spawn(Node {
                                                    flex_direction: FlexDirection::Row,
                                                    column_gap: Val::Px(5.0),
                                                    ..default()
                                                })
                                                .with_children(|row| {
                                                    for index in row_start..row_start + 2 {
                                                        spawn_equipment_slot(
                                                            row,
                                                            index,
                                                            ["Head", "Chest", "Legs", "Feet"]
                                                                [index],
                                                        );
                                                    }
                                                });
                                        }
                                        equipment
                                            .spawn((
                                                interactive_button(),
                                                ExtraEquipmentToggle,
                                                Node {
                                                    width: Val::Px(116.0),
                                                    height: Val::Px(22.0),
                                                    justify_content: JustifyContent::Center,
                                                    align_items: AlignItems::Center,
                                                    border: UiRect::all(Val::Px(1.0)),
                                                    ..default()
                                                },
                                                BackgroundColor(rgb_u8(136, 136, 136)),
                                                BorderColor::all(rgb_u8(70, 70, 70)),
                                            ))
                                            .with_children(|button| {
                                                button.spawn((
                                                    ExtraEquipmentToggleText,
                                                    Text::new("Extra slots +"),
                                                    TextFont {
                                                        font_size: FontSize::Px(10.0),
                                                        ..default()
                                                    },
                                                    TextColor(Color::WHITE),
                                                ));
                                            });
                                        equipment
                                            .spawn((
                                                ExtraEquipmentRow,
                                                Node {
                                                    width: Val::Px(116.0),
                                                    flex_wrap: FlexWrap::Wrap,
                                                    row_gap: Val::Px(3.0),
                                                    flex_direction: FlexDirection::Row,
                                                    column_gap: Val::Px(3.0),
                                                    display: Display::None,
                                                    ..default()
                                                },
                                            ))
                                            .with_children(|row| {
                                                for index in 4..8 {
                                                    spawn_slot_visual(
                                                        row,
                                                        SlotKind::Equipment(index),
                                                        None,
                                                        true,
                                                        false,
                                                    );
                                                }
                                            });
                                    });
                            });

                        // Crafting 2x2 + Arrow + Output + Compact Quick Craft
                        top_row
                            .spawn((
                                Node {
                                    flex_direction: FlexDirection::Row,
                                    column_gap: Val::Px(12.0),
                                    align_items: AlignItems::Center,
                                    ..default()
                                },
                                SurvivalCraftingRow,
                            ))
                            .with_children(|craft_row| {
                                craft_row
                                    .spawn(Node {
                                        flex_direction: FlexDirection::Column,
                                        row_gap: Val::Px(3.0),
                                        ..default()
                                    })
                                    .with_children(|grid_col| {
                                        for r in 0..2 {
                                            grid_col
                                                .spawn(Node {
                                                    flex_direction: FlexDirection::Row,
                                                    column_gap: Val::Px(3.0),
                                                    ..default()
                                                })
                                                .with_children(|row_node| {
                                                    for c in 0..2 {
                                                        let idx = r * 2 + c;
                                                        spawn_slot_visual(
                                                            row_node,
                                                            SlotKind::CraftGrid(idx),
                                                            None,
                                                            true,
                                                            false,
                                                        );
                                                    }
                                                });
                                        }
                                    });

                                craft_row.spawn((
                                    Text::new("->"),
                                    TextFont {
                                        font_size: FontSize::Px(22.0),
                                        ..default()
                                    },
                                    TextColor(rgb_u8(64, 64, 64)),
                                ));
                                spawn_slot_visual(
                                    craft_row,
                                    SlotKind::CraftOutput,
                                    None,
                                    true,
                                    false,
                                );


                            });
                        });

                        // Main Inventory 3x9 (slots 9..36)
                        panel
                            .spawn(Node {
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(4.0),
                                flex_shrink: 0.0,
                                align_self: AlignSelf::Center,
                                margin: UiRect::top(Val::Px(4.0)),
                                ..default()
                            })
                            .with_children(|grid| {
                                for r in 0..3 {
                                    grid.spawn(Node {
                                        flex_direction: FlexDirection::Row,
                                        column_gap: Val::Px(4.0),
                                        ..default()
                                    })
                                    .with_children(
                                        |row_node| {
                                            for c in 0..9 {
                                                let idx = 9 + r * 9 + c;
                                                spawn_slot_visual(
                                                    row_node,
                                                    SlotKind::Inventory(idx),
                                                    None,
                                                    true,
                                                    false,
                                                );
                                            }
                                        },
                                    );
                                }
                            });

                        // Hotbar row (slots 0..9)
                        panel
                            .spawn(Node {
                                flex_direction: FlexDirection::Row,
                                column_gap: Val::Px(4.0),
                                flex_shrink: 0.0,
                                align_self: AlignSelf::Center,
                                margin: UiRect::top(Val::Px(6.0)),
                                ..default()
                            })
                            .with_children(|row_node| {
                                for idx in 0..9 {
                                    spawn_slot_visual(
                                        row_node,
                                        SlotKind::Inventory(idx),
                                        Some(idx + 1),
                                        true,
                                        false,
                                    );
                                }
                            });
                                // Quick-craft grid
                                panel
                                    .spawn((
                                        InventoryQuickRecipes,
                                        Node {
                                            display: Display::None,
                                            flex_shrink: 0.0,
                                            width: Val::Percent(100.0),
                                            flex_direction: FlexDirection::Column,
                                            row_gap: Val::Px(3.0),
                                            padding: UiRect::all(Val::Px(6.0)),
                                            border: UiRect::all(Val::Px(1.5)),
                                            ..default()
                                        },
                                        BackgroundColor(rgb_u8(168, 168, 168)),
                                        BorderColor::all(rgb_u8(92, 92, 92)),
                                    ))
                                    .with_children(|qc| {
                                        for chunk in inv
                                            .recipes
                                            .iter()
                                            .enumerate()
                                            .take(10)
                                            .collect::<Vec<_>>()
                                            .chunks(2)
                                        {
                                            qc.spawn(Node {
                                                flex_direction: FlexDirection::Row,
                                                column_gap: Val::Px(3.0),
                                                ..default()
                                            })
                                            .with_children(|row_box| {
                                                for &(i, recipe) in chunk {
                                                    let label = format!(
                                                        "{} x{}",
                                                        display_name(&recipe.output.id),
                                                        recipe.output.count
                                                    );
                                                    row_box
                                                        .spawn((
                                                            interactive_button(),
                                                            QuickCraftBtn(i),
                                                            Node {
                                                                width: Val::Px(100.0),
                                                                height: Val::Px(22.0),
                                                                flex_direction: FlexDirection::Row,
                                                                align_items: AlignItems::Center,
                                                                column_gap: Val::Px(3.0),
                                                                padding: UiRect::axes(
                                                                    Val::Px(4.0),
                                                                    Val::Px(2.0),
                                                                ),
                                                                border: UiRect::all(Val::Px(1.0)),
                                                                overflow: Overflow::clip(),
                                                                ..default()
                                                            },
                                                            BackgroundColor(rgb_u8(136, 136, 136)),
                                                            BorderColor::all(rgb_u8(70, 70, 70)),
                                                        ))
                                                        .with_children(|btn| {
                                                            if let Some(handle) =
                                                                icons.icons.get(&recipe.output.id)
                                                            {
                                                                btn.spawn((
                                                                    StaticItemIcon(
                                                                        recipe.output.id.clone(),
                                                                    ),
                                                                    ImageNode::new(handle.clone()),
                                                                    Node {
                                                                        width: Val::Px(15.0),
                                                                        height: Val::Px(15.0),
                                                                        flex_shrink: 0.0,
                                                                        ..default()
                                                                    },
                                                                ));
                                                            }
                                                            btn.spawn((
                                                                DynamicText::QuickCraftLabel(i),
                                                                Text::new(label),
                                                                TextFont {
                                                                    font_size: FontSize::Px(10.0),
                                                                    ..default()
                                                                },
                                                                TextColor(Color::WHITE),
                                                            ));
                                                        });
                                                }
                                            });
                                        }
                                    });
                    });

                    });

                    // Right panel: item browser for Survival and Creative.
                    let placeholder_item = all_creative_items().first().copied().unwrap_or("");
                    let placeholder_icon = icons
                        .icons
                        .get(placeholder_item)
                        .cloned()
                        .unwrap_or_default();
                    both.spawn((
                        CreativeCatalogPanel,
                        Node {
                            position_type: PositionType::Absolute,
                            right: Val::Px(8.0),
                            top: Val::Px(16.0),
                            bottom: Val::Px(72.0),
                            width: Val::Px(420.0),
                            min_height: Val::Px(0.0),
                            flex_direction: FlexDirection::Column,
                            padding: UiRect::all(Val::Px(12.0)),
                            row_gap: Val::Px(6.0),
                            border: UiRect::all(Val::Px(2.0)),
                            overflow: Overflow::clip(),
                            display: Display::None,
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.06, 0.06, 0.08, 0.88)),
                        BorderColor::all(rgb_u8(90, 96, 110)),
                    ))
                    .with_children(|cat| {
                        cat.spawn(Node {
                            flex_direction: FlexDirection::Row,
                            flex_wrap: FlexWrap::Wrap,
                            flex_shrink: 0.0,
                            row_gap: Val::Px(3.0),
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            ..default()
                        })
                        .with_children(|hdr| {
                            hdr.spawn((
                                CatalogHeader,
                                DynamicText::TranslatedLabel(LabelKey::CreativeHeader),
                                Text::new("JEI - Items & Recipes"),
                                TextFont {
                                    font_size: FontSize::Px(15.0),
                                    ..default()
                                },
                                TextColor(Color::WHITE),
                            ));
                            hdr.spawn((
                                CatalogHint,
                                DynamicText::TranslatedLabel(LabelKey::CreativeHint),
                                Text::new("LMB: x64 | RMB: +1 | Scroll"),
                                TextFont {
                                    font_size: FontSize::Px(11.0),
                                    ..default()
                                },
                                TextColor(rgb_u8(190, 210, 230)),
                            ));
                        });

                        cat.spawn((
                            interactive_button(),
                            CatalogSearchField,
                            Node {
                                width: Val::Percent(100.0),
                                height: Val::Px(30.0),
                                flex_shrink: 0.0,
                                padding: UiRect::axes(Val::Px(8.0), Val::Px(5.0)),
                                border: UiRect::all(Val::Px(1.0)),
                                align_items: AlignItems::Center,
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.95)),
                            BorderColor::all(Color::srgb(0.42, 0.48, 0.58)),
                        ))
                        .with_children(|search| {
                            search.spawn((
                                CatalogSearchText,
                                Text::new("Search item name..."),
                                TextFont {
                                    font_size: FontSize::Px(12.0),
                                    ..default()
                                },
                                TextColor(rgb_u8(210, 216, 226)),
                            ));
                        });

                        cat.spawn((
                            CatalogCategoryRow,
                            Node {
                                flex_direction: FlexDirection::Row,
                                column_gap: Val::Px(4.0),
                                flex_wrap: FlexWrap::Wrap,
                                ..default()
                            },
                        ))
                        .with_children(|row| {
                            for (category, label) in [
                                (CatalogCategory::All, "All"),
                                (CatalogCategory::Blocks, "Blocks"),
                                (CatalogCategory::Tools, "Tools"),
                                (CatalogCategory::Weapons, "Weapons"),
                                (CatalogCategory::Armor, "Armor"),
                                (CatalogCategory::Food, "Food"),
                            ] {
                                row.spawn((
                                    interactive_button(),
                                    CatalogCategoryButton(category),
                                    Node {
                                        height: Val::Px(24.0),
                                        padding: UiRect::axes(Val::Px(7.0), Val::Px(4.0)),
                                        justify_content: JustifyContent::Center,
                                        align_items: AlignItems::Center,
                                        border: UiRect::all(Val::Px(1.0)),
                                        ..default()
                                    },
                                    BackgroundColor(Color::srgba(0.16, 0.18, 0.22, 0.95)),
                                    BorderColor::all(Color::srgb(0.32, 0.36, 0.43)),
                                ))
                                .with_children(|button| {
                                    button.spawn((
                                        Text::new(label),
                                        DynamicText::CatalogCategoryLabel(category),
                                        TextFont {
                                            font_size: FontSize::Px(10.0),
                                            ..default()
                                        },
                                        TextColor(Color::WHITE),
                                    ));
                                });
                            }
                        });

                        cat.spawn((
                            Node {
                                width: Val::Percent(100.0),
                                min_height: Val::Px(0.0),
                                flex_grow: 1.0,
                                flex_shrink: 1.0,
                                flex_direction: FlexDirection::Row,
                                flex_wrap: FlexWrap::Wrap,
                                align_content: AlignContent::FlexStart,
                                column_gap: Val::Px(3.0),
                                row_gap: Val::Px(3.0),
                                overflow: Overflow::scroll_y(),
                                position_type: PositionType::Relative,
                                ..default()
                            },
                            ScrollPosition(scroll.catalog),
                            CreativeCatalogScroll,
                        ))
                        .with_children(|grid| {
                            grid.spawn((
                                CatalogVirtualSpacer,
                                Node {
                                    width: Val::Percent(100.0),
                                    height: Val::Px(0.0),
                                    flex_shrink: 0.0,
                                    ..default()
                                },
                            ));
                            for pool_idx in 0..catalog_pool_size {
                                let mut btn = grid.spawn((
                                    interactive_button(),
                                    CreativeCatalogBtn(usize::MAX),
                                    CatalogVirtualCell(pool_idx),
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: Val::Px(0.0),
                                        top: Val::Px(0.0),
                                        width: Val::Px(40.0),
                                        height: Val::Px(40.0),
                                        flex_shrink: 0.0,
                                        border: UiRect::all(Val::Px(1.5)),
                                        justify_content: JustifyContent::Center,
                                        align_items: AlignItems::Center,
                                        display: Display::None,
                                        ..default()
                                    },
                                    BackgroundColor(Color::srgba(0.16, 0.17, 0.21, 0.9)),
                                    BorderColor::all(Color::srgba(0.32, 0.35, 0.42, 0.9)),
                                ));
                                btn.with_children(|slot| {
                                    slot.spawn((
                                        CatalogVirtualIcon(pool_idx),
                                        StaticItemIcon(placeholder_item.to_string()),
                                        ImageNode::new(placeholder_icon.clone()),
                                        Node {
                                            width: Val::Px(32.0),
                                            height: Val::Px(32.0),
                                            ..default()
                                        },
                                    ));
                                });
                            }
                        });

                        cat.spawn((
                            DynamicText::CreativeHover,
                            Text::new("Hover an item to inspect"),
                            Node {
                                width: Val::Percent(100.0),
                                ..default()
                            },
                            TextFont {
                                font_size: FontSize::Px(12.0),
                                ..default()
                            },
                            TextColor(rgb_u8(255, 240, 150)),
                        ));
                    });
                    both.spawn((
                        interactive_button(), InventoryCatalogToggle,
                        Node {
                            position_type: PositionType::Absolute,
                            right: Val::Px(8.0), top: Val::Percent(50.0),
                            width: Val::Px(34.0), height: Val::Px(76.0),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            border: UiRect::all(Val::Px(2.0)),
                            ..default()
                        },
                        BackgroundColor(rgb_u8(48, 52, 42)),
                        BorderColor::all(rgb_u8(135, 141, 119)),
                    )).with_child((InventoryCatalogToggleText, Text::new(">"),
                        TextFont { font_size: FontSize::Px(12.0), ..default() },
                        TextColor(Color::WHITE)));
                });
        });
}

fn setup_menu_overlays(commands: &mut Commands, asset_server: &AssetServer, splash_text: &'static str) {
    // 6. Pause Menu Modal (Esc in game) - clean translucent horizontal band style matching image-3.png
    commands
        .spawn((
            PauseModal,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                row_gap: Val::Px(18.0),
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.45)),
        ))
        .with_children(|root| {
            // Minecraft-faithful "Menu gry" layout (see TODO/aaa.txt).
            crate::ui_mc::spawn_pause_menu(root);
        });

    // 7. Options Modal (centered title, translucent band with top/bottom dividers, underlined section headers, 2-col stone buttons, bottom Apply/Cancel)
    commands
        .spawn((
            OptionsModal,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                row_gap: Val::Px(8.0),
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.42)),
        ))
        .with_children(|root| {
            root.spawn((
                DynamicText::TranslatedLabel(LabelKey::OptionsTitle),
                Text::new("Options"),
                TextFont {
                    font_size: FontSize::Px(22.0),
                    ..default()
                },
                TextColor(Color::WHITE),
            ));

            root.spawn(Node {
                flex_direction: FlexDirection::Row,
                column_gap: Val::Px(12.0),
                ..default()
            })
            .with_children(|tabs| {
                for (tab, key, label) in [
                    (
                        SettingsTab::General,
                        StoneTextKey::GeneralOptions,
                        "General",
                    ),
                    (
                        SettingsTab::Shaders,
                        StoneTextKey::ShaderOptions,
                        "Shader Settings",
                    ),
                    (SettingsTab::RtFx, StoneTextKey::RtFxOptions, "Raytracing - FX"),
                    (SettingsTab::Clouds, StoneTextKey::CloudOptions, "Clouds"),
                    (
                        SettingsTab::Shafts,
                        StoneTextKey::ShaftOptions,
                        "Sun / Moon Shafts",
                    ),
                    (SettingsTab::Water, StoneTextKey::WaterOptions, "Water"),
                ] {
                    spawn_stone_action_btn(
                        tabs,
                        key,
                        label,
                        OptionAction::ShowSettingsTab(tab),
                        Val::Px(160.0),
                        32.0,
                    );
                }
            });

            // Full-width translucent dark band with subtle top/bottom border lines
            root.spawn((
                OptionsPage(SettingsTab::General),
                Node {
                    width: Val::Percent(100.0),
                    padding: UiRect::axes(Val::Px(24.0), Val::Px(8.0)),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: Val::Px(5.0),
                    border: UiRect::vertical(Val::Px(1.5)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.03, 0.03, 0.04, 0.65)),
                BorderColor::all(Color::srgba(0.72, 0.76, 0.84, 0.45)),
            ))
            .with_children(|band| {
                spawn_underlined_header(
                    band,
                    LabelKey::OptionsGraphicsHeader,
                    "Graphics & Engine Settings",
                );

                // 2-column grid of stone option buttons
                band.spawn(Node {
                    width: Val::Px(760.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(3.0),
                    ..default()
                })
                .with_children(|grid| {
                    let g_rows: &[(OptionId, OptionId)] = &[
                        (OptionId::GraphicsApi, OptionId::RenderEngine),
                        (OptionId::FsrVersion, OptionId::Fsr),
                        (OptionId::MotionBlur, OptionId::Shadows),
                        (OptionId::Bloom, OptionId::Resolution),
                        (OptionId::DisplayMode, OptionId::FrameLimit),
                        (OptionId::ShaderProfile, OptionId::PbrFormat),
                        (OptionId::AmbientLight, OptionId::Gamma),
                        (OptionId::TerrainLighting, OptionId::PostProcessPreset),
                        (OptionId::RainDensity, OptionId::StormDarkening),
                    ];
                    for &(left, right) in g_rows {
                        grid.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Row,
                            column_gap: Val::Px(10.0),
                            ..default()
                        })
                        .with_children(|row| {
                            spawn_stone_option_btn(row, left);
                            spawn_stone_option_btn(row, right);
                        });
                    }
                    spawn_stone_option_btn(grid, OptionId::ShadowBudget);
                    if crate::render_engine::anti_lag_supported() {
                        spawn_stone_option_btn(grid, OptionId::AntiLag);
                    }
                    // Legenda wydajności dla niedzielnych graczy
                    spawn_performance_legend(grid);
                });

                spawn_underlined_header(
                    band,
                    LabelKey::OptionsPacksHeader,
                    "Packs & World Settings",
                );

                band.spawn(Node {
                    width: Val::Px(760.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(3.0),
                    ..default()
                })
                .with_children(|grid| {
                    let w_rows: &[(OptionId, OptionId)] = &[
                        (OptionId::ResourcePack, OptionId::ShaderPack),
                        (OptionId::RenderDistance, OptionId::Fov),
                        (OptionId::GameMode, OptionId::Language),
                        (OptionId::DaySpeed, OptionId::Gamma),
                    ];
                    for &(left, right) in w_rows {
                        grid.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Row,
                            column_gap: Val::Px(10.0),
                            ..default()
                        })
                        .with_children(|row| {
                            spawn_stone_option_btn(row, left);
                            spawn_stone_option_btn(row, right);
                        });
                    }
                });

                spawn_underlined_header(
                    band,
                    LabelKey::OptionsAudioHeader,
                    "Audio & Sound Settings",
                );

                band.spawn(Node {
                    width: Val::Px(760.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(3.0),
                    ..default()
                })
                .with_children(|grid| {
                    let a_rows: &[(OptionId, OptionId)] = &[
                        (OptionId::Sound, OptionId::MasterVolume),
                        (OptionId::MusicEnabled, OptionId::MusicVolume),
                        (OptionId::SfxVolume, OptionId::AmbientVolume),
                        (OptionId::MusicAlbum, OptionId::NextTrack),
                    ];
                    for &(left, right) in a_rows {
                        grid.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Row,
                            column_gap: Val::Px(10.0),
                            ..default()
                        })
                        .with_children(|row| {
                            spawn_stone_option_btn(row, left);
                            spawn_stone_option_btn(row, right);
                        });
                    }
                });

                band.spawn((
                    DynamicText::OptionsRestartNotice,
                    Text::new(""),
                    TextFont {
                        font_size: FontSize::Px(11.5),
                        ..default()
                    },
                    TextColor(rgb_u8(255, 224, 120)),
                ));
            });

            for (tab, items) in [
                (
                    SettingsTab::Shaders,
                    vec![
                        OptionId::ShaderPack,
                        OptionId::ShaderProfile,
                        OptionId::Shadows,
                        OptionId::Bloom,
                        OptionId::ShaderEffect(ShaderEffect::Stars),
                        OptionId::ShaderEffect(ShaderEffect::SkyLights),
                        OptionId::ShaderEffect(ShaderEffect::Pbr),
                        OptionId::ShaderEffect(ShaderEffect::NormalMaps),
                        OptionId::ShaderEffect(ShaderEffect::AmbientOcclusion),
                        OptionId::ShaderEffect(ShaderEffect::Environment),
                        OptionId::ShaderEffect(ShaderEffect::Wind),
                        OptionId::ShaderEffect(ShaderEffect::ColorGrade),
                        OptionId::ShaderEffect(ShaderEffect::TorchGlow),
                        OptionId::ShaderEffect(ShaderEffect::DistanceFog),
                        OptionId::ShaderEffect(ShaderEffect::DepthOfField),
                        OptionId::ShaderEffect(ShaderEffect::LensFlare),
                        OptionId::ShaderEffect(ShaderEffect::Vignette),
                        OptionId::ShaderEffect(ShaderEffect::TerrainVariation),
                    ],
                ),
                (
                    SettingsTab::Clouds,
                    vec![
                        OptionId::ClassicClouds,
                        OptionId::ShaderEffect(ShaderEffect::Clouds),
                        OptionId::ShaderEffect(ShaderEffect::CloudHaze),
                        OptionId::CloudVoronoi,
                        OptionId::CloudPerlin,
                        OptionId::CloudDensity,
                        OptionId::CloudThreshold,
                        OptionId::RtCloud(RtCloudOption::Enabled),
                        OptionId::RtCloud(RtCloudOption::BaseHeight),
                        OptionId::RtCloud(RtCloudOption::TopHeight),
                        OptionId::RtCloud(RtCloudOption::Density),
                        OptionId::RtCloud(RtCloudOption::WindSpeed),
                        OptionId::RtCloud(RtCloudOption::ShadowStrength),
                        OptionId::RtCloud(RtCloudOption::Steps),
                    ],
                ),
                (
                    SettingsTab::RtFx,
                    vec![
                        OptionId::RtFx(RtFxOption::Tonemapper),
                        OptionId::RtFx(RtFxOption::Bloom),
                        OptionId::RtFx(RtFxOption::BloomStrength),
                        OptionId::RtFx(RtFxOption::DepthOfField),
                        OptionId::RtFx(RtFxOption::FocusDistance),
                        OptionId::RtFx(RtFxOption::ColorGrade),
                    ],
                ),
                (
                    SettingsTab::Shafts,
                    vec![
                        OptionId::ShaderEffect(ShaderEffect::SunShafts),
                        OptionId::ShaderEffect(ShaderEffect::VolumetricFog),
                        OptionId::SunshaftsSamples,
                        OptionId::SunshaftsBlur,
                    ],
                ),
                (
                    SettingsTab::Water,
                    vec![
                        OptionId::ShaderEffect(ShaderEffect::WaterWaves),
                        OptionId::ShaderEffect(ShaderEffect::WaterDisplacement),
                        OptionId::ShaderEffect(ShaderEffect::WaterSsr),
                        OptionId::ShaderEffect(ShaderEffect::WaterDepth),
                        OptionId::ShaderEffect(ShaderEffect::Underwater),
                        OptionId::ShaderEffect(ShaderEffect::Caustics),
                        OptionId::CausticsThreshold,
                        OptionId::CausticsBrightness,
                        OptionId::CausticsSpeed,
                    ],
                ),
            ] {
                root.spawn((
                    OptionsPage(tab),
                    Node {
                        display: Display::None,
                        width: Val::Percent(100.0),
                        padding: UiRect::axes(Val::Px(24.0), Val::Px(12.0)),
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        row_gap: Val::Px(4.0),
                        border: UiRect::vertical(Val::Px(1.5)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.03, 0.03, 0.04, 0.65)),
                    BorderColor::all(Color::srgba(0.72, 0.76, 0.84, 0.45)),
                ))
                .with_children(|band| {
                    band.spawn(Node {
                        width: Val::Px(760.0),
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(3.0),
                        ..default()
                    })
                    .with_children(|panel| {
                        for pair in items.chunks(2) {
                            panel
                                .spawn(Node {
                                    width: Val::Percent(100.0),
                                    flex_direction: FlexDirection::Row,
                                    column_gap: Val::Px(10.0),
                                    ..default()
                                })
                                .with_children(|row| {
                                    for &id in pair {
                                        spawn_stone_option_btn(row, id);
                                    }
                                });
                        }
                    });
                });
            }

            // Bottom Apply Changes + Cancel buttons
            root.spawn(Node {
                width: Val::Px(760.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::Center,
                column_gap: Val::Px(14.0),
                ..default()
            })
            .with_children(|footer| {
                spawn_stone_action_btn(
                    footer,
                    StoneTextKey::ApplyChanges,
                    "Apply Changes",
                    OptionAction::Apply,
                    Val::Px(320.0),
                    34.0,
                );
                spawn_stone_action_btn(
                    footer,
                    StoneTextKey::Cancel,
                    "Cancel",
                    OptionAction::Cancel,
                    Val::Px(320.0),
                    34.0,
                );
            });
        });

    // 8. Main Menu Modal (translucent over the live 3D nighttime torch-on-slope microscene!)
    commands
        .spawn((
            MainMenuModal,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.14)),
        ))
        .with_children(|root| {
            // 8a. Title Screen
            root.spawn((
                MainMenuTitlePage,
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    display: Display::Flex,
                    ..default()
                },
                BackgroundColor(Color::NONE),
            ))
            .with_children(|page| {
                page.spawn((
                    TitleLayoutGroup,
                    Node {
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    UiTransform::IDENTITY,
                ))
                .with_children(|stack| {
                    // Logo artwork with a randomly selected splash line.
                    stack
                        .spawn(Node {
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            margin: UiRect::bottom(Val::Px(54.0)),
                            ..default()
                        })
                        .with_children(|title_box| {
                            // Jedna grafika mainscreen.webp zastępuje dwa osobne PNG (mainscreen.png + edition.png).
                            // Obsługa: webp wymagany (bevy feature \"webp\"), fallback na png jeśli brak pliku.
                            // Grafika jest responsywna (Vw + aspect_ratio) i zawiera splash jako child.
                            title_box
                                .spawn(Node {
                                    position_type: PositionType::Relative,
                                    width: Val::Px(900.0),
                                    max_width: Val::Vw(88.0),
                                    justify_content: JustifyContent::Center,
                                    align_items: AlignItems::Center,
                                    ..default()
                                })
                                .with_children(|logo_wrap| {
                                    logo_wrap.spawn((
                                        ImageNode::new(
                                            asset_server.load("textures/Logo/mainscreen.webp"),
                                        ),
                                        Node {
                                            width: Val::Percent(100.0),
                                            max_width: Val::Px(900.0),
                                            height: Val::Auto,
                                            // 2021×361 = aktualny mainscreen.webp z main (2021×361, 124KB).
                                            aspect_ratio: Some(2021.0 / 361.0),
                                            ..default()
                                        },
                                    ));
                                    logo_wrap.spawn((
                                            TitleSplashNode,
                                            Node {
                                                position_type: PositionType::Absolute,
                                                right: Val::Px(0.0),
                                                bottom: Val::Px(-24.0),
                                                ..default()
                                            },
                                            UiTransform::from_rotation(Rot2::radians(
                                                -20.0_f32.to_radians(),
                                            )),
                                        ))
                                        .with_children(|splash_text_node| {
                                            splash_text_node.spawn((
                                                Text::new(splash_text),
                                                TextFont {
                                                    font_size: FontSize::Px(26.0),
                                                    ..default()
                                                },
                                                TextLayout::no_wrap(),
                                                TextColor(rgb_u8(60, 60, 0)),
                                                Node {
                                                    position_type: PositionType::Absolute,
                                                    ..default()
                                                },
                                                UiTransform::from_translation(Val2::px(2.0, 2.0)),
                                            ));
                                            splash_text_node.spawn((
                                                Text::new(splash_text),
                                                TextFont {
                                                    font_size: FontSize::Px(26.0),
                                                    ..default()
                                                },
                                                TextLayout::no_wrap(),
                                                TextColor(rgb_u8(255, 255, 0)),
                                            ));
                                        });
                                });
                        });

                    // Keep the game modes, Mods and the exit action visually separated.
                    crate::ui_mc::spawn_title_buttons(stack);
                });

                page.spawn((
                    Text::new("PalmBeachEngine"),
                    TextFont {
                        font_size: FontSize::Px(16.0),
                        ..default()
                    },
                    TextColor(rgb_u8(190, 195, 205)),
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(12.0),
                        bottom: Val::Px(10.0),
                        ..default()
                    },
                ));

                page.spawn((
                    DynamicText::UpscalingFooter,
                    Text::new("Upscaling: PalmBeachFSR"),
                    TextFont {
                        font_size: FontSize::Px(16.0),
                        ..default()
                    },
                    TextColor(rgb_u8(190, 195, 205)),
                    Node {
                        position_type: PositionType::Absolute,
                        right: Val::Px(12.0),
                        bottom: Val::Px(10.0),
                        ..default()
                    },
                ));
            });

            // 8b. Singleplayer Subscreen (Generate World / Load World / Delete World)
            root.spawn((
                MainMenuSingleplayerPage,
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    row_gap: Val::Px(14.0),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.44)),
            ))
            .with_children(|overlay| {
                overlay.spawn((
                    DynamicText::TranslatedLabel(LabelKey::SingleplayerTitle),
                    Text::new("Select World"),
                    TextFont {
                        font_size: FontSize::Px(26.0),
                        ..default()
                    },
                    TextColor(Color::WHITE),
                ));

                overlay
                    .spawn((
                        Node {
                            width: Val::Percent(92.0),
                            max_width: Val::Px(2800.0),
                            padding: UiRect::all(Val::Px(18.0)),
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            row_gap: Val::Px(14.0),
                            border: UiRect::all(Val::Px(1.5)),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.03, 0.03, 0.05, 0.70)),
                        BorderColor::all(Color::srgba(0.75, 0.78, 0.85, 0.45)),
                    ))
                    .with_children(|panel| {
                        panel
                            .spawn((
                                Node {
                                    width: Val::Percent(100.0),
                                    flex_direction: FlexDirection::Row,
                                    column_gap: Val::Px(12.0),
                                    overflow: Overflow::scroll_x(),
                                    ..default()
                                },
                                WorldCardRail,
                                ScrollPosition::default(),
                            ))
                            .with_children(|rail| {
                                for slot in 0..4 {
                                    rail.spawn((
                                        interactive_button(),
                                        WorldCardSlot(slot),
                                        Node {
                                            width: Val::Px(236.0),
                                            min_width: Val::Px(236.0),
                                            height: Val::Px(262.0),
                                            flex_direction: FlexDirection::Column,
                                            padding: UiRect::all(Val::Px(8.0)),
                                            row_gap: Val::Px(8.0),
                                            border: UiRect::all(Val::Px(2.0)),
                                            ..default()
                                        },
                                        BackgroundColor(rgb_u8(22, 29, 39)),
                                        BorderColor::all(rgb_u8(72, 83, 101)),
                                    ))
                                    .with_children(|tile| {
                                        tile.spawn((
                                            Node {
                                                width: Val::Percent(100.0),
                                                height: Val::Px(112.0),
                                                position_type: PositionType::Relative,
                                                overflow: Overflow::clip(),
                                                ..default()
                                            },
                                            BackgroundColor(rgb_u8(35, 57, 69)),
                                        ))
                                        .with_children(
                                            |preview| {
                                                preview.spawn((
                                                    WorldCardPreview(slot),
                                                    ImageNode::default(),
                                                    Node {
                                                        width: Val::Percent(100.0),
                                                        height: Val::Percent(100.0),
                                                        ..default()
                                                    },
                                                ));
                                            },
                                        );
                                        tile.spawn((
                                            WorldCardLabel(slot),
                                            Text::new(""),
                                            TextFont {
                                                font_size: FontSize::Px(16.0),
                                                ..default()
                                            },
                                            TextColor(Color::WHITE),
                                        ));
                                    });
                                }
                            });

                        panel
                            .spawn(Node {
                                flex_direction: FlexDirection::Row,
                                justify_content: JustifyContent::SpaceBetween,
                                width: Val::Percent(100.0),
                                ..default()
                            })
                            .with_children(|nav| {
                                spawn_menu_small_btn(nav, "<  Prev", MainMenuBtn::PrevWorld);
                                spawn_menu_small_btn(nav, "Next  >", MainMenuBtn::NextWorld);
                            });
                    });

                overlay.spawn((
                    DynamicText::SingleplayerStatus,
                    Text::new(""),
                    TextFont {
                        font_size: FontSize::Px(13.0),
                        ..default()
                    },
                    TextColor(rgb_u8(255, 224, 120)),
                ));

                // Bottom row: Generate World | Load World | Delete World | Back
                overlay
                    .spawn(Node {
                        width: Val::Px(740.0),
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        row_gap: Val::Px(10.0),
                        ..default()
                    })
                    .with_children(|footer| {
                        footer
                            .spawn(Node {
                                width: Val::Percent(100.0),
                                flex_direction: FlexDirection::Row,
                                column_gap: Val::Px(10.0),
                                ..default()
                            })
                            .with_children(|row| {
                                spawn_stone_action_btn(
                                    row,
                                    StoneTextKey::LoadWorld,
                                    "Load World",
                                    MainMenuBtn::PlaySelected,
                                    Val::Percent(33.3),
                                    42.0,
                                );
                                spawn_stone_action_btn(
                                    row,
                                    StoneTextKey::GenerateWorld,
                                    "Generate World",
                                    MainMenuBtn::OpenCreateWorld,
                                    Val::Percent(33.4),
                                    42.0,
                                );
                                spawn_stone_action_btn(
                                    row,
                                    StoneTextKey::DeleteWorld,
                                    "Delete World",
                                    MainMenuBtn::DeleteSelected,
                                    Val::Percent(33.3),
                                    42.0,
                                );
                            });

                        spawn_stone_action_btn(
                            footer,
                            StoneTextKey::Back,
                            "Back",
                            MainMenuBtn::BackToTitle,
                            Val::Px(300.0),
                            40.0,
                        );
                    });
            });

            // 8c. Create New World Subscreen
            root.spawn((
                MainMenuCreatePage,
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    row_gap: Val::Px(16.0),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.44)),
            ))
            .with_children(|overlay| {
                overlay.spawn((
                    DynamicText::TranslatedLabel(LabelKey::CreateWorldTitle),
                    Text::new("Generate New World"),
                    TextFont {
                        font_size: FontSize::Px(26.0),
                        ..default()
                    },
                    TextColor(Color::WHITE),
                ));

                overlay
                    .spawn((
                        Node {
                            width: Val::Percent(100.0),
                            padding: UiRect::vertical(Val::Px(26.0)),
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            row_gap: Val::Px(12.0),
                            border: UiRect::vertical(Val::Px(1.5)),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.03, 0.03, 0.05, 0.70)),
                        BorderColor::all(Color::srgba(0.75, 0.78, 0.85, 0.45)),
                    ))
                    .with_children(|band| {
                        band.spawn((
                            Node {
                                width: Val::Px(540.0),
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(12.0),
                                padding: UiRect::all(Val::Px(18.0)),
                                border: UiRect::all(Val::Px(1.5)),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.06, 0.07, 0.1, 0.85)),
                            BorderColor::all(rgb_u8(90, 96, 110)),
                        ))
                        .with_children(|card| {
                            spawn_menu_field_row(
                                card,
                                "World Name",
                                DynamicText::CreateWorldName,
                                vec![("Edit", MainMenuBtn::EditName)],
                            );
                            spawn_menu_field_row(
                                card,
                                "World Seed",
                                DynamicText::CreateWorldSeed,
                                vec![
                                    ("Edit", MainMenuBtn::EditSeed),
                                    ("Random", MainMenuBtn::RandomSeed),
                                ],
                            );
                            spawn_menu_field_row(
                                card,
                                "Game Mode",
                                DynamicText::CreateWorldMode,
                                vec![("Switch", MainMenuBtn::ToggleMode)],
                            );
                            card.spawn((
                                DynamicText::TranslatedLabel(LabelKey::DebugSeedHint),
                                Text::new("Enter debug for the all-block showcase"),
                                TextFont {
                                    font_size: FontSize::Px(11.0),
                                    ..default()
                                },
                                TextColor(rgb_u8(185, 198, 214)),
                            ));
                        });
                    });

                overlay
                    .spawn(Node {
                        width: Val::Px(540.0),
                        flex_direction: FlexDirection::Row,
                        column_gap: Val::Px(14.0),
                        ..default()
                    })
                    .with_children(|footer| {
                        spawn_stone_action_btn(
                            footer,
                            StoneTextKey::CreateAndPlay,
                            "Create & Play",
                            MainMenuBtn::CreateAndPlay,
                            Val::Percent(50.0),
                            42.0,
                        );
                        spawn_stone_action_btn(
                            footer,
                            StoneTextKey::Cancel,
                            "Cancel",
                            MainMenuBtn::BackToSingleplayer,
                            Val::Percent(50.0),
                            42.0,
                        );
                    });
            });

            // 8d. Multiplayer Notice Subscreen
            root.spawn((
                MainMenuNoticePage,
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.44)),
            ))
            .with_children(|overlay| {
                overlay
                    .spawn((
                        Node {
                            flex_direction: FlexDirection::Column,
                            width: Val::Px(560.0),
                            padding: UiRect::all(Val::Px(28.0)),
                            row_gap: Val::Px(16.0),
                            align_items: AlignItems::Center,
                            border: UiRect::all(Val::Px(2.0)),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.06, 0.07, 0.1, 0.90)),
                        BorderColor::all(Color::srgb(0.35, 0.4, 0.48)),
                    ))
                    .with_children(|card| {
                        card.spawn((
                            DynamicText::NoticeTitle,
                            Text::new("PalmBeachCraft - Multiplayer"),
                            TextFont {
                                font_size: FontSize::Px(24.0),
                                ..default()
                            },
                            TextColor(Color::WHITE),
                        ));
                        card.spawn((
                            DynamicText::NoticeBody,
                            Text::new("Host a world or connect to a server (IP:port). Default port: 21370."),
                            TextFont {
                                font_size: FontSize::Px(14.0),
                                ..default()
                            },
                            TextColor(Color::srgb(0.82, 0.87, 0.94)),
                        ));
                        spawn_menu_field_row(
                            card,
                            "Server address",
                            DynamicText::ServerAddress,
                            vec![("Edit", MainMenuBtn::EditServerAddress)],
                        );
                        spawn_menu_field_row(
                            card,
                            "World ID to host",
                            DynamicText::ServerWorldName,
                            vec![("Edit", MainMenuBtn::EditServerWorld)],
                        );
                        card.spawn((
                            DynamicText::MultiplayerStatus,
                            Text::new(""),
                            TextFont {
                                font_size: FontSize::Px(13.0),
                                ..default()
                            },
                            TextColor(rgb_u8(255, 224, 120)),
                        ));
                        card.spawn(Node {
                            width: Val::Px(420.0),
                            flex_direction: FlexDirection::Row,
                            column_gap: Val::Px(12.0),
                            ..default()
                        })
                        .with_children(|row| {
                            spawn_stone_action_btn(
                                row,
                                StoneTextKey::HostServer,
                                "Host Game",
                                MainMenuBtn::HostServer,
                                Val::Percent(50.0),
                                42.0,
                            );
                            spawn_stone_action_btn(
                                row,
                                StoneTextKey::JoinServer,
                                "Join Server",
                                MainMenuBtn::JoinServer,
                                Val::Percent(50.0),
                                42.0,
                            );
                        });
                        spawn_stone_action_btn(
                            card,
                            StoneTextKey::Back,
                            "Back",
                            MainMenuBtn::BackToTitle,
                            Val::Px(280.0),
                            42.0,
                        );
                    });
            });

            // 8e. Mods Subscreen (empty right now / lists ./mods)
            root.spawn((
                MainMenuModsPage,
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    row_gap: Val::Px(16.0),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.44)),
            ))
            .with_children(|overlay| {
                overlay.spawn((
                    DynamicText::TranslatedLabel(LabelKey::ModsTitle),
                    Text::new("Mods"),
                    TextFont {
                        font_size: FontSize::Px(26.0),
                        ..default()
                    },
                    TextColor(Color::WHITE),
                ));

                overlay
                    .spawn((
                        Node {
                            width: Val::Percent(100.0),
                            padding: UiRect::vertical(Val::Px(26.0)),
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            row_gap: Val::Px(12.0),
                            border: UiRect::vertical(Val::Px(1.5)),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.03, 0.03, 0.05, 0.70)),
                        BorderColor::all(Color::srgba(0.75, 0.78, 0.85, 0.45)),
                    ))
                    .with_children(|band| {
                        band.spawn((
                            Node {
                                width: Val::Px(600.0),
                                min_height: Val::Px(160.0),
                                flex_direction: FlexDirection::Column,
                                padding: UiRect::all(Val::Px(18.0)),
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                border: UiRect::all(Val::Px(1.5)),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.06, 0.07, 0.1, 0.85)),
                            BorderColor::all(rgb_u8(90, 96, 110)),
                        ))
                        .with_children(|card| {
                            card.spawn((
                                DynamicText::ModsPageList,
                                Text::new("No mods loaded yet."),
                                TextFont {
                                    font_size: FontSize::Px(15.0),
                                    ..default()
                                },
                                TextColor(rgb_u8(205, 214, 226)),
                            ));
                        });
                    });

                overlay
                    .spawn(Node {
                        width: Val::Px(620.0),
                        flex_direction: FlexDirection::Row,
                        column_gap: Val::Px(10.0),
                        ..default()
                    })
                    .with_children(|footer| {
                        spawn_stone_action_btn(
                            footer,
                            StoneTextKey::OpenModsFolder,
                            "Open mods/",
                            MainMenuBtn::OpenModsFolder,
                            Val::Percent(33.3),
                            40.0,
                        );
                        spawn_stone_action_btn(
                            footer,
                            StoneTextKey::ReloadMods,
                            "Reload Mods",
                            MainMenuBtn::ReloadMods,
                            Val::Percent(33.4),
                            40.0,
                        );
                        spawn_stone_action_btn(
                            footer,
                            StoneTextKey::Back,
                            "Back",
                            MainMenuBtn::BackToTitle,
                            Val::Percent(33.3),
                            40.0,
                        );
                    });
            });

            root.spawn((
                MainMenuBenchmarkPage,
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    row_gap: Val::Px(18.0),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.52)),
            ))
            .with_children(|overlay| {
                overlay.spawn((
                    Text::new("Hardware Benchmark"),
                    TextFont {
                        font_size: FontSize::Px(30.0),
                        ..default()
                    },
                    TextColor(Color::WHITE),
                ));
                overlay
                    .spawn((
                        Node {
                            width: Val::Px(620.0),
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(12.0),
                            padding: UiRect::all(Val::Px(20.0)),
                            border: UiRect::all(Val::Px(1.5)),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.04, 0.05, 0.08, 0.90)),
                        BorderColor::all(rgb_u8(90, 96, 110)),
                    ))
                    .with_children(|card| {
                        card.spawn((
                            Text::new(
                                "Two stages: the unchanged GPU showcase, then a fast CPU/streaming flight through newly generated terrain. Each stage has a 5-second warm-up and 60-second measurement. Separate reports are saved under benchmark-results/. Esc stops the test. GPU telemetry may be unavailable on this backend.",
                            ),
                            TextFont {
                                font_size: FontSize::Px(15.0),
                                ..default()
                            },
                            TextColor(rgb_u8(205, 214, 226)),
                        ));
                        card.spawn((
                            DynamicText::BenchmarkStatus,
                            Text::new(""),
                            TextFont {
                                font_size: FontSize::Px(14.0),
                                ..default()
                            },
                            TextColor(Color::srgb(0.98, 0.84, 0.28)),
                        ));
                    });
                overlay
                    .spawn(Node {
                        width: Val::Px(620.0),
                        flex_direction: FlexDirection::Row,
                        column_gap: Val::Px(10.0),
                        ..default()
                    })
                    .with_children(|footer| {
                        spawn_stone_action_btn(
                            footer,
                            StoneTextKey::StartBenchmark,
                            "Start Benchmark",
                            MainMenuBtn::StartBenchmark,
                            Val::Percent(50.0),
                            42.0,
                        );
                        spawn_stone_action_btn(
                            footer,
                            StoneTextKey::Back,
                            "Back",
                            MainMenuBtn::BackToTitle,
                            Val::Percent(50.0),
                            42.0,
                        );
                    });
            });
        });

    // 9. Startup Loading Screen ("Built on PalmBeach Engine")
    commands
        .spawn((
            LoadingModal,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                display: Display::Flex,
                ..default()
            },
            BackgroundColor(Color::BLACK),
        ))
        .with_children(|screen| {
            screen
                .spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        width: Val::Px(660.0),
                        padding: UiRect::all(Val::Px(28.0)),
                        row_gap: Val::Px(14.0),
                        border: UiRect::all(Val::Px(2.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(0.05, 0.06, 0.08)),
                    BorderColor::all(Color::srgb(0.24, 0.28, 0.36)),
                ))
                .with_children(|card| {
                    card.spawn((
                        Text::new("PALMBEACHCRAFT"),
                        TextFont {
                            font_size: FontSize::Px(34.0),
                            ..default()
                        },
                        TextColor(Color::WHITE),
                    ));
                    card.spawn((
                        Text::new("Built on the PalmBeach Engine"),
                        TextFont {
                            font_size: FontSize::Px(18.0),
                            ..default()
                        },
                        TextColor(Color::srgb(0.98, 0.84, 0.28)),
                    ));
                    card.spawn((
                        Text::new(
                            "PALMBEACH ENGINE CAPABILITIES\n\
                             - Hardware RT & PT (Solari RT/PT + RT Shadows Shader + Exp. RT Reflections)\n\
                             - AMD FidelityFX FSR 4.1.2 / FSR 4 Lite / 3.1.6 (Optional for RT/PT)\n\
                             - Physically Based Rendering (64x Albedo, Normal/Height & ORM Atlas)\n\
                             - Atmospheric Post Pipeline (BSL Filmic Tonemap, Motion Blur, Bloom, SMAA)\n\
                             - 29-Biome Procedural World & Multithreaded Chunk Mesh Streaming",
                        ),
                        TextFont {
                            font_size: FontSize::Px(14.0),
                            ..default()
                        },
                        TextColor(Color::srgb(0.78, 0.84, 0.92)),
                    ));

                    card.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Px(16.0),
                            padding: UiRect::all(Val::Px(2.0)),
                            border: UiRect::all(Val::Px(1.5)),
                            ..default()
                        },
                        BackgroundColor(Color::srgb(0.1, 0.11, 0.14)),
                        BorderColor::all(Color::srgb(0.4, 0.45, 0.55)),
                    ))
                    .with_children(|bar| {
                        bar.spawn((
                            LoadingBarFill,
                            Node {
                                width: Val::Percent(0.0),
                                height: Val::Percent(100.0),
                                ..default()
                            },
                            BackgroundColor(Color::srgb(0.32, 0.78, 0.42)),
                        ));
                    });

                    card.spawn((
                        DynamicText::LoadingPhase,
                        Text::new("Initializing PalmBeach Engine subsystems..."),
                        TextFont {
                            font_size: FontSize::Px(13.0),
                            ..default()
                        },
                        TextColor(Color::srgb(0.7, 0.75, 0.82)),
                    ));
                });

            screen.spawn((
                Text::new("PalmBeachEngine | Upscaling: PalmBeachFSR | Press Space or click to continue"),
                TextFont {
                    font_size: FontSize::Px(13.0),
                    ..default()
                },
                TextColor(rgb_u8(150, 150, 150)),
                Node {
                    position_type: PositionType::Absolute,
                    bottom: Val::Px(14.0),
                    ..default()
                },
            ));
        });
}

// ---------- UI Spawn Helpers ----------

fn spawn_underlined_header(parent: &mut ChildSpawnerCommands, key: LabelKey, initial: &str) {
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            row_gap: Val::Px(2.0),
            margin: UiRect::top(Val::Px(1.0)),
            ..default()
        })
        .with_children(|col| {
            col.spawn((
                DynamicText::TranslatedLabel(key),
                Text::new(initial),
                TextFont {
                    font_size: FontSize::Px(14.5),
                    ..default()
                },
                TextColor(Color::WHITE),
            ));
            col.spawn((
                Node {
                    width: Val::Px(260.0),
                    height: Val::Px(1.5),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.85, 0.88, 0.94, 0.65)),
            ));
        });
}

fn spawn_stone_action_btn<C: Component>(
    parent: &mut ChildSpawnerCommands,
    key: StoneTextKey,
    label: &str,
    action: C,
    width: Val,
    height: f32,
) {
    let mut ec = parent.spawn((
        interactive_button(),
        StoneButton,
        action,
        Node {
            width,
            height: Val::Px(height),
            border: UiRect::all(Val::Px(2.0)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            overflow: Overflow::clip(),
            ..default()
        },
        BackgroundColor(rgb_u8(111, 111, 111)),
        BorderColor::all(Color::BLACK),
    ));
    let owner = ec.id();
    ec.insert(StonePart {
        owner,
        role: StonePartRole::Body,
    });
    ec.with_children(|btn| {
        spawn_stone_bevel(btn, owner);
        btn.spawn(Node {
            position_type: PositionType::Relative,
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..default()
        })
        .with_children(|txt| {
            txt.spawn((
                StonePart {
                    owner,
                    role: StonePartRole::TextShadow,
                },
                DynamicText::StoneLabel { key, shadow: true },
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(if height <= 38.0 { 16.0 } else { 19.0 }),
                    ..default()
                },
                TextLayout::no_wrap(),
                TextColor(rgb_u8(63, 63, 63)),
                Node {
                    position_type: PositionType::Absolute,
                    ..default()
                },
                UiTransform::from_translation(Val2::px(2.0, 2.0)),
            ));
            txt.spawn((
                StonePart {
                    owner,
                    role: StonePartRole::TextMain,
                },
                DynamicText::StoneLabel { key, shadow: false },
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(if height <= 38.0 { 16.0 } else { 19.0 }),
                    ..default()
                },
                TextLayout::no_wrap(),
                TextColor(Color::WHITE),
            ));
        });
    });
}

fn spawn_stone_option_btn(parent: &mut ChildSpawnerCommands, id: OptionId) {
    let mut ec = parent.spawn((
        interactive_button(),
        StoneButton,
        OptionAction::Cycle(id),
        Node {
            width: Val::Percent(50.0),
            height: Val::Px(26.0),
            border: UiRect::all(Val::Px(2.0)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            overflow: Overflow::clip(),
            column_gap: Val::Px(4.0),
            ..default()
        },
        BackgroundColor(rgb_u8(111, 111, 111)),
        BorderColor::all(Color::BLACK),
    ));
    let owner = ec.id();
    ec.insert(StonePart {
        owner,
        role: StonePartRole::Body,
    });
    ec.with_children(|btn| {
        spawn_stone_bevel(btn, owner);
        btn.spawn((
            StonePart {
                owner,
                role: StonePartRole::TextMain,
            },
            DynamicText::OptionValue(id),
            Text::new("..."),
            TextFont {
                font_size: FontSize::Px(13.0),
                ..default()
            },
            TextLayout::no_wrap(),
            TextColor(Color::WHITE),
        ));
        // Odznaka wydajności dla niedzielnych graczy: [-] czerwone / [+] zielone / [0] szare
        btn.spawn((
            DynamicText::OptionImpact(id),
            Text::new(""),
            TextFont {
                font_size: FontSize::Px(11.5),
                ..default()
            },
            TextLayout::no_wrap(),
            TextColor(Color::srgb(0.78, 0.80, 0.84)),
            Node {
                flex_shrink: 0.0,
                ..default()
            },
        ));
    });
}

fn spawn_stone_bevel(btn: &mut ChildSpawnerCommands, owner: Entity) {
    btn.spawn((
        StonePart {
            owner,
            role: StonePartRole::Highlight,
        },
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            right: Val::Px(0.0),
            top: Val::Px(0.0),
            height: Val::Px(2.0),
            ..default()
        },
        BackgroundColor(rgb_u8(180, 180, 180)),
    ));
    btn.spawn((
        StonePart {
            owner,
            role: StonePartRole::Highlight,
        },
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            top: Val::Px(0.0),
            bottom: Val::Px(0.0),
            width: Val::Px(2.0),
            ..default()
        },
        BackgroundColor(rgb_u8(180, 180, 180)),
    ));
    btn.spawn((
        StonePart {
            owner,
            role: StonePartRole::Shadow,
        },
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            right: Val::Px(0.0),
            bottom: Val::Px(0.0),
            height: Val::Px(3.0),
            ..default()
        },
        BackgroundColor(rgb_u8(50, 50, 50)),
    ));
    btn.spawn((
        StonePart {
            owner,
            role: StonePartRole::Shadow,
        },
        Node {
            position_type: PositionType::Absolute,
            right: Val::Px(0.0),
            top: Val::Px(0.0),
            bottom: Val::Px(0.0),
            width: Val::Px(2.0),
            ..default()
        },
        BackgroundColor(rgb_u8(50, 50, 50)),
    ));
}

fn spawn_performance_legend(parent: &mut ChildSpawnerCommands) {
    parent
        .spawn(Node {
            width: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            column_gap: Val::Px(10.0),
            margin: UiRect::top(Val::Px(6.0)),
            padding: UiRect::all(Val::Px(4.0)),
            flex_wrap: FlexWrap::Wrap,
            ..default()
        })
        .with_children(|legend| {
            legend.spawn((
                Text::new("Legenda wydajności:"),
                TextFont {
                    font_size: FontSize::Px(11.0),
                    ..default()
                },
                TextColor(rgb_u8(200, 200, 200)),
            ));
            legend.spawn((
                Text::new("[+] / [++] / [+++] więcej FPS"),
                TextFont {
                    font_size: FontSize::Px(11.0),
                    ..default()
                },
                TextColor(Color::srgb(0.36, 0.88, 0.42)),
            ));
            legend.spawn((
                Text::new("[0] neutralne"),
                TextFont {
                    font_size: FontSize::Px(11.0),
                    ..default()
                },
                TextColor(Color::srgb(0.78, 0.80, 0.84)),
            ));
            legend.spawn((
                Text::new("[-] / [--] / [---] mniej FPS"),
                TextFont {
                    font_size: FontSize::Px(11.0),
                    ..default()
                },
                TextColor(Color::srgb(0.95, 0.34, 0.34)),
            ));
            legend.spawn((
                Text::new("— im więcej +/-, tym silniejszy efekt • hover po szczegóły"),
                TextFont {
                    font_size: FontSize::Px(10.0),
                    ..default()
                },
                TextColor(rgb_u8(170, 170, 170)),
            ));
        });
}

fn spawn_world_card(parent: &mut ChildSpawnerCommands, slot: usize) {
    parent
        .spawn((
            interactive_button(),
            WorldCardSlot(slot),
            Node {
                width: Val::Px(236.0),
                min_width: Val::Px(236.0),
                height: Val::Px(262.0),
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(Val::Px(8.0)),
                row_gap: Val::Px(8.0),
                border: UiRect::all(Val::Px(2.0)),
                ..default()
            },
            BackgroundColor(rgb_u8(22, 29, 39)),
            BorderColor::all(rgb_u8(72, 83, 101)),
        ))
        .with_children(|tile| {
            tile.spawn((
                WorldCardPreview(slot),
                ImageNode::default(),
                Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(112.0),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(rgb_u8(35, 57, 69)),
            ));
            tile.spawn((
                WorldCardLabel(slot),
                Text::new(""),
                TextFont {
                    font_size: FontSize::Px(16.0),
                    ..default()
                },
                TextColor(Color::WHITE),
            ));
        });
}

fn spawn_menu_small_btn(parent: &mut ChildSpawnerCommands, label: &str, action: MainMenuBtn) {
    parent
        .spawn((
            interactive_button(),
            action,
            Node {
                padding: UiRect::axes(Val::Px(12.0), Val::Px(6.0)),
                border: UiRect::all(Val::Px(1.5)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgb(0.22, 0.26, 0.34)),
            BorderColor::all(Color::srgb(0.42, 0.48, 0.58)),
        ))
        .with_children(|btn| {
            btn.spawn((
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(13.0),
                    ..default()
                },
                TextColor(Color::WHITE),
            ));
        });
}

fn spawn_menu_field_row(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    field: DynamicText,
    buttons: Vec<(&str, MainMenuBtn)>,
) {
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            column_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|row| {
            row.spawn((
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(14.0),
                    ..default()
                },
                TextColor(Color::srgb(0.82, 0.86, 0.92)),
            ));
            row.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(6.0),
                ..default()
            })
            .with_children(|right| {
                right.spawn((
                    field,
                    Text::new(""),
                    TextFont {
                        font_size: FontSize::Px(14.0),
                        ..default()
                    },
                    TextColor(Color::srgb(0.95, 0.95, 0.72)),
                ));
                for (btn_label, action) in buttons {
                    spawn_menu_small_btn(right, btn_label, action);
                }
            });
        });
}

fn spawn_slot_visual(
    parent: &mut ChildSpawnerCommands,
    kind: SlotKind,
    key_hint: Option<usize>,
    clickable: bool,
    dark_hud: bool,
) {
    let size = if dark_hud { 46.0 } else { 42.0 };
    let icon_size = if dark_hud { 34.0 } else { 32.0 };
    let (bg, border) = if dark_hud {
        (
            Color::srgb(0.18, 0.2, 0.25),
            BorderColor::all(Color::srgb(0.35, 0.39, 0.46)),
        )
    } else {
        (
            rgb_u8(139, 139, 139),
            BorderColor {
                top: rgb_u8(55, 55, 55),
                left: rgb_u8(55, 55, 55),
                right: rgb_u8(240, 240, 240),
                bottom: rgb_u8(240, 240, 240),
            },
        )
    };

    let mut entity_cmd = parent.spawn((
        Node {
            width: Val::Px(size),
            height: Val::Px(size),
            flex_shrink: 0.0,
            border: UiRect::all(Val::Px(2.0)),
            position_type: PositionType::Relative,
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..default()
        },
        BackgroundColor(bg),
        border,
    ));

    match (clickable, kind) {
        (false, SlotKind::Hotbar(i)) => {
            entity_cmd.insert(HotbarSlotUi(i));
        }
        (true, SlotKind::Inventory(i)) => {
            entity_cmd.insert((interactive_button(), InventorySlotBtn(i)));
        }
        (true, SlotKind::Equipment(i)) => {
            entity_cmd.insert((interactive_button(), EquipmentSlotBtn(i)));
        }
        (true, SlotKind::CraftGrid(i)) => {
            entity_cmd.insert((interactive_button(), CraftGridBtn(i)));
        }
        (true, SlotKind::CraftOutput) => {
            entity_cmd.insert((interactive_button(), CraftOutputBtn));
        }
        _ => {}
    }

    entity_cmd.with_children(|slot| {
        slot.spawn((
            SlotIcon(kind),
            ImageNode::default(),
            Node {
                width: Val::Px(icon_size),
                height: Val::Px(icon_size),
                display: Display::None,
                ..default()
            },
        ));
        slot.spawn((
            DynamicText::SlotCount(kind),
            Text::new(""),
            TextFont {
                font_size: FontSize::Px(12.0),
                ..default()
            },
            TextColor(Color::WHITE),
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(2.0),
                bottom: Val::Px(1.0),
                ..default()
            },
        ));
        if let Some(num) = key_hint {
            slot.spawn((
                Text::new(num.to_string()),
                TextFont {
                    font_size: FontSize::Px(10.0),
                    ..default()
                },
                TextColor(Color::srgba(0.92, 0.94, 0.98, 0.72)),
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(2.0),
                    top: Val::Px(1.0),
                    ..default()
                },
            ));
        }
    });
}

fn spawn_equipment_slot(parent: &mut ChildSpawnerCommands, index: usize, label: &str) {
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            row_gap: Val::Px(2.0),
            ..default()
        })
        .with_children(|cell| {
            cell.spawn((
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(9.0),
                    ..default()
                },
                TextColor(rgb_u8(55, 55, 55)),
            ));
            spawn_slot_visual(cell, SlotKind::Equipment(index), None, true, false);
        });
}

// ---------- Input & Gameplay Systems ----------

pub fn toggle_pause(
    keys: Res<ButtonInput<KeyCode>>,
    mut session: ResMut<GameSession>,
    mut menu: ResMut<MenuState>,
    mut inventory: ResMut<InventoryState>,
    mut inventory_ui: ResMut<InventoryUiState>,
    mut mc_ui: ResMut<crate::ui_mc::McUiState>,
    benchmark: Res<crate::benchmark::BenchmarkState>,
    item_debug: Res<crate::item_debug::ItemDebugState>,
    mut windows: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    if benchmark.is_active() {
        return;
    }
    // Minecraft-style menu panels (Opcje/Ustawienia grafiki/Sterowanie) take
    // Esc first: sub-panel steps back to the hub, hub closes.
    if mc_ui.panel.is_some() {
        if keys.just_pressed(KeyCode::Escape) {
            crate::ui_mc::esc_back(&mut mc_ui);
        }
        return;
    }
    if session.photo_mode_active {
        return;
    }
    if session.screen == AppScreen::MainMenu {
        if menu.options_open && keys.just_pressed(KeyCode::Escape) {
            menu.options_open = false;
            menu.draft_settings = None;
            sync_cursor(&mut windows, true);
        } else if !menu.options_open
            && session.menu_page != MainMenuPage::Title
            && !session.editing_name
            && !session.editing_seed
            && keys.just_pressed(KeyCode::Escape)
        {
            session.menu_page = match session.menu_page {
                MainMenuPage::CreateWorld => MainMenuPage::Singleplayer,
                _ => MainMenuPage::Title,
            };
        }
        return;
    }
    if session.screen != AppScreen::Playing {
        return;
    }
    if crate::item_debug::is_open(&item_debug) {
        // The item-debug dialog handles Escape/E itself; keep gameplay paused.
        return;
    }
    if keys.just_pressed(KeyCode::Escape) {
        if inventory.open {
            if inventory_ui.search_focused {
                inventory_ui.search_focused = false;
                return;
            }
            close_inventory(&mut inventory);
        } else if menu.options_open {
            menu.options_open = false;
            menu.draft_settings = None;
        } else {
            menu.open = !menu.open;
        }
        sync_cursor(
            &mut windows,
            menu.open || menu.options_open || inventory.open,
        );
    }
    if keys.just_pressed(KeyCode::KeyE) && !menu.open && !menu.options_open {
        if inventory.open {
            if inventory_ui.search_focused {
                return;
            }
            close_inventory(&mut inventory);
        } else {
            inventory.open = true;
        }
        sync_cursor(
            &mut windows,
            menu.open || menu.options_open || inventory.open,
        );
    }
}

fn close_inventory(inventory: &mut InventoryState) {
    inventory.open = false;
    if let Some(held) = inventory.held.take() {
        inventory.inventory.insert(&held.id, held.count);
    }
    for slot in &mut inventory.crafting_grid {
        if let Some(stack) = slot.take() {
            inventory.inventory.insert(&stack.id, stack.count);
        }
    }
}

#[allow(deprecated)]
pub fn inventory_ui_interactions(
    mouse: Res<ButtonInput<MouseButton>>,
    mut keyboard: MessageReader<KeyboardInput>,
    inventory: Res<InventoryState>,
    mut state: ResMut<InventoryUiState>,
    tabs: Query<(&Interaction, &InventoryTabButton)>,
    search_field: Query<&Interaction, With<CatalogSearchField>>,
    category_buttons: Query<(&Interaction, &CatalogCategoryButton)>,
    extra_toggle: Query<&Interaction, With<ExtraEquipmentToggle>>,
    catalog_toggle: Query<&Interaction, With<InventoryCatalogToggle>>,
    recipes_toggle: Query<&Interaction, With<InventoryRecipesToggle>>,
) {
    if !inventory.open {
        state.search_focused = false;
        keyboard.clear();
        return;
    }

    if mouse.just_pressed(MouseButton::Left) {
        state.search_focused = search_field.iter().any(|i| *i == Interaction::Pressed);
        if catalog_toggle.iter().any(|i| *i == Interaction::Pressed) {
            state.catalog_collapsed = !state.catalog_collapsed;
            state.search_focused = false;
        }
        if recipes_toggle.iter().any(|i| *i == Interaction::Pressed) {
            state.quick_recipes_open = !state.quick_recipes_open;
            state.search_focused = false;
        }
        for (interaction, tab) in &tabs {
            if *interaction == Interaction::Pressed {
                state.selected_tab = tab.0;
                state.search_focused = false;
            }
        }
        for (interaction, category) in &category_buttons {
            if *interaction == Interaction::Pressed {
                state.category = category.0;
                state.search_focused = false;
            }
        }
        for interaction in &extra_toggle {
            if *interaction == Interaction::Pressed {
                state.extra_equipment_open = !state.extra_equipment_open;
                state.search_focused = false;
            }
        }
    }

    if !state.search_focused {
        keyboard.clear();
        return;
    }
    for event in keyboard.read() {
        if event.state != ButtonState::Pressed {
            continue;
        }
        match &event.logical_key {
            Key::Backspace => {
                state.search.pop();
            }
            Key::Enter => {
                state.search_focused = false;
                break;
            }
            _ => {
                if let Some(text) = &event.text {
                    for ch in text.chars() {
                        if !ch.is_control() && state.search.chars().count() < 64 {
                            state.search.push(ch);
                        }
                    }
                }
            }
        }
    }
}

/// Catalog dock and compact card size independently; never rescale the whole HUD.
pub fn layout_compact_inventory(
    windows: Query<&Window, With<PrimaryWindow>>,
    scale: Res<UiScale>,
    state: Res<InventoryUiState>,
    inventory: Res<InventoryState>,
    settings: Res<RuntimeSettings>,
    mut nodes: Query<(
        &mut Node, Option<&CompactInventoryCard>,
        Option<&CreativeCatalogPanel>, Option<&InventoryCatalogToggle>,
        Option<&InventoryQuickRecipes>, Option<&InventoryRecipesToggle>,
    ), Or<(With<CompactInventoryCard>,
           With<CreativeCatalogPanel>, With<InventoryCatalogToggle>,
           With<InventoryQuickRecipes>, With<InventoryRecipesToggle>)>>,
    mut toggle_text: Query<&mut Text, With<InventoryCatalogToggleText>>,
) {
    if !inventory.open {
        return;
    }
    let Ok(window) = windows.single() else { return; };
    let factor = scale.0.max(0.01);
    let layout = crate::inventory_layout::inventory_layout(
        window.width() / factor, window.height() / factor,
    );
    let _cpu_span = crate::cpu_profile::span("layout_compact_inventory");
    for (mut node, card, dock, toggle, recipes, recipes_button) in &mut nodes {
        if card.is_some() {
            set_width_if_changed(&mut node, Val::Px(layout.card_width));
            set_max_height_if_changed(&mut node, Val::Px(layout.card_max_height));
        } else if dock.is_some() {
            set_width_if_changed(&mut node, Val::Px(layout.dock_width));
        } else if toggle.is_some() {
            set_right_if_changed(&mut node, Val::Px(if state.catalog_collapsed {8.0} else {layout.dock_width + 8.0}));
        } else if recipes.is_some() {
            set_display_if_changed(&mut node, if state.quick_recipes_open && !settings.0.creative {Display::Flex} else {Display::None});
        } else if recipes_button.is_some() {
            set_display_if_changed(&mut node, if settings.0.creative {Display::None} else {Display::Flex});
        }
    }
    for mut text in &mut toggle_text {
        set_text_if_changed(&mut text, if state.catalog_collapsed {"<\nJEI"} else {">\nJEI"});
    }
}

pub fn sync_inventory_catalog(
    settings: Res<RuntimeSettings>,
    state: Res<InventoryUiState>,
    inventory: Res<InventoryState>,
    icons: Res<ItemIconAssets>,
    mut filter_cache: ResMut<CatalogFilterCache>,
    mut buttons: Query<
        (&CatalogVirtualCell, &mut CreativeCatalogBtn, &mut Node),
        (
            With<CatalogVirtualCell>,
            Without<CatalogVirtualIcon>,
            Without<CatalogVirtualSpacer>,
        ),
    >,
    mut virtual_icons: Query<
        (&CatalogVirtualIcon, &mut StaticItemIcon, &mut ImageNode, &mut Node),
        (
            Without<CatalogVirtualCell>,
            Without<CatalogVirtualSpacer>,
            Without<CatalogCategoryRow>,
            Without<SurvivalCraftingRow>,
            Without<SurvivalEquipmentPanel>,
            Without<ExtraEquipmentRow>,
        ),
    >,
    mut spacer: Query<
        &mut Node,
        (
            With<CatalogVirtualSpacer>,
            Without<CatalogVirtualCell>,
            Without<CatalogVirtualIcon>,
            Without<CatalogCategoryRow>,
            Without<SurvivalCraftingRow>,
            Without<SurvivalEquipmentPanel>,
            Without<ExtraEquipmentRow>,
        ),
    >,
    mut catalog_grid: Query<(&ComputedNode, &mut ScrollPosition), With<CreativeCatalogScroll>>,
    mut inventory_nodes: ParamSet<(
        Query<
            &mut Node,
            (
                With<CatalogCategoryRow>,
                Without<CreativeCatalogBtn>,
                Without<SurvivalCraftingRow>,
                Without<SurvivalEquipmentPanel>,
                Without<ExtraEquipmentRow>,
            ),
        >,
        Query<
            &mut Node,
            (
                With<SurvivalCraftingRow>,
                Without<CatalogCategoryRow>,
                Without<CreativeCatalogBtn>,
                Without<ExtraEquipmentRow>,
                Without<SurvivalEquipmentPanel>,
            ),
        >,
        Query<
            &mut Node,
            (
                With<SurvivalEquipmentPanel>,
                Without<CatalogCategoryRow>,
                Without<SurvivalCraftingRow>,
                Without<CreativeCatalogBtn>,
                Without<ExtraEquipmentRow>,
            ),
        >,
        Query<
            &mut Node,
            (
                With<ExtraEquipmentRow>,
                Without<CatalogCategoryRow>,
                Without<SurvivalCraftingRow>,
                Without<SurvivalEquipmentPanel>,
                Without<CreativeCatalogBtn>,
            ),
        >,
    )>,
    mut search_text: Query<
        &mut Text,
        (
            With<CatalogSearchText>,
            Without<InventoryTabStatus>,
            Without<ExtraEquipmentToggleText>,
        ),
    >,
    mut tab_status: Query<
        &mut Text,
        (
            With<InventoryTabStatus>,
            Without<CatalogSearchText>,
            Without<ExtraEquipmentToggleText>,
        ),
    >,
    mut extra_toggle_text: Query<
        &mut Text,
        (
            With<ExtraEquipmentToggleText>,
            Without<CatalogSearchText>,
            Without<InventoryTabStatus>,
        ),
    >,
    mut category_colors: Query<
        (&CatalogCategoryButton, &mut BackgroundColor),
        Without<CreativeCatalogBtn>,
    >,
) {
    if !inventory.open {
        return;
    }
    let search = state.search.trim().to_lowercase();
    let active_category = if settings.0.creative {
        state.category
    } else {
        CatalogCategory::All
    };
    let category_changed = filter_cache.category != Some(active_category);
    let filter_changed = filter_cache.search != search
        || category_changed
        || filter_cache.creative != Some(settings.0.creative);
    if filter_changed {
        filter_cache.visible_items.clear();
        for (index, item) in all_creative_items().iter().enumerate() {
            if category_matches(active_category, item)
                && (search.is_empty()
                    || item.contains(&search)
                    || display_name(item).to_lowercase().contains(&search))
            {
                filter_cache.visible_items.push(index);
            }
        }
        filter_cache.search.clone_from(&search);
        filter_cache.category = Some(active_category);
        filter_cache.creative = Some(settings.0.creative);
        filter_cache.last_first_row = None;
    }

    if let Ok((computed, mut scroll)) = catalog_grid.single_mut() {
        if filter_changed {
            scroll.0 = Vec2::ZERO;
        }
        if inventory.open {
            const CELL_STEP: f32 = 43.0;
            let logical_width = computed.size().x * computed.inverse_scale_factor();
            let columns = (((logical_width + 3.0) / CELL_STEP).floor() as usize).clamp(1, 16);
            let first_row = (scroll.0.y.max(0.0) / CELL_STEP).floor() as usize;
            let total_rows = filter_cache.visible_items.len().div_ceil(columns);
            if let Ok(mut spacer) = spacer.single_mut() {
                let height = Val::Px(total_rows as f32 * CELL_STEP);
                if spacer.height != height {
                    spacer.height = height;
                }
            }

            let rebind = filter_cache.last_first_row != Some(first_row)
                || filter_cache.last_columns != columns;
            if filter_changed || rebind {
                let start = first_row.saturating_mul(columns);
                let mut mapped_items: Vec<Option<usize>> = vec![None; buttons.iter().len()];
                for (cell, mut button, mut node) in &mut buttons {
                    let pool_index = cell.0;
                    let filtered_index = start + pool_index;
                    let global_index = filter_cache.visible_items.get(filtered_index).copied();
                    if let Some(slot) = mapped_items.get_mut(pool_index) {
                        *slot = global_index;
                    }
                    let Some(global_index) = global_index else {
                        if node.display != Display::None {
                            node.display = Display::None;
                        }
                        if button.0 != usize::MAX {
                            button.0 = usize::MAX;
                        }
                        continue;
                    };
                    let row = filtered_index / columns;
                    let column = filtered_index % columns;
                    let left = Val::Px(column as f32 * CELL_STEP);
                    let top = Val::Px(row as f32 * CELL_STEP);
                    if node.left != left {
                        node.left = left;
                    }
                    if node.top != top {
                        node.top = top;
                    }
                    if node.display != Display::Flex {
                        node.display = Display::Flex;
                    }
                    if button.0 != global_index {
                        button.0 = global_index;
                    }
                }
                for (icon_slot, mut icon_id, mut image, mut node) in &mut virtual_icons {
                    let item_id = mapped_items
                        .get(icon_slot.0)
                        .copied()
                        .flatten()
                        .and_then(|index| all_creative_items().get(index).copied());
                    if let Some(item_id) = item_id {
                        if icon_id.0 != item_id {
                            icon_id.0.clear();
                            icon_id.0.push_str(item_id);
                        }
                        let target = icons.icons.get(item_id).cloned().unwrap_or_default();
                        if image.image != target {
                            image.image = target;
                        }
                        if node.display != Display::Flex {
                            node.display = Display::Flex;
                        }
                    } else if node.display != Display::None {
                        node.display = Display::None;
                    }
                }
                filter_cache.last_first_row = Some(first_row);
                filter_cache.last_columns = columns;
            }
        }
    }

    if let Ok(mut node) = inventory_nodes.p0().single_mut() {
        let display = if settings.0.creative {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
    if let Ok(mut node) = inventory_nodes.p1().single_mut() {
        let display = if settings.0.creative {
            Display::None
        } else {
            Display::Flex
        };
        if node.display != display {
            node.display = display;
        }
    }
    if let Ok(mut node) = inventory_nodes.p2().single_mut() {
        let display = if settings.0.creative {
            Display::None
        } else {
            Display::Flex
        };
        if node.display != display {
            node.display = display;
        }
    }
    if let Ok(mut node) = inventory_nodes.p3().single_mut() {
        let display = if state.extra_equipment_open {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
    if let Ok(mut text) = search_text.single_mut() {
        let value = if state.search_focused {
            format!("{}_", state.search)
        } else if state.search.is_empty() {
            tr(
                settings.0.ui_language(),
                "Search item name...",
                "Szukaj przedmiotu...",
            )
            .to_string()
        } else {
            state.search.clone()
        };
        set_text_if_changed(&mut text, &value);
    }
    if let Ok(mut text) = tab_status.single_mut() {
        let (english, polish) = match state.selected_tab {
            InventoryTab::Quests => (
                "Quests are not configured yet.",
                "Zadania nie sa jeszcze skonfigurowane.",
            ),
            InventoryTab::Party => (
                "Party features are not configured yet.",
                "Funkcje druzyny nie sa jeszcze dostepne.",
            ),
            InventoryTab::Achievements => (
                "Achievements are not configured yet.",
                "Osiagniecia nie sa jeszcze skonfigurowane.",
            ),
        };
        set_text_if_changed(&mut text, tr(settings.0.ui_language(), english, polish));
    }
    if let Ok(mut text) = extra_toggle_text.single_mut() {
        let (english, polish) = if state.extra_equipment_open {
            ("Extra slots -", "Dodatkowe sloty -")
        } else {
            ("Extra slots +", "Dodatkowe sloty +")
        };
        set_text_if_changed(&mut text, tr(settings.0.ui_language(), english, polish));
    }
    if category_changed {
        for (button, mut background) in &mut category_colors {
            *background = if button.0 == state.category {
                BackgroundColor(Color::srgba(0.30, 0.39, 0.53, 0.98))
            } else {
                BackgroundColor(Color::srgba(0.16, 0.18, 0.22, 0.95))
            };
        }
    }
}

fn category_matches(category: CatalogCategory, id: &str) -> bool {
    let id = id.rsplit(':').next().unwrap_or(id);
    match category {
        CatalogCategory::All => true,
        CatalogCategory::Blocks => {
            [
                "_block",
                "_planks",
                "_log",
                "_wood",
                "_leaves",
                "_stairs",
                "_slab",
                "_wall",
                "_fence",
                "_door",
                "_trapdoor",
                "_button",
                "_pressure_plate",
                "_ore",
                "_glass",
                "_wool",
                "_terracotta",
                "_concrete",
                "_bricks",
            ]
            .iter()
            .any(|suffix| id.ends_with(suffix))
                || matches!(
                    id,
                    "dirt"
                        | "grass_block"
                        | "stone"
                        | "cobblestone"
                        | "sand"
                        | "gravel"
                        | "netherrack"
                        | "obsidian"
                )
        }
        CatalogCategory::Tools => [
            "_pickaxe",
            "_shovel",
            "_hoe",
            "_axe",
            "_fishing_rod",
            "_shears",
            "_flint_and_steel",
        ]
        .iter()
        .any(|suffix| id.ends_with(suffix)),
        CatalogCategory::Weapons => ["_sword", "_bow", "_crossbow", "_trident", "_mace", "_arrow"]
            .iter()
            .any(|suffix| id.ends_with(suffix)),
        CatalogCategory::Armor => {
            [
                "_helmet",
                "_chestplate",
                "_leggings",
                "_boots",
                "_horse_armor",
                "_nautilus_armor",
                "_armor",
            ]
            .iter()
            .any(|suffix| id.ends_with(suffix))
                || id == "elytra"
        }
        CatalogCategory::Food => [
            "apple",
            "bread",
            "carrot",
            "potato",
            "beef",
            "porkchop",
            "chicken",
            "mutton",
            "rabbit",
            "cod",
            "salmon",
            "cookie",
            "melon_slice",
            "pumpkin_pie",
            "rotten_flesh",
            "spider_eye",
            "chorus_fruit",
            "golden_apple",
            "enchanted_golden_apple",
            "honey_bottle",
            "sweet_berries",
            "glow_berries",
            "beetroot",
            "suspicious_stew",
            "mushroom_stew",
            "rabbit_stew",
            "dried_kelp",
            "poisonous_potato",
        ]
        .contains(&id),
    }
}

fn catalog_item_description(id: &str, recipes: &[crate::inventory_crafting::Recipe]) -> String {
    let Some(recipe) = recipes.iter().find(|recipe| recipe.output.id == id) else {
        return format!(
            "{} — no recipe listed; gather it in the world or find it in loot.",
            display_name(id)
        );
    };

    let mut ingredients = HashMap::<String, u32>::new();
    for ingredient in recipe.pattern.iter().flatten().flatten() {
        *ingredients.entry(ingredient.clone()).or_default() += 1;
    }
    let mut ingredients = ingredients.into_iter().collect::<Vec<_>>();
    ingredients.sort_by(|a, b| a.0.cmp(&b.0));
    let ingredients = ingredients
        .into_iter()
        .map(|(ingredient, count)| format!("{} x{count}", display_name(&ingredient)))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{} x{} — recipe: {ingredients}",
        display_name(id),
        recipe.output.count
    )
}

pub fn sync_cursor(windows: &mut Query<&mut CursorOptions, With<PrimaryWindow>>, ui_open: bool) {
    if let Ok(mut window) = windows.single_mut() {
        window.visible = ui_open;
        window.grab_mode = if ui_open {
            CursorGrabMode::None
        } else {
            CursorGrabMode::Locked
        };
    }
}

pub fn handle_hotbar(
    keys: Res<ButtonInput<KeyCode>>,
    mut wheel: MessageReader<MouseWheel>,
    session: Res<GameSession>,
    menu: Res<MenuState>,
    item_debug: Res<crate::item_debug::ItemDebugState>,
    mut inventory: ResMut<InventoryState>,
    mut player_query: Query<&mut Player>,
) {
    if session.screen != AppScreen::Playing
        || session.photo_mode_active
        || menu.open
        || menu.options_open
        || inventory.open
        || crate::item_debug::is_open(&item_debug)
    {
        wheel.clear();
        return;
    }
    let number_keys = [
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
        KeyCode::Digit8,
        KeyCode::Digit9,
    ];
    for (index, key) in number_keys.into_iter().enumerate() {
        if keys.just_pressed(key) {
            inventory.inventory.hotbar = index;
        }
    }
    let scroll: f32 = wheel.read().map(|event| event.y).sum();
    if scroll > 0.0 {
        inventory.inventory.hotbar = (inventory.inventory.hotbar + 8) % 9;
    }
    if scroll < 0.0 {
        inventory.inventory.hotbar = (inventory.inventory.hotbar + 1) % 9;
    }
    if let Ok(mut player) = player_query.single_mut() {
        player.selected_slot = inventory.inventory.hotbar as u8;
    }
}

fn next_scroll_position(current: f32, scroll_delta: f32, max_scroll: f32) -> f32 {
    (current - scroll_delta).clamp(0.0, max_scroll.max(0.0))
}

pub fn scroll_creative_catalog(
    mut wheel: MessageReader<MouseWheel>,
    session: Res<GameSession>,
    menu: Res<MenuState>,
    inventory: Res<InventoryState>,
    state: Res<InventoryUiState>,
    scale: Res<UiScale>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut scroll_nodes: Query<(&mut ScrollPosition, &ComputedNode, Option<&CreativeCatalogScroll>),
        Or<(With<CreativeCatalogScroll>, With<CompactInventoryCard>)>>,
) {
    let scroll_delta: f32 = wheel
        .read()
        .map(|event| match event.unit {
            MouseScrollUnit::Line => event.y * 40.0,
            MouseScrollUnit::Pixel => event.y,
        })
        .sum();
    if scroll_delta == 0.0
        || session.screen != AppScreen::Playing
        || menu.open
        || menu.options_open
        || !inventory.open
    {
        return;
    }

    let Ok(window) = windows.single() else { return; };
    let Some(cursor) = window.cursor_position() else { return; };
    let factor = scale.0.max(0.01);
    let cursor = cursor / factor;
    let width = window.width() / factor;
    let height = window.height() / factor;
    let layout = crate::inventory_layout::inventory_layout(width, height);
    let over_catalog = !state.catalog_collapsed
        && cursor.x >= width - layout.dock_width - 8.0
        && cursor.y >= 16.0 && cursor.y <= height - 72.0;
    let over_card = !over_catalog && cursor.x >= layout.card_left
        && cursor.x <= layout.card_left + layout.card_width
        && cursor.y >= 64.0 && cursor.y <= height - 64.0;
    for (mut position, computed, catalog) in &mut scroll_nodes {
        if (catalog.is_some() && !over_catalog) || (catalog.is_none() && !over_card) {continue;}
        let max_scroll = ((computed.content_size().y - computed.size().y)
            * computed.inverse_scale_factor()).max(0.0);
        position.0.y = next_scroll_position(position.0.y, scroll_delta, max_scroll);
    }
}

pub fn send_world_card_scroll(
    mut wheel: MessageReader<MouseWheel>,
    hover_map: Res<HoverMap>,
    keys: Res<ButtonInput<KeyCode>>,
    mut commands: Commands,
) {
    for event in wheel.read() {
        let mut delta = -Vec2::new(event.x, event.y);
        if event.unit == MouseScrollUnit::Line {
            delta *= 40.0;
        }
        if keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]) {
            std::mem::swap(&mut delta.x, &mut delta.y);
        }
        if delta == Vec2::ZERO {
            continue;
        }
        for pointer_map in hover_map.values() {
            for entity in pointer_map.keys().copied() {
                commands.trigger(WorldCardScroll { entity, delta });
            }
        }
    }
}

pub fn handle_world_card_scroll(
    mut scroll: On<WorldCardScroll>,
    mut rail: Query<(&mut ScrollPosition, &Node, &ComputedNode), With<WorldCardRail>>,
) {
    let Ok((mut position, node, computed)) = rail.get_mut(scroll.entity) else {
        return;
    };
    let max_offset = (computed.content_size() - computed.size()) * computed.inverse_scale_factor();
    let delta = &mut scroll.delta;
    if node.overflow.x == OverflowAxis::Scroll && delta.x != 0.0 {
        if (delta.x > 0.0 && position.0.x < max_offset.x) || (delta.x < 0.0 && position.0.x > 0.0) {
            position.0.x = (position.0.x + delta.x).clamp(0.0, max_offset.x);
            delta.x = 0.0;
        }
    }
    if *delta == Vec2::ZERO {
        scroll.propagate(false);
    }
}

#[allow(deprecated)]
pub fn inventory_interactions(
    mouse: Res<ButtonInput<MouseButton>>,
    settings: Res<RuntimeSettings>,
    mut inv_state: ResMut<InventoryState>,
    mut hover_state: ResMut<CreativeHoverState>,
    mut audio: ResMut<AudioState>,
    inv_btns: Query<(&Interaction, &InventorySlotBtn)>,
    equipment_btns: Query<(&Interaction, &EquipmentSlotBtn)>,
    craft_btns: Query<(&Interaction, &CraftGridBtn)>,
    output_btn: Query<&Interaction, With<CraftOutputBtn>>,
    quick_btns: Query<(&Interaction, &QuickCraftBtn)>,
    creative_btns: Query<(&Interaction, &CreativeCatalogBtn)>,
) {
    if !inv_state.open {
        hover_state.hovered_item = None;
        return;
    }
    let right_click = mouse.just_pressed(MouseButton::Right);

    // 1. Inventory slots
    for (interaction, btn) in &inv_btns {
        let left_click =
            *interaction == Interaction::Pressed && mouse.just_pressed(MouseButton::Left);
        let r_click = *interaction == Interaction::Hovered && right_click;
        if left_click || r_click {
            let mut held = inv_state.held.take();
            let mut changed = false;
            if let Some(slot) = inv_state.inventory.slots.get_mut(btn.0) {
                changed = slot.is_some() || held.is_some();
                if left_click {
                    handle_slot_left_click(slot, &mut held);
                } else {
                    handle_slot_right_click(slot, &mut held);
                }
            }
            inv_state.held = held;
            if changed {
                audio.play(Cue::UiClick);
            }
        }
    }

    for (interaction, btn) in &equipment_btns {
        let left_click =
            *interaction == Interaction::Pressed && mouse.just_pressed(MouseButton::Left);
        let r_click = *interaction == Interaction::Hovered && right_click;
        if left_click || r_click {
            let mut held = inv_state.held.take();
            let mut changed = false;
            if let Some(slot) = inv_state.equipment.get_mut(btn.0) {
                changed = slot.is_some() || held.is_some();
                if left_click {
                    handle_slot_left_click(slot, &mut held);
                } else {
                    handle_slot_right_click(slot, &mut held);
                }
            }
            inv_state.held = held;
            if changed {
                audio.play(Cue::UiClick);
            }
        }
    }

    // 2. Crafting grid slots
    for (interaction, btn) in &craft_btns {
        let left_click =
            *interaction == Interaction::Pressed && mouse.just_pressed(MouseButton::Left);
        let r_click = *interaction == Interaction::Hovered && right_click;
        if left_click || r_click {
            let mut held = inv_state.held.take();
            let mut changed = false;
            if let Some(slot) = inv_state.crafting_grid.get_mut(btn.0) {
                changed = slot.is_some() || held.is_some();
                if left_click {
                    handle_slot_left_click(slot, &mut held);
                } else {
                    handle_slot_right_click(slot, &mut held);
                }
            }
            inv_state.held = held;
            if changed {
                audio.play(Cue::UiClick);
            }
        }
    }

    // 3. Crafting output slot
    if let Ok(interaction) = output_btn.single() {
        if *interaction == Interaction::Pressed && mouse.just_pressed(MouseButton::Left) {
            if let Some(recipe_idx) = match_grid(&inv_state.crafting_grid, 2, &inv_state.recipes) {
                let recipe = inv_state.recipes[recipe_idx].clone();
                let mut grid = std::mem::take(&mut inv_state.crafting_grid);
                inv_state.inventory.craft_grid(&mut grid, 2, &recipe);
                inv_state.crafting_grid = grid;
                audio.play(Cue::UiWoodClick);
            }
        }
    }

    // 4. Quick-craft recipe buttons
    for (interaction, btn) in &quick_btns {
        if *interaction == Interaction::Pressed && mouse.just_pressed(MouseButton::Left) {
            if let Some(recipe) = inv_state.recipes.get(btn.0).cloned() {
                if inv_state.inventory.can_craft_from_inventory(&recipe) {
                    inv_state.inventory.craft_from_inventory(&recipe);
                    audio.play(Cue::UiWoodClick);
                }
            }
        }
    }

    // 5. Browse items in both modes; only Creative can take items from the catalog.
    let all = all_creative_items();
    let mut hovered = None;
    for (interaction, btn) in &creative_btns {
        let Some(&item_id) = all.get(btn.0) else {
            continue;
        };
        if *interaction != Interaction::None {
            hovered = Some(item_id);
        }
        let left_click =
            *interaction == Interaction::Pressed && mouse.just_pressed(MouseButton::Left);
        let r_click = *interaction == Interaction::Hovered && right_click;
        if settings.0.creative && left_click {
            let count = if is_single_stack_item(item_id) { 1 } else { 64 };
            inv_state.held = Some(ItemStack {
                id: item_id.to_string(),
                count,
            });
            audio.play(Cue::UiClick);
        } else if settings.0.creative && r_click {
            match &mut inv_state.held {
                Some(h) if h.id == item_id && !is_single_stack_item(item_id) && h.count < 64 => {
                    h.count += 1;
                }
                _ => {
                    inv_state.held = Some(ItemStack {
                        id: item_id.to_string(),
                        count: 1,
                    });
                }
            }
            audio.play(Cue::UiClick);
        }
    }
    hover_state.hovered_item = hovered;
}

fn handle_slot_left_click(slot: &mut Option<ItemStack>, held: &mut Option<ItemStack>) {
    match (slot.take(), held.take()) {
        (None, None) => {}
        (Some(s), None) => *held = Some(s),
        (None, Some(h)) => *slot = Some(h),
        (Some(mut s), Some(mut h)) => {
            if s.id == h.id && !is_single_stack_item(&s.id) && s.count < 64 {
                let move_n = (64 - s.count).min(h.count);
                s.count += move_n;
                h.count -= move_n;
                *slot = Some(s);
                if h.count > 0 {
                    *held = Some(h);
                }
            } else {
                *slot = Some(h);
                *held = Some(s);
            }
        }
    }
}

fn handle_slot_right_click(slot: &mut Option<ItemStack>, held: &mut Option<ItemStack>) {
    match (slot.as_mut(), held.as_mut()) {
        (Some(s), None) => {
            if s.count == 0 {
                return;
            }
            let take = if is_single_stack_item(&s.id) {
                1
            } else {
                (s.count + 1) / 2
            };
            *held = Some(ItemStack {
                id: s.id.clone(),
                count: take,
            });
            s.count -= take;
            if s.count == 0 {
                *slot = None;
            }
        }
        (None, Some(h)) => {
            *slot = Some(ItemStack {
                id: h.id.clone(),
                count: 1,
            });
            h.count -= 1;
            if h.count == 0 {
                *held = None;
            }
        }
        (Some(s), Some(h)) if s.id == h.id && !is_single_stack_item(&s.id) && s.count < 64 => {
            s.count += 1;
            h.count -= 1;
            if h.count == 0 {
                *held = None;
            }
        }
        _ => {}
    }
}

// ---------- HUD & Dynamic Text Refresh ----------

#[derive(SystemParam)]
pub struct HudPanels<'w, 's> {
    mining_bg: Query<'w, 's, &'static mut Node, (With<MiningBarBg>, Without<SlotIcon>)>,
    mining_fill: Query<
        'w,
        's,
        &'static mut Node,
        (
            With<MiningBarFill>,
            Without<MiningBarBg>,
            Without<XpBarFill>,
            Without<SlotIcon>,
        ),
    >,
    xp_fill: Query<
        'w,
        's,
        &'static mut Node,
        (
            With<XpBarFill>,
            Without<MiningBarBg>,
            Without<MiningBarFill>,
            Without<SlotIcon>,
        ),
    >,
    xp_images: Query<
        'w,
        's,
        (&'static XpBarImage, &'static mut ImageNode),
        (
            Without<HeartPip>,
            Without<HungerPip>,
            Without<SlotIcon>,
            Without<StaticItemIcon>,
        ),
    >,
    static_icons: Query<
        'w,
        's,
        (&'static StaticItemIcon, &'static mut ImageNode),
        (
            Without<HeartPip>,
            Without<HungerPip>,
            Without<SlotIcon>,
            Without<XpBarImage>,
            Without<CatalogVirtualIcon>,
        ),
    >,
    hearts: Query<
        'w,
        's,
        (&'static HeartPip, &'static mut ImageNode),
        (
            Without<HungerPip>,
            Without<SlotIcon>,
            Without<XpBarImage>,
            Without<StaticItemIcon>,
        ),
    >,
    hungers: Query<
        'w,
        's,
        (&'static HungerPip, &'static mut ImageNode),
        (
            Without<HeartPip>,
            Without<SlotIcon>,
            Without<XpBarImage>,
            Without<StaticItemIcon>,
        ),
    >,
}

#[derive(SystemParam)]
pub struct HudSlots<'w, 's> {
    hotbar_boxes: Query<
        'w,
        's,
        (
            &'static HotbarSlotUi,
            &'static mut BorderColor,
            &'static mut BackgroundColor,
        ),
        Without<QuickCraftBtn>,
    >,
    quick_btns: Query<
        'w,
        's,
        (&'static QuickCraftBtn, &'static mut BackgroundColor),
        Without<HotbarSlotUi>,
    >,
    slot_icons: Query<
        'w,
        's,
        (&'static SlotIcon, &'static mut ImageNode, &'static mut Node),
        (
            Without<MiningBarBg>,
            Without<MiningBarFill>,
            Without<XpBarFill>,
            Without<HeartPip>,
            Without<HungerPip>,
            Without<XpBarImage>,
            Without<StaticItemIcon>,
        ),
    >,
}

fn set_text_if_changed(text: &mut Mut<Text>, next: &str) {
    if text.0 != next {
        text.0.clear();
        text.0.push_str(next);
    }
}

// Accept Mut<Node>, not &mut Node or &mut Val: obtaining the latter
// before the comparison would already trigger Bevy change detection.
fn set_width_if_changed(node: &mut Mut<Node>, next: Val) {
    if node.width != next { node.width = next; }
}
fn set_right_if_changed(node: &mut Mut<Node>, next: Val) {
    if node.right != next { node.right = next; }
}
fn set_max_height_if_changed(node: &mut Mut<Node>, next: Val) {
    if node.max_height != next { node.max_height = next; }
}

fn set_display_if_changed(node: &mut Mut<Node>, next: Display) {
    if node.display != next {
        node.display = next;
    }
}

fn set_bg_if_changed(bg: &mut Mut<BackgroundColor>, next: Color) {
    if bg.0 != next {
        bg.0 = next;
    }
}

fn set_border_if_changed(border: &mut Mut<BorderColor>, next: Color) {
    if **border != BorderColor::all(next) {
        **border = BorderColor::all(next);
    }
}

#[derive(SystemParam)]
pub struct HudReadContext<'w, 's> {
    mc_ui: Res<'w, crate::ui_mc::McUiState>,
    settings: Res<'w, RuntimeSettings>,
    session: Res<'w, GameSession>,
    menu: Res<'w, MenuState>,
    world: Res<'w, WorldState>,
    day_time: Res<'w, DayTime>,
    shader_state: Res<'w, ShaderPackState>,
    pack: Res<'w, ResourcePack>,
    mods: Res<'w, ModManager>,
    inv_state: Res<'w, InventoryState>,
    audio: Res<'w, AudioState>,
    benchmark: Res<'w, crate::benchmark::BenchmarkState>,
    player_query: Query<'w, 's, (&'static Transform, &'static Player)>,
    primary_monitor:
        Query<'w, 's, &'static bevy::window::Monitor, With<bevy::window::PrimaryMonitor>>,
}

#[derive(SystemParam)]
pub struct DebugStatsParams<'w, 's> {
    diagnostics: Option<Res<'w, DiagnosticsStore>>,
    update_wall_time: Res<'w, UpdateWallTime>,
    primary_window: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    sys_info: Option<Res<'w, SystemInfo>>,
    render_device: Option<Res<'w, RenderDevice>>,
    adapter_info: Option<Res<'w, RenderAdapterInfo>>,
    streamer: Option<Res<'w, ChunkStreamer>>,
    chunk_entities: Option<Res<'w, crate::ChunkEntityMap>>,
    visible_chunks: Query<'w, 's, &'static ViewVisibility, With<ChunkMesh>>,
    visible_water: Query<'w, 's, &'static ViewVisibility, With<ChunkWaterMesh>>,
}

#[allow(clippy::too_many_arguments)]
pub fn refresh_hud(
    time: Res<Time<Real>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut fps_tracker: ResMut<FpsTracker>,
    mut cpu_threads: ResMut<CpuThreadTracker>,
    mut gpu_telemetry: ResMut<GpuTelemetry>,
    ctx: HudReadContext,
    debug: DebugStatsParams,
    hover_state: Res<CreativeHoverState>,
    icons: Res<ItemIconAssets>,
    hud_sprites: Res<HudSpriteAssets>,
    mut texts: Query<(&DynamicText, &mut Text, Option<&mut TextColor>)>,
    mut advanced_stats_panel: Query<
        (&mut Node, &mut Visibility),
        (
            With<AdvancedStatsOverlay>,
            Without<PhotoModeHud>,
            Without<MiningBarBg>,
            Without<MiningBarFill>,
            Without<XpBarFill>,
            Without<SlotIcon>,
        ),
    >,
    mut panels: HudPanels,
    mut slots: HudSlots,
) {
    let _cpu_span = crate::cpu_profile::span("refresh_hud");
    let HudReadContext {
        mc_ui,
        settings,
        session,
        menu,
        world,
        day_time,
        shader_state,
        pack,
        mods,
        inv_state,
        audio,
        benchmark,
        player_query,
        primary_monitor,
    } = ctx;
    let primary_monitor = primary_monitor.iter().next();
    const FPS_AVERAGE_WINDOW_SECS: f64 = 10.0;
    let frame_delta = time.delta_secs().max(0.0) as f64;
    fps_tracker.rolling_frame_times.push_back(frame_delta);
    fps_tracker.rolling_elapsed_secs += frame_delta;
    while fps_tracker.rolling_elapsed_secs > FPS_AVERAGE_WINDOW_SECS
        && fps_tracker.rolling_frame_times.len() > 1
    {
        if let Some(oldest) = fps_tracker.rolling_frame_times.pop_front() {
            fps_tracker.rolling_elapsed_secs -= oldest;
        }
    }
    if fps_tracker.rolling_elapsed_secs > 0.0 {
        fps_tracker.rolling_avg_fps =
            (fps_tracker.rolling_frame_times.len() as f64 / fps_tracker.rolling_elapsed_secs)
                as f32;
    }

    fps_tracker.elapsed += frame_delta as f32;
    fps_tracker.frames += 1;
    if fps_tracker.elapsed >= 0.4 {
        fps_tracker.displayed_fps = fps_tracker.frames as f32 / fps_tracker.elapsed;
        fps_tracker.elapsed = 0.0;
        fps_tracker.frames = 0;
    }
    let f3_available = session.screen == AppScreen::Playing
        && !session.editing_name
        && !session.editing_seed
        && !benchmark.is_active();
    update_f3_overlay(
        &mut fps_tracker,
        f3_available,
        keys.pressed(KeyCode::F3),
        keys.just_released(KeyCode::F3),
        time.delta_secs(),
    );
    let benchmark_active = benchmark.is_active();
    let advanced_stats_open = (benchmark_active || (f3_available && fps_tracker.performance_open))
        && !session.returning_to_title
        && !session.thumbnail_capture_requested
        && !session.thumbnail_capture_in_flight
        && !session.photo_mode_active;
    if let Ok((mut node, mut visibility)) = advanced_stats_panel.single_mut() {
        visibility.set_if_neq(if advanced_stats_open {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
        let display = if advanced_stats_open { Display::Flex } else { Display::None };
        set_display_if_changed(&mut node, display);
        let max_width = Val::Percent(if benchmark_active { 62.0 } else { 90.0 });
        if node.max_width != max_width {
            node.max_width = max_width;
        }
    }
    if advanced_stats_open && keys.just_pressed(KeyCode::F4) {
        fps_tracker.hide_core_usage = !fps_tracker.hide_core_usage;
        fps_tracker.hud_text_refresh = 0.0;
    }
    if advanced_stats_open {
        let frame_ms = time.delta_secs_f64() * 1000.0;
        if frame_ms > 0.0 && frame_ms.is_finite() {
            if fps_tracker.performance_frames_ms.len() == PERF_FRAME_HISTORY {
                fps_tracker.performance_frames_ms.pop_front();
            }
            fps_tracker.performance_frames_ms.push_back(frame_ms);
        }
    } else {
        fps_tracker.performance_frames_ms.clear();
        fps_tracker.performance_fps_history.clear();
        fps_tracker.performance_cpu_history.clear();
        fps_tracker.performance_gpu_history.clear();
        fps_tracker.performance_chart_elapsed = 0.0;
    }

    if advanced_stats_open {
        fps_tracker.performance_chart_elapsed += time.delta_secs();
        if fps_tracker.performance_chart_elapsed >= 0.5 {
            fps_tracker.performance_chart_elapsed %= 0.5;
            let fps_sample = fps_tracker.displayed_fps as f64;
            push_bounded_sample(
                &mut fps_tracker.performance_fps_history,
                fps_sample,
                PERF_CHART_HISTORY,
            );
            if let Some(value) = debug
                .diagnostics
                .as_deref()
                .and_then(|store| store.get(&SystemInformationDiagnosticsPlugin::PROCESS_CPU_USAGE))
                .and_then(|diagnostic| diagnostic.smoothed())
            {
                push_bounded_sample(&mut fps_tracker.performance_cpu_history, value, PERF_CHART_HISTORY);
            }
            if let Some(value) = gpu_telemetry.metrics().busy_percent {
                push_bounded_sample(&mut fps_tracker.performance_gpu_history, value as f64, PERF_CHART_HISTORY);
            }
        }
    }

    if advanced_stats_open || benchmark.is_active() {
        cpu_threads.poll_process_cpu_time(time.delta_secs());
    } else {
        cpu_threads.reset_process_cpu_sampling();
    }

    if advanced_stats_open {
        cpu_threads.poll_elapsed += time.delta_secs();
        if cpu_threads.poll_elapsed >= 1.0 {
            cpu_threads.poll_elapsed %= 1.0;
            cpu_threads
                .system
                .refresh_cpu_specifics(sysinfo::CpuRefreshKind::nothing().with_cpu_usage());
            if cpu_threads.samples_seen > 0 {
                cpu_threads.usage_percent = cpu_threads
                    .system
                    .cpus()
                    .iter()
                    .map(|cpu| cpu.cpu_usage())
                    .collect();
            }
            cpu_threads.samples_seen = cpu_threads.samples_seen.saturating_add(1);
        }
    }

    if session.screen == AppScreen::Playing && (advanced_stats_open || benchmark.is_active())
    {
        gpu_telemetry.poll_if_due(time.delta_secs());
        fps_tracker.vram_poll_elapsed += time.delta_secs();
        if fps_tracker.vram_poll_elapsed >= VRAM_POLL_SECONDS {
            fps_tracker.vram_poll_elapsed = 0.0;
            if let Some(dev) = debug.render_device.as_deref() {
                if let Some(report) = dev.wgpu_device().generate_allocator_report() {
                    fps_tracker.cached_vram_alloc_bytes = Some(report.total_allocated_bytes);
                    fps_tracker.cached_vram_reserved_bytes = Some(report.total_reserved_bytes);
                } else {
                    fps_tracker.cached_vram_alloc_bytes = None;
                    fps_tracker.cached_vram_reserved_bytes = None;
                }
            }
        }
    }
    let fps = fps_tracker.displayed_fps;
    let refresh_debug_text = session.screen == AppScreen::Playing && {
        fps_tracker.hud_text_refresh -= time.delta_secs();
        if fps_tracker.hud_text_refresh <= 0.0 {
            fps_tracker.hud_text_refresh = if advanced_stats_open { 0.25 } else { 0.1 };
            true
        } else {
            false
        }
    };
    let lang = settings.0.ui_language();

    let Ok((transform, player)) = player_query.single() else {
        return;
    };

    // Prepare slot lookup once per frame
    let craft_output: Option<ItemStack> = if session.screen == AppScreen::Playing && inv_state.open
    {
        match_grid(&inv_state.crafting_grid, 2, &inv_state.recipes)
            .map(|idx| inv_state.recipes[idx].output.clone())
    } else {
        None
    };

    let lookup_slot = |kind: SlotKind| -> Option<ItemStack> {
        match kind {
            SlotKind::Hotbar(i) | SlotKind::Inventory(i) => {
                inv_state.inventory.slots.get(i).and_then(Clone::clone)
            }
            SlotKind::Equipment(i) => inv_state.equipment.get(i).and_then(Clone::clone),
            SlotKind::CraftGrid(i) => inv_state.crafting_grid.get(i).and_then(Clone::clone),
            SlotKind::CraftOutput => craft_output.clone(),
        }
    };

    // Active settings (draft inside Options, runtime elsewhere)
    let opt_view: &GameSettings = menu.draft_settings.as_ref().unwrap_or(&settings.0);
    let opt_lang = opt_view.ui_language();
    let effective_lang = if menu.options_open { opt_lang } else { lang };

    // Modern panels also contain OptionValue nodes. Refresh immediately on
    // opening either UI; do not allocate option strings during normal gameplay.
    let options_visible = menu.options_open || mc_ui.panel.is_some();
    // Update all DynamicText nodes in a single query pass
    for (tag, mut text, text_color) in &mut texts {
        if !options_visible && matches!(*tag,
            DynamicText::OptionValue(_) | DynamicText::OptionImpact(_)
            | DynamicText::GraphicsChunkStatus | DynamicText::GraphicsSolariMode
            | DynamicText::OptionsRestartNotice | DynamicText::UpscalingFooter
        ) {
            continue;
        }
        match *tag {
            DynamicText::HudInfo => {
                if session.screen != AppScreen::Playing {
                    continue;
                }
                if advanced_stats_open {
                    continue;
                }
                if !refresh_debug_text {
                    continue;
                }
                if fps_tracker.debug_open {
                    let frame_ms = time.delta_secs_f64() * 1000.0;
                    let block_x = transform.translation.x.floor() as i32;
                    let block_y = transform.translation.y.floor() as i32;
                    let block_z = transform.translation.z.floor() as i32;
                    let chunk_x = block_x.div_euclid(16);
                    let chunk_z = block_z.div_euclid(16);
                    let output = debug.primary_window.single().map_or_else(
                        |_| "N/A".to_string(),
                        |window| format!("{}x{}", window.physical_width(), window.physical_height()),
                    );
                    let fsr = if settings.0.fsr_mode_enum() == crate::settings::FsrMode::Off {
                        "Off".to_string()
                    } else {
                        format!("{} {}", settings.0.fsr_mode_enum().short_label(), settings.0.fsr_version_enum().label())
                    };
                    let shaders = if settings.0.render_engine_mode().uses_raytracing() {
                        "RT - shaders"
                    } else if settings.0.active_shader_effects() == 0 {
                        "Off"
                    } else {
                        shader_state.profile.as_str()
                    };
                    let next = format!(
                        "PALMBEACHCRAFT  /  GAME STATS\n\
                         FPS  {:.0}  |  AVG 10s  {:.0}\n\
                         FRAME  {:.2} ms  |  CAP  {}\n\
                         OUTPUT  {}  |  FSR  {}  |  SHADERS  {}\n\
                         XYZ  {:.1} / {:.1} / {:.1}\n\
                         BLOCK  {}, {}, {}  |  CHUNK  {}, {}\n\
                         CHUNKS  {} loaded",
                        fps,
                        fps_tracker.rolling_avg_fps,
                        frame_ms,
                        settings.0.frame_limit_label(),
                        output,
                        fsr,
                        shaders,
                        transform.translation.x,
                        transform.translation.y,
                        transform.translation.z,
                        block_x,
                        block_y,
                        block_z,
                        chunk_x,
                        chunk_z,
                        world.0.loaded.len(),
                    );
                    set_text_if_changed(&mut text, &next);
                } else {
                    set_text_if_changed(&mut text, "");
                }
            }
            DynamicText::VillageInfo => {
                if session.screen != AppScreen::Playing {
                    continue;
                }
                // Wioska/struktura pod graczem + jej właściciel (pasek u góry).
                let wx = transform.translation.x.floor() as i32;
                let wz = transform.translation.z.floor() as i32;
                let label = match crate::world::structure_at(world.0.seed, wx, wz) {
                    Some(inst) => {
                        let owner = world.0.structure_owner(&inst);
                        let name = crate::world::structure_name(world.0.seed, &inst);
                        if owner == crate::world::StructureOwner::Player {
                            format!("{name} • Pan wioski: {}", owner.name())
                        } else {
                            format!("{name} • Właściciel: {}", owner.name())
                        }
                    }
                    None => String::new(),
                };
                set_text_if_changed(&mut text, &label);
            }
            DynamicText::HotbarLabel => {
                if session.screen != AppScreen::Playing {
                    continue;
                }
                let next = match inv_state.inventory.selected_item() {
                    Some(stack) => display_name(&stack.id),
                    None => tr(lang, "Empty Hand", "Pusta reka").to_string(),
                };
                set_text_if_changed(&mut text, &next);
            }
            DynamicText::XpLevel => {
                if session.screen != AppScreen::Playing {
                    continue;
                }
                let next = if player.xp_level > 0 {
                    player.xp_level.to_string()
                } else {
                    String::new()
                };
                set_text_if_changed(&mut text, &next);
            }
            DynamicText::HeldItem => {
                if !inv_state.open {
                    continue;
                }
                let next = match &inv_state.held {
                    Some(s) => format!(
                        "{}: {} x{}",
                        tr(lang, "Holding", "Trzymasz"),
                        display_name(&s.id),
                        s.count
                    ),
                    None => tr(
                        lang,
                        "Click slot to move items",
                        "Kliknij slot aby przeniesc",
                    )
                    .into(),
                };
                set_text_if_changed(&mut text, &next);
            }
            DynamicText::CreativeHover => {
                if !inv_state.open {
                    continue;
                }
                let next = match hover_state.hovered_item {
                    Some(id) => catalog_item_description(id, &inv_state.recipes),
                    None => tr(lang, "Hover an item to inspect", "Najedz na przedmiot").to_string(),
                };
                set_text_if_changed(&mut text, &next);
            }
            DynamicText::InventoryTabLabel(tab) => {
                let (english, polish) = match tab {
                    InventoryTab::Quests => ("Quests", "Zadania"),
                    InventoryTab::Party => ("Party", "Druzyna"),
                    InventoryTab::Achievements => ("Achievements", "Osiagniecia"),
                };
                set_text_if_changed(&mut text, tr(effective_lang, english, polish));
            }
            DynamicText::CatalogCategoryLabel(category) => {
                let (english, polish) = match category {
                    CatalogCategory::All => ("All", "Wszystko"),
                    CatalogCategory::Blocks => ("Blocks", "Bloki"),
                    CatalogCategory::Tools => ("Tools", "Narzedzia"),
                    CatalogCategory::Weapons => ("Weapons", "Bron"),
                    CatalogCategory::Armor => ("Armor", "Zbroja"),
                    CatalogCategory::Food => ("Food", "Jedzenie"),
                };
                set_text_if_changed(&mut text, tr(effective_lang, english, polish));
            }
            DynamicText::SlotCount(kind) => {
                if session.screen != AppScreen::Playing
                    || (!inv_state.open && !matches!(kind, SlotKind::Hotbar(_)))
                {
                    continue;
                }
                if let Some(stack) = lookup_slot(kind) {
                    if stack.count > 1 {
                        let s = stack.count.to_string();
                        set_text_if_changed(&mut text, &s);
                    } else if !text.0.is_empty() {
                        text.0.clear();
                    }
                } else if !text.0.is_empty() {
                    text.0.clear();
                }
            }
            DynamicText::QuickCraftLabel(_) => {}
            DynamicText::LoadingPhase => {}
            DynamicText::UpscalingFooter => {
                let mode = settings.0.fsr_mode_enum();
                let backend = crate::render_engine::fsr::selection_backend_label(settings.0.fsr_version_enum());
                let eng = crate::render_engine::active_mode().as_str();
                let next = if mode == crate::settings::FsrMode::Off {
                    format!("Engine: {eng} | Upscaling: Off")
                } else {
                    format!(
                        "Engine: {eng} | selected {} | active {backend} ({})",
                        settings.0.fsr_version_enum().label(), mode.short_label()
                    )
                };
                set_text_if_changed(&mut text, &next);
            }
            DynamicText::SingleplayerStatus => {
                set_text_if_changed(&mut text, &session.status_message);
            }
            DynamicText::CreateWorldName => {
                let next = if session.editing_name {
                    format!("{}_  (type)", session.new_world_name)
                } else {
                    session.new_world_name.clone()
                };
                set_text_if_changed(&mut text, &next);
            }
            DynamicText::CreateWorldSeed => {
                let next = if session.editing_seed {
                    format!("{}_  (type)", session.new_world_seed)
                } else {
                    session.new_world_seed.clone()
                };
                set_text_if_changed(&mut text, &next);
            }
            DynamicText::CreateWorldMode => {
                let next = if session.new_world_creative {
                    "Creative"
                } else {
                    "Survival"
                };
                set_text_if_changed(&mut text, next);
            }
            DynamicText::NoticeTitle => {
                let next = tr(
                    lang,
                    "PalmBeachCraft - Multiplayer",
                    "PalmBeachCraft - Tryb wieloosobowy",
                );
                set_text_if_changed(&mut text, next);
            }
            DynamicText::NoticeBody => {
                let next = tr(
                    lang,
                    "Host a world or connect to a server (IP:port). Default port: 21370.",
                    "Hostuj swiat lub polacz sie z serwerem (IP:port). Domyslny port: 21370.",
                );
                set_text_if_changed(&mut text, next);
            }
            DynamicText::ServerAddress => {
                let next = if session.editing_server_address {
                    format!("{}_  (type)", session.server_address)
                } else {
                    session.server_address.clone()
                };
                set_text_if_changed(&mut text, &next);
            }
            DynamicText::ServerWorldName => {
                let next = if session.editing_server_world {
                    format!("{}_  (type)", session.server_world_name)
                } else {
                    session.server_world_name.clone()
                };
                set_text_if_changed(&mut text, &next);
            }
            DynamicText::MultiplayerStatus => {
                set_text_if_changed(&mut text, &session.status_message);
            }
            DynamicText::ModsPageList => {
                if session.screen != AppScreen::MainMenu || session.menu_page != MainMenuPage::Mods
                {
                    continue;
                }
                let next = if mods.mods.is_empty() {
                    tr(
                        lang,
                        "No mods installed yet.\nPlace custom voxel mods into the ./mods folder and click Reload.",
                        "Brak zainstalowanych modow.\nUmiesc wlasne mody w folderze ./mods i kliknij Przeladuj.",
                    )
                    .to_string()
                } else {
                    let mut out = String::new();
                    for (idx, m) in mods.mods.iter().enumerate() {
                        let st = if m.manifest.enabled {
                            "ENABLED"
                        } else {
                            "DISABLED"
                        };
                        out.push_str(&format!(
                            "{}. {} v{} [{}]\n",
                            idx + 1,
                            m.manifest.name,
                            m.manifest.version,
                            st
                        ));
                    }
                    out
                };
                set_text_if_changed(&mut text, &next);
            }
            DynamicText::BenchmarkStatus => {
                set_text_if_changed(&mut text, &benchmark.status);
            }
            DynamicText::AdvancedStats => {
                if !advanced_stats_open || !refresh_debug_text {
                    continue;
                }
                let next = build_advanced_stats_text(
                    &settings.0,
                    &shader_state,
                    primary_monitor,
                    debug.primary_window.single().ok(),
                    &fps_tracker.performance_frames_ms,
                    &fps_tracker.performance_fps_history,
                    &fps_tracker.performance_cpu_history,
                    &fps_tracker.performance_gpu_history,
                    debug.update_wall_time.last_ms,
                    debug.streamer.as_deref(),
                    debug.chunk_entities.as_deref(),
                    benchmark_active,
                    debug.diagnostics.as_deref(),
                    debug.sys_info.as_deref(),
                    debug.adapter_info.as_deref(),
                    &cpu_threads.usage_percent,
                    !fps_tracker.hide_core_usage,
                    cpu_threads.cpu_work_ms_per_frame(),
                    gpu_telemetry.metrics(),
                    fps_tracker.cached_vram_alloc_bytes,
                    fps_tracker.cached_vram_reserved_bytes,
                );
                set_text_if_changed(&mut text, &next);
            }
            DynamicText::GraphicsChunkStatus => {
                let requested = i32::from(settings.0.render_distance);
                let effective = debug.chunk_entities.as_deref()
                    .map(|chunks| chunks.last_evict_radius)
                    .filter(|&radius| radius > 0 && radius < requested);
                let range = match effective.filter(|_| session.screen == AppScreen::Playing) {
                    Some(radius) => format!("{radius}/{requested}"),
                    None => requested.to_string(),
                };
                let mut chunks = format!("{}: {range}", tr(opt_lang, "Current range", "Aktualny zasięg"));
                if session.screen == AppScreen::Playing {
                    chunks.push_str(&format!(" | {}: {}", tr(opt_lang, "Loaded chunks", "Wczytane chunki"), world.0.loaded.len()));
                }
                set_text_if_changed(&mut text, &chunks);
            }
            DynamicText::GraphicsSolariMode => {
                set_text_if_changed(&mut text, opt_view.render_engine_mode().label_localized(opt_lang));
            }
            DynamicText::OptionsRestartNotice => {
                let api_changed = opt_view.graphics_api != settings.0.graphics_api;
                let rt_wanted = opt_view.any_rt_requested();
                let hw_rt_ok = crate::render_engine::rt_hardware_supported();
                let fsr_off = opt_view.fsr_mode_enum() == crate::settings::FsrMode::Off;
                let (output_width, output_height) = if opt_view.fullscreen {
                    primary_monitor
                        .map(|monitor| (monitor.physical_width, monitor.physical_height))
                        .unwrap_or((opt_view.window_width, opt_view.window_height))
                } else {
                    (opt_view.window_width, opt_view.window_height)
                };
                let is_4k_output = is_4k_output(output_width, output_height);
                let next = if api_changed || menu.restart_notice {
                    tr(
                        opt_lang,
                        "Note: Graphics API changes take effect after restarting the game.",
                        "Uwaga: zmiana Graphics API zadziala po restarcie gry.",
                    )
                } else if rt_wanted && !hw_rt_ok {
                    tr(
                        opt_lang,
                        "Note: Hardware RT requires Vulkan or DX12 on a ray-query capable GPU (restart if changing API).",
                        "Uwaga: Sprzetowe RT wymaga Vulkan lub DX12 na karcie z obsluga ray-query (zrestartuj po zmianie API).",
                    )
                } else if rt_wanted && fsr_off {
                    tr(
                        opt_lang,
                        "RT/PT: native resolution, FSR Off. Upscaling is optional; compare frame times.",
                        "RT/PT: natywna rozdzielczosc, FSR Off. Upscaling jest opcjonalny; porownaj czasy klatek.",
                    )
                } else if rt_wanted {
                    tr(
                        opt_lang,
                        "RT/PT: PalmBeachFSR active (optional).",
                        "RT/PT: PalmBeachFSR aktywne (opcjonalne).",
                    )
                } else if fsr_off && is_4k_output {
                    tr(
                        opt_lang,
                        "Tip: at 4K, PalmBeachFSR (Quality) cuts VRAM use ~2x and boosts FPS a lot.",
                        "Wskazowka: w 4K PalmBeachFSR (Quality) o polowe ogranicza VRAM i mocno zwieksza FPS.",
                    )
                } else {
                    tr(
                        opt_lang,
                        "Tip: LMB cycles forward, RMB cycles backward.",
                        "Wskazowka: LPM przelacza w przod, PPM w tyl.",
                    )
                };
                set_text_if_changed(&mut text, next);
            }
            DynamicText::OptionValue(id) => {
                let next = format_option_label(
                    id,
                    opt_view,
                    &pack,
                    &shader_state,
                    &day_time,
                    &audio,
                    primary_monitor,
                );
                set_text_if_changed(&mut text, &next);
            }
            DynamicText::OptionImpact(id) => {
                let disabled = option_disabled_reason(id, opt_view).is_some();
                if disabled {
                    set_text_if_changed(&mut text, "");
                } else if let Some((badge, color)) = option_impact_badge(id, opt_view, &shader_state) {
                    set_text_if_changed(&mut text, badge);
                    if let Some(mut tc) = text_color {
                        if tc.0 != color {
                            tc.0 = color;
                        }
                    }
                } else {
                    set_text_if_changed(&mut text, "");
                }
            }
            DynamicText::TranslatedLabel(key) => {
                let next = translate_label(key, effective_lang);
                set_text_if_changed(&mut text, next);
            }
            DynamicText::StoneLabel { key, .. } => {
                let next = translate_stone_key(
                    key,
                    effective_lang,
                    opt_view.render_engine_mode().uses_raytracing(),
                );
                set_text_if_changed(&mut text, next);
            }
        }
    }

    if session.screen != AppScreen::Playing {
        return;
    }

    // Update textured Hearts (10 pips) & Hunger (10 pips)
    for (pip, mut img) in &mut panels.hearts {
        let thresh_full = (pip.0 as f32 + 1.0) * 2.0;
        let thresh_half = thresh_full - 1.0;
        let target = if player.health >= thresh_full {
            &hud_sprites.heart_full
        } else if player.health >= thresh_half {
            &hud_sprites.heart_half
        } else {
            &hud_sprites.heart_empty
        };
        if img.image != *target {
            img.image = target.clone();
        }
    }
    for (pip, mut img) in &mut panels.hungers {
        let thresh_full = (pip.0 as f32 + 1.0) * 2.0;
        let thresh_half = thresh_full - 1.0;
        let target = if player.hunger >= thresh_full {
            &hud_sprites.food_full
        } else if player.hunger >= thresh_half {
            &hud_sprites.food_half
        } else {
            &hud_sprites.food_empty
        };
        if img.image != *target {
            img.image = target.clone();
        }
    }

    // Update XP bar textures & width
    for (xp_img, mut img) in &mut panels.xp_images {
        let target = if xp_img.0 {
            &hud_sprites.xp_fill
        } else {
            &hud_sprites.xp_bg
        };
        if img.image != *target {
            img.image = target.clone();
        }
    }
    if icons.is_changed() {
        for (static_icon, mut img) in &mut panels.static_icons {
            if let Some(handle) = icons.icons.get(&static_icon.0) {
                if img.image != *handle {
                    img.image = handle.clone();
                }
            }
        }
    }
    if let Ok(mut xp_node) = panels.xp_fill.single_mut() {
        let pct = (player.xp_progress.clamp(0.0, 1.0)) * 100.0;
        set_width_if_changed(&mut xp_node, Val::Percent(pct));
    }

    // Mining bar
    let mining_active = player.mining > 0.01 && !menu.open && !menu.options_open && !inv_state.open;
    if let Ok(mut bg) = panels.mining_bg.single_mut() {
        set_display_if_changed(
            &mut bg,
            if mining_active {
                Display::Flex
            } else {
                Display::None
            },
        );
    }
    if mining_active {
        if let Ok(mut fill) = panels.mining_fill.single_mut() {
            fill.width = Val::Percent((player.mining.clamp(0.0, 1.0)) * 100.0);
        }
    }

    // Hotbar selection highlight
    for (slot_ui, mut border, mut bg) in &mut slots.hotbar_boxes {
        if slot_ui.0 == inv_state.inventory.hotbar {
            set_border_if_changed(&mut border, Color::WHITE);
            set_bg_if_changed(&mut bg, Color::srgb(0.32, 0.36, 0.44));
        } else {
            set_border_if_changed(&mut border, Color::srgb(0.35, 0.39, 0.46));
            set_bg_if_changed(&mut bg, Color::srgb(0.18, 0.2, 0.25));
        }
    }

    // Update visible slot icons
    for (slot_icon, mut img_node, mut node) in &mut slots.slot_icons {
        if !inv_state.open && !matches!(slot_icon.0, SlotKind::Hotbar(_)) {
            continue;
        }
        if let Some(stack) = lookup_slot(slot_icon.0) {
            if let Some(handle) = icons.icons.get(&stack.id) {
                if img_node.image != *handle {
                    img_node.image = handle.clone();
                }
                set_display_if_changed(&mut node, Display::Flex);
            } else {
                set_display_if_changed(&mut node, Display::None);
            }
        } else {
            set_display_if_changed(&mut node, Display::None);
        }
    }

    if inv_state.open {
        for (qc_btn, mut bg) in &mut slots.quick_btns {
            let can = inv_state
                .recipes
                .get(qc_btn.0)
                .is_some_and(|r| inv_state.inventory.can_craft_from_inventory(r));
            let col = if can {
                rgb_u8(62, 124, 72)
            } else {
                rgb_u8(122, 122, 126)
            };
            set_bg_if_changed(&mut bg, col);
        }
    }
}

fn option_impact_badge(
    id: OptionId,
    s: &GameSettings,
    shader_state: &ShaderPackState,
) -> Option<(&'static str, Color)> {
    const RED: Color = Color::srgb(0.95, 0.34, 0.34);
    const GREEN: Color = Color::srgb(0.36, 0.88, 0.42);
    const GRAY: Color = Color::srgb(0.78, 0.80, 0.84);
    const BLACK: Color = Color::srgb(0.08, 0.08, 0.08);
    use crate::settings::{FsrMode, RenderEngineMode, ShadowBudget, ShaderEffect as E};
    let shaders_on = s.shaders_enabled && shader_state.enabled;
    let sq = s.solari_quality(s.render_engine_mode());

    // Specjalny tag dla najmocniejszego presetu Solari — zamiast [---] dajemy [BOSS] na czarno (ASCII zamiast emoji 💀)
    if id == OptionId::SolariPreset && sq.preset == 3 {
        return Some(("[BOSS]", BLACK));
    }

    // Tylko opcje graficzne / wydajnościowe dostają odznakę.
    // Audio, sterowanie, świat – nie pokazujemy badge, żeby nie mylić niedzielnego gracza.
    let is_non_graphics = matches!(
        id,
        OptionId::Sound
            | OptionId::MasterVolume
            | OptionId::MusicEnabled
            | OptionId::MusicVolume
            | OptionId::SfxVolume
            | OptionId::AmbientVolume
            | OptionId::MusicAlbum
            | OptionId::NextTrack
            | OptionId::GameMode
            | OptionId::Language
            | OptionId::DaySpeed
            | OptionId::ResourcePack
            | OptionId::DeferChunkUpdates
            | OptionId::ChunkThreads
    );
    if is_non_graphics {
        return None;
    }

    let score: i8 = match id {
        OptionId::RenderEngine => match s.render_engine_mode() {
            RenderEngineMode::UltraPerformance => 3, // Compatibility — najlżejszy
            RenderEngineMode::Raster => 0,           // Future+
            RenderEngineMode::Raytracing => {
                // Max preset = Pathtracing Overdrive
                if s.solari_quality(s.render_engine_mode()).preset == 3 { -3 } else { -2 }
            },
            RenderEngineMode::Pathtracing => -3,
            RenderEngineMode::Overdrive => -4,
        },
        OptionId::Fsr => match s.fsr_mode_enum() {
            FsrMode::Off => 0,
            FsrMode::NativeAa => -1,
            FsrMode::UltraQuality => 1,
            FsrMode::Quality => 1,
            FsrMode::Balanced => 2,
            FsrMode::Performance | FsrMode::UltraPerformance => 3,
        },
        OptionId::FsrVersion => match s.fsr_version_enum() {
            crate::settings::FsrVersion::V1 => 2,
            crate::settings::FsrVersion::V2 => 0,
            crate::settings::FsrVersion::V3 => -1,
            crate::settings::FsrVersion::V4 => -2,
        },
        OptionId::GraphicsApi => 0,
        OptionId::Resolution => {
            // Mniejsza rozdzielczość = więcej FPS (lżejsze), większa = mniej FPS
            let presets = crate::settings::RESOLUTION_PRESETS;
            let baseline = presets.iter().position(|&r| r == (1920, 1080)).unwrap_or(3);
            if let Some(idx) = presets.iter().position(|&r| r == (s.window_width, s.window_height)) {
                if idx < baseline { 1 } else if idx == baseline { 0 } else { -1 }
            } else {
                // Niestandardowa rozdzielczość: porównaj piksele do 1920x1080
                let pixels = s.window_width as u64 * s.window_height as u64;
                let base_pixels = 1920u64 * 1080;
                if pixels < base_pixels { 1 } else if pixels == base_pixels { 0 } else { -1 }
            }
        }
        OptionId::DisplayMode => 0,
        OptionId::ShaderProfile => {
            match crate::shader_pack::ShaderProfile::from_str(&s.shader_profile) {
                crate::shader_pack::ShaderProfile::Low => 2,
                crate::shader_pack::ShaderProfile::Medium => 0,
                crate::shader_pack::ShaderProfile::High => -1,
                crate::shader_pack::ShaderProfile::Ultra => -2,
            }
        }
        OptionId::PostProcessPreset => match s.anti_aliasing.to_ascii_lowercase().as_str() {
            "off" => 1,
            "smaa" => -1,
            "taa" => -1,
            _ => 0,
        },
        OptionId::ShadowBudget => match s.shadow_budget {
            ShadowBudget::Near => 2,
            ShadowBudget::Compact => 1,
            ShadowBudget::Profile => -2,
        },
        OptionId::Shadows => if s.shadows_enabled { -1 } else { 2 },
        OptionId::Bloom => if s.bloom_enabled { -1 } else { 1 },
        OptionId::MotionBlur => if s.motion_blur_mode() != crate::settings::MotionBlurMode::Off { -1 } else { 1 },
        OptionId::FrameLimit => match s.frame_limit_mode() {
            crate::settings::FrameLimit::VSync => -1,
            crate::settings::FrameLimit::Unlimited => 1,
            _ => 0,
        },
        OptionId::TerrainLighting => if crate::render_engine::lightweight_terrain_for(s) { 2 } else { -1 },
        OptionId::RainDensity => match s.rain_density {
            0 | 50 => 2,
            100 => 1,
            150 => 0,
            _ => -1,
        },
        OptionId::StormDarkening => 0,
        OptionId::AmbientLight => 0,
        OptionId::Gamma => 0,
        OptionId::PbrFormat => 0,
        OptionId::RtFx(RtFxOption::Bloom) => if s.rt_fx_bloom_enabled { -1 } else { 1 },
        OptionId::RtFx(RtFxOption::BloomStrength) => if s.rt_fx_bloom_strength > 5 { -1 } else { 0 },
        OptionId::RtFx(RtFxOption::DepthOfField) => if s.rt_fx_dof_enabled { -2 } else { 1 },
        OptionId::RtFx(RtFxOption::Tonemapper | RtFxOption::FocusDistance | RtFxOption::ColorGrade) => 0,
        OptionId::ChunkUpdateLimit => match s.chunk_update_limit {
            1 => 1,
            2 => 0,
            4 => -1,
            6 => -2,
            8 => -3,
            _ => 0,
        },
        OptionId::ObjectShadowDistance => match s.object_shadow_distance {
            0 => 1,
            24 => 1,
            48 => 0,
            72 => -1,
            96 => -2,
            _ => 0,
        },
        OptionId::ObjectLodDistance => match s.object_lod_distance {
            24 => 2,
            48 => 1,
            72 => 0,
            96 => -1,
            0 => -2,
            _ => 0,
        },
        OptionId::RenderDistance => {
            if s.render_distance <= 6 {
                2
            } else if s.render_distance <= 10 {
                1
            } else if s.render_distance >= 18 {
                -3
            } else if s.render_distance >= 14 {
                -2
            } else {
                0
            }
        }
        OptionId::Fov => {
            if s.fov <= 60.0 { 1 } else if s.fov <= 80.0 { 0 } else { -1 }
        }
        OptionId::SunshaftsSamples => match s.sunshafts_samples {
            0..=4 => 1,
            5..=8 => 0,
            _ => -1,
        },
        OptionId::SunshaftsBlur => if s.sunshafts_blur == 0 { 1 } else { -1 },
        OptionId::CloudVoronoi
        | OptionId::CloudPerlin
        | OptionId::CloudDensity
        | OptionId::CloudThreshold
        | OptionId::CausticsThreshold
        | OptionId::CausticsBrightness
        | OptionId::CausticsSpeed
        => 0,
        OptionId::SolariPrimary | OptionId::SolariSecondary => {
            let v = if id == OptionId::SolariPrimary { sq.primary } else { sq.secondary };
            match v {
                0 => 0,
                1 => 2,
                2 => 1,
                4 => -1,
                8 => -3,
                12 => -3, // Overdrive 12 próbek
                _ => 0,
            }
        }
        OptionId::SolariBounces => match sq.bounces {
            0 => 0,
            1 => 2,
            2 => 1,
            3 => -1,
            4 => -2,
            5 => -3,
            7 => -3, // Overdrive 7 odbić
            _ => 0,
        },
        OptionId::SolariRestir => match sq.restir {
            1 => -1,
            2 => 1,
            _ => 0,
        },
        OptionId::SolariWorldCache => match sq.world_cache {
            1 => 2,
            2 => 0,
            3 => -1,
            4 => -2,
            5 => -3, // Overdrive 96k
            _ => 0,
        },
        OptionId::SolariGiDistance => match sq.gi_distance {
            48 => 1,
            96 => 0,
            144 => -1,
            192 => -2,
            255 => -3, // Overdrive 255m
            _ => 0,
        },
        OptionId::SolariRtShadows => if sq.rt_shadows { -2 } else { 2 },
        OptionId::SolariRtReflections => if sq.rt_reflections { -2 } else { 2 },
        OptionId::SolariColoredGlass => if sq.rt_colored_glass { -1 } else { 1 },
        OptionId::SolariDenoiser => match sq.denoiser {
            1 => -1,
            2 => -2,
            3 => 1,
            _ => 0,
        },
        OptionId::SolariPreset => match sq.preset {
            1 => 2,
            2 => 0,
            3 => -3,
            _ => 0,
        },
        OptionId::ShaderEffect(e) if shaders_on && s.shader_effect(e) => match e {
            E::VolumetricFog | E::WaterSsr | E::Caustics => -2,
            E::SunShafts | E::DepthOfField | E::Pbr | E::WaterWaves | E::WaterDisplacement => -1,
            _ => 0,
        },
        OptionId::ShaderEffect(_) => 0,
        OptionId::ShaderPack => if s.shaders_enabled { -2 } else { 2 },
        _ => 0,
    };

    // Gradacja dla niedzielnych graczy: im więcej znaków, tym silniejszy efekt.
    // [-] / [--] / [---] czerwone = coraz bardziej obciąża GPU, [+] / [++] / [+++] zielone = coraz lżej
    let badge = match score {
        n if n <= -3 => "[---]",
        -2 => "[--]",
        -1 => "[-]",
        0 => "[0]",
        1 => "[+]",
        2 => "[++]",
        _ => "[+++]", // 3+
    };
    let color = if score < 0 {
        RED
    } else if score > 0 {
        GREEN
    } else {
        GRAY
    };
    Some((badge, color))
}

fn format_option_label(
    id: OptionId,
    s: &GameSettings,
    pack: &ResourcePack,
    _shader_state: &ShaderPackState,
    day_time: &DayTime,
    audio: &AudioState,
    primary_monitor: Option<&bevy::window::Monitor>,
) -> String {
    let lang = s.ui_language();
    match id {
        OptionId::GraphicsApi => {
            format!("{}: {}", tr(lang, "Graphics API", "API grafiki"), s.graphics_api_enum().as_str())
        }
        OptionId::RenderEngine => {
            format!(
                "{}: {}",
                tr(lang, "Engine", "Silnik"),
                s.render_engine_mode().label_localized(lang)
            )
        }
        OptionId::SolariPrimary
        | OptionId::SolariSecondary
        | OptionId::SolariBounces
        | OptionId::SolariRestir
        | OptionId::SolariWorldCache
        | OptionId::SolariGiDistance
        | OptionId::SolariRtShadows
        | OptionId::SolariRtReflections
        | OptionId::SolariColoredGlass
        | OptionId::SolariDenoiser
        | OptionId::SolariPreset => {
            let quality = s.solari_quality(s.render_engine_mode());
            match id {
                OptionId::SolariPrimary => {
                    let v = if quality.primary == 0 { "Auto".to_string() } else { quality.primary.to_string() };
                    format!("{}: {v}", tr(lang, "Primary samples", "Próbki bezpośrednie"))
                }
                OptionId::SolariSecondary => {
                    let v = if quality.secondary == 0 { "Auto".to_string() } else { quality.secondary.to_string() };
                    format!("{}: {v}", tr(lang, "Bounce samples", "Próbki na odbicie"))
                }
                OptionId::SolariBounces => {
                    let v = if quality.bounces == 0 { "Auto".to_string() } else { quality.bounces.to_string() };
                    format!("{}: {v}", tr(lang, "Max bounces", "Limit odbić"))
                }
                OptionId::SolariRestir => {
                    let v = match quality.restir {
                        1 => tr(lang, "On", "Wł."),
                        2 => tr(lang, "Off", "Wył."),
                        _ => "Auto",
                    };
                    format!("ReSTIR: {v}")
                }
                OptionId::SolariWorldCache => {
                    let v = match quality.world_cache {
                        1 => tr(lang, "Low", "Niski"),
                        2 => tr(lang, "Medium", "Średni"),
                        3 => tr(lang, "High", "Wysoki"),
                        4 => tr(lang, "Ultra", "Ultra"),
                        5 => "Overdrive",
                        _ => "Auto",
                    };
                    format!("{}: {v}", tr(lang, "World Cache", "Cache świata"))
                }
                OptionId::SolariGiDistance => {
                    let v = if quality.gi_distance == 0 {
                        "Auto".to_string()
                    } else {
                        format!("{} m", quality.gi_distance)
                    };
                    format!("{}: {v}", tr(lang, "GI Range", "Zasięg GI"))
                }
                OptionId::SolariRtShadows => {
                    let v = if quality.rt_shadows { tr(lang, "On", "Wł.") } else { tr(lang, "Off", "Wył.") };
                    format!("{}: {v}", tr(lang, "RT Shadows", "Cienie RT"))
                }
                OptionId::SolariRtReflections => {
                    let v = if quality.rt_reflections { tr(lang, "On", "Wł.") } else { tr(lang, "Off", "Wył.") };
                    format!("{}: {v}", tr(lang, "RT Reflections", "Odbicia RT"))
                }
                OptionId::SolariColoredGlass => {
                    let v = if quality.rt_colored_glass { tr(lang, "On", "Wł.") } else { tr(lang, "Off", "Wył.") };
                    format!("{}: {v}", tr(lang, "RT Colored Glass", "Kolorowe szkło RT"))
                }
                OptionId::SolariDenoiser => {
                    let v = match quality.denoiser {
                        1 => tr(lang, "Temporal", "Czasowy"),
                        2 => tr(lang, "Strong", "Silny"),
                        3 => tr(lang, "Off", "Wył."),
                        _ => "Auto",
                    };
                    format!("{}: {v}", tr(lang, "Denoiser", "Odszumianie"))
                }
                _ => {
                    // Max preset to Pathtracing Overdrive — specjalny tag [💀]
                    let v = match quality.preset {
                        1 => "Lite".to_string(),
                        2 => "Balance".to_string(),
                        3 => "Pathtracing Overdrive".to_string(),
                        _ => tr(lang, "Custom", "Własny").to_string(),
                    };
                    format!("{}: {v}", tr(lang, "Preset", "Preset"))
                }
            }
        }
        OptionId::ChunkUpdateLimit => {
            let tag = match s.chunk_update_limit {
                1 => tr(lang, "Low (1/2)", "Niski (1/2)"),
                2 => tr(lang, "Balanced (2/3)", "Zbalansowany (2/3)"),
                4 => tr(lang, "Fast (4/5)", "Szybki (4/5)"),
                6 => tr(lang, "High (6/8)", "Wysoki (6/8)"),
                8 => tr(lang, "Max (8/10)", "Maksymalny (8/10)"),
                _ => tr(lang, "Balanced (2/3)", "Zbalansowany (2/3)"),
            };
            format!("{}: {}", tr(lang, "Chunk Limit/Frame", "Limit chunków/klatkę"), tag)
        }
        OptionId::ObjectShadowDistance => match s.object_shadow_distance {
            0 => format!("{}: {}", tr(lang, "Object Shadows", "Cienie obiektów"), tr(lang, "Off", "Wył.")),
            n => format!("{}: {} m", tr(lang, "Object Shadows", "Cienie obiektów"), n),
        },
        OptionId::ObjectLodDistance => match s.object_lod_distance {
            0 => format!("{}: {}", tr(lang, "Object LOD", "LOD obiektów"), tr(lang, "Unlimited", "Bez limitu")),
            n => format!("{}: {} m", tr(lang, "Object LOD", "LOD obiektów"), n),
        },
        OptionId::TerrainLighting => {
            let value = if crate::render_engine::lightweight_terrain_for(s) {
                tr(lang, "Lite", "Lekki")
            } else {
                "PBR"
            };
            format!("{}: {value}", tr(lang, "Terrain", "Teren"))
        }
        OptionId::PostProcessPreset => {
            if crate::render_engine::fsr_active_for(s) {
                // FSR przejmuje skalowanie i wygładzanie — przycisk wyszarzony + napis FSR
                format!("Post FX: FSR ({})", tr(lang, "FSR Active", "FSR aktywny"))
            } else {
                use crate::settings::PostProcessPreset::*;
                let value = match s.post_process_preset {
                    Current => tr(lang, "Current", "Bieżący"),
                    NoAa => tr(lang, "No AA", "Bez AA"),
                    Minimal => tr(lang, "Minimal", "Minimalny"),
                };
                format!("Post FX: {value}")
            }
        }
        OptionId::ShadowBudget => {
            use crate::settings::ShadowBudget::*;
            let value = match s.shadow_budget {
                Profile => tr(lang, "Profile", "Profil"),
                Compact => "72 m",
                Near => "48 m",
            };
            format!("{}: {value}", tr(lang, "Shadow LOD", "LOD cieni"))
        }
        OptionId::Fsr => {
            let fsr = s.fsr_mode_enum();
            let label = tr(lang, "FSR quality", "Jakość FSR");
            if s.any_rt_requested() && fsr == crate::settings::FsrMode::Off {
                format!("{label}: Off [{}]", tr(lang, "Recommended ON", "Zalecane wł."))
            } else {
                format!("{label}: {}", fsr.short_label())
            }
        }
        OptionId::FsrVersion => {
            format!(
                "{}: {}",
                tr(lang, "FSR Version", "Wersja FSR"),
                s.fsr_version_enum().label()
            )
        }
        OptionId::AntiLag => {
            let mode_label = match s.anti_lag_mode() {
                crate::settings::AntiLagMode::Driver => tr(lang, "Driver", "Sterownik"),
                crate::settings::AntiLagMode::On => tr(lang, "On", "Wł."),
                crate::settings::AntiLagMode::Off => tr(lang, "Off", "Wył."),
            };
            format!("AMD Anti-Lag: {mode_label}")
        }
        OptionId::MotionBlur => {
            let suffix = if crate::render_engine::fsr_active_for(s) {
                " (FSR)"
            } else {
                ""
            };
            format!(
                "{}: {}{}",
                tr(lang, "Motion Blur", "Rozmycie"),
                s.motion_blur_mode().as_str(),
                suffix
            )
        }
        OptionId::Resolution => {
            if s.fullscreen {
                let output = primary_monitor
                    .map(monitor_output_label)
                    .unwrap_or_else(|| {
                        tr(lang, "Detecting monitor...", "Wykrywanie monitora...").to_string()
                    });
                format!(
                    "{}: {output}",
                    tr(lang, "Fullscreen output", "Wyjscie pelnoekranowe")
                )
            } else {
                format!(
                    "{}: {}",
                    tr(lang, "Resolution", "Rozdzielczosc"),
                    s.resolution_label()
                )
            }
        }
        OptionId::DisplayMode => {
            let m = if s.fullscreen {
                tr(lang, "Fullscreen", "Pelny ekran")
            } else {
                tr(lang, "Windowed", "Okno")
            };
            format!("{}: {m}", tr(lang, "Display", "Ekran"))
        }
        OptionId::FrameLimit => {
            format!(
                "{}: {}",
                tr(lang, "Max FPS", "Limit FPS"),
                s.frame_limit_label()
            )
        }
        OptionId::PbrFormat => format!("{}: {}", tr(lang, "PBR format", "Format PBR"), s.pbr_format),
        OptionId::ShaderProfile => {
            format!(
                "{}: {}",
                tr(lang, "Shader preset", "Preset shadera"),
                if s.shader_profile_custom { tr(lang, "Custom", "Niestandardowe") } else { &s.shader_profile }
            )
        }
        OptionId::Shadows => {
            let st = if !s.shadows_enabled {
                "OFF"
            } else if s.render_engine_mode() == crate::settings::RenderEngineMode::UltraPerformance
            {
                "OFF (Ultra)"
            } else {
                "ON"
            };
            format!("{}: {st}", tr(lang, "Shadows", "Cienie"))
        }
        OptionId::Bloom => {
            let st = if s.bloom_enabled { "ON" } else { "OFF" };
            format!("Bloom: {st}")
        }
        OptionId::AmbientLight => {
            format!("{}: {:.0}%", tr(lang, "Ambient Light", "Światło otoczenia"), s.ambient_light * 100.0)
        }
        OptionId::ResourcePack => {
            let cur = s
                .selected_pack
                .as_deref()
                .or(pack.selected_name.as_deref())
                .unwrap_or("Default");
            let short = cur.strip_suffix(".zip").unwrap_or(cur);
            let truncated: String = short.chars().take(16).collect();
            format!("{}: {truncated}", tr(lang, "Resource Pack", "Paczka"))
        }
        OptionId::CloudVoronoi => format!(
            "{}: {}%",
            tr(lang, "Cloud Voronoi", "Voronoi chmur"),
            s.cloud_voronoi
        ),
        OptionId::CloudPerlin => format!(
            "{}: {}%",
            tr(lang, "Cloud Perlin detail", "Detal Perlina"),
            s.cloud_perlin
        ),
        OptionId::ClassicClouds => format!("{}: {}", tr(lang, "Cloud style", "Styl chmur"),
            if s.classic_clouds { tr(lang, "Classic 2D", "Klasyczne 2D") } else { tr(lang, "Volumetric", "Wolumetryczne") }),
        OptionId::CloudDensity => format!(
            "{}: {}%",
            tr(lang, "Cloud density", "Gestosc chmur"),
            s.cloud_density
        ),
        OptionId::RainDensity => {
            let value = match s.rain_density {
                0 => tr(lang, "Off", "Wył."),
                n => return format!("{}: {n}%", tr(lang, "Rain density", "Gęstość deszczu")),
            };
            format!("{}: {value}", tr(lang, "Rain density", "Gęstość deszczu"))
        }
        OptionId::StormDarkening => format!(
            "{}: {}%",
            tr(lang, "Storm darkness", "Mrok burzowy"),
            s.storm_darkening
        ),
        OptionId::CloudThreshold => format!(
            "{}: {}%",
            tr(lang, "Cloud density threshold", "Prog gestosci"),
            s.cloud_density_threshold
        ),
        OptionId::RtCloud(option) => match option {
            RtCloudOption::Enabled => format!("{}: {}", tr(lang, "RT Clouds", "Chmury RT"), if s.rt_clouds_enabled { "ON" } else { "OFF" }),
            RtCloudOption::BaseHeight => format!("{}: {} m", tr(lang, "RT cloud base", "Podstawa chmur RT"), s.rt_cloud_base),
            RtCloudOption::TopHeight => format!("{}: {} m", tr(lang, "RT cloud top", "Wierzch chmur RT"), s.rt_cloud_top),
            RtCloudOption::Density => format!("{}: {}%", tr(lang, "RT cloud density", "Gęstość chmur RT"), s.rt_cloud_density),
            RtCloudOption::WindSpeed => format!("{}: {}%", tr(lang, "RT cloud wind", "Wiatr chmur RT"), s.rt_cloud_wind_speed),
            RtCloudOption::ShadowStrength => format!("{}: {}%", tr(lang, "RT cloud shadows", "Cienie chmur RT"), s.rt_cloud_shadow_strength),
            RtCloudOption::Steps => format!("{}: {}", tr(lang, "RT cloud steps", "Kroki chmur RT"), s.rt_cloud_steps),
        },
        OptionId::RtFx(option) => match option {
            RtFxOption::Tonemapper => format!(
                "HDR / Tone Map: {}",
                match s.rt_fx_tonemapper {
                    crate::settings::RtTonemapper::Aces => "ACES",
                    crate::settings::RtTonemapper::AgX => "AgX",
                }
            ),
            RtFxOption::Bloom => format!(
                "RT Bloom: {}",
                if s.rt_fx_bloom_enabled { "ON" } else { "OFF" }
            ),
            RtFxOption::BloomStrength => format!("RT Bloom strength: {}%", s.rt_fx_bloom_strength),
            RtFxOption::DepthOfField => format!(
                "RT Depth of field: {}",
                if s.rt_fx_dof_enabled { "ON" } else { "OFF" }
            ),
            RtFxOption::FocusDistance => format!("RT Focus distance: {} m", s.rt_fx_focus_distance),
            RtFxOption::ColorGrade => {
                let value = match s.rt_fx_color_grade {
                    crate::settings::RtColorGrade::Neutral => tr(lang, "Neutral", "Neutralny"),
                    crate::settings::RtColorGrade::Warm => tr(lang, "Warm film", "Ciepły film"),
                    crate::settings::RtColorGrade::Cool => tr(lang, "Cool night", "Chłodna noc"),
                    crate::settings::RtColorGrade::Cinematic => tr(lang, "Cinematic", "Kinowy"),
                };
                format!("RT Color grading: {value}")
            }
        },
        OptionId::CausticsThreshold => format!(
            "{}: {}%",
            tr(lang, "Caustics threshold", "Prog kaustyki"),
            s.caustics_threshold
        ),
        OptionId::CausticsBrightness => format!(
            "{}: {}%",
            tr(lang, "Caustics brightness", "Jasnosc kaustyki"),
            s.caustics_brightness
        ),
        OptionId::CausticsSpeed => format!(
            "{}: {}%",
            tr(lang, "Caustics speed", "Predkosc kaustyki"),
            s.caustics_speed
        ),
        OptionId::SunshaftsSamples => format!(
            "{}: {}",
            tr(lang, "Sunshafts Samples", "Probki promieni"),
            s.sunshafts_samples.clamp(4, 32)
        ),
        OptionId::SunshaftsBlur => {
            let amount = ["Off", "Low", "Medium", "High"][s.sunshafts_blur.min(3) as usize];
            format!(
                "{}: {amount}",
                tr(lang, "Sunshafts Blur", "Rozmycie promieni")
            )
        }
        OptionId::ShaderEffect(ShaderEffect::SunShafts) => {
            let power = match s.sunshafts_level() {
                0 => "Off".to_owned(),
                level => format!("{level}×"),
            };
            format!("{}: {power}", tr(lang, "Sunshafts Power", "Sila promieni"))
        }
        OptionId::ShaderEffect(effect) => {
            let (en, pl) = effect.labels();
            let state = if s.shader_effect(effect) { "ON" } else { "OFF" };
            format!("{}: {state}", tr(lang, en, pl))
        }
        OptionId::ShaderPack => {
            let st = if s.render_engine_mode().uses_raytracing() {
                "RT - shaders"
            } else if s.shaders_enabled {
                "ON"
            } else {
                "OFF"
            };
            format!(
                "{}: {st}",
                tr(lang, "Shaders", "Shadery")
            )
        }
        OptionId::RenderDistance => {
            format!(
                "{}: {} chunks",
                tr(lang, "Render Dist", "Zasieg"),
                s.render_distance
            )
        }
        OptionId::Fov => format!("FOV: {:.0}", s.fov),
        OptionId::GameMode => {
            let m = if s.creative { "Creative" } else { "Survival" };
            format!("{}: {m}", tr(lang, "Game Mode", "Tryb gry"))
        }
        OptionId::Language => format!("{}: {}", tr(lang, "Language", "Jezyk"), lang.label()),
        OptionId::DaySpeed => {
            let len = crate::lighting::DAY_LENGTH_SECS;
            let phase = day_time.0.rem_euclid(len);
            let time_tag = if phase < len * 0.12 {
                "Dawn"
            } else if phase < len * 0.44 {
                "Day"
            } else if phase < len * 0.56 {
                "Dusk"
            } else {
                "Night"
            };
            if s.day_speed < 0.01 {
                format!(
                    "{}: Frozen ({time_tag})",
                    tr(lang, "Day Cycle", "Cykl dnia")
                )
            } else {
                format!(
                    "{}: {:.1}x ({time_tag})",
                    tr(lang, "Day Cycle", "Cykl dnia"),
                    s.day_speed
                )
            }
        }
        OptionId::Gamma => {
            format!("{}: {:.1}", tr(lang, "Brightness", "Jasnosc"), s.gamma)
        }
        OptionId::Sound => {
            let st = if s.muted { "MUTED" } else { "ON" };
            format!("{}: {st}", tr(lang, "Sound", "Dzwiek"))
        }
        OptionId::MasterVolume => {
            format!(
                "{}: {:.0}%",
                tr(lang, "Master Vol", "Glosnosc"),
                s.master_volume * 100.0
            )
        }
        OptionId::MusicEnabled => {
            let st = if s.music_enabled { "ON" } else { "OFF" };
            format!("{}: {st}", tr(lang, "Music", "Muzyka"))
        }
        OptionId::MusicVolume => {
            if s.music_volume <= 0.001 {
                format!("{}: OFF", tr(lang, "Music Vol", "Gl. Muzyki"))
            } else {
                format!(
                    "{}: {:.0}%",
                    tr(lang, "Music Vol", "Gl. Muzyki"),
                    s.music_volume * 100.0
                )
            }
        }
        OptionId::SfxVolume => {
            if s.sfx_volume <= 0.001 {
                format!("{}: OFF", tr(lang, "SFX Vol", "Gl. Efektow"))
            } else {
                format!(
                    "{}: {:.0}%",
                    tr(lang, "SFX Vol", "Gl. Efektow"),
                    s.sfx_volume * 100.0
                )
            }
        }
        OptionId::AmbientVolume => {
            if s.ambient_volume <= 0.001 {
                format!("{}: OFF", tr(lang, "Ambient Vol", "Gl. Otoczenia"))
            } else {
                format!(
                    "{}: {:.0}%",
                    tr(lang, "Ambient Vol", "Gl. Otoczenia"),
                    s.ambient_volume * 100.0
                )
            }
        }
        OptionId::MusicAlbum => {
            let album = sanitize_ascii(&s.music_album, 14);
            format!("Album: {album}")
        }
        OptionId::NextTrack => {
            if let Some(ref title) = audio.current_track_title {
                format!(
                    "{}: {} [>>]",
                    tr(lang, "Track", "Utwor"),
                    sanitize_ascii(title, 15)
                )
            } else {
                format!(
                    "{}: {} [Play]",
                    tr(lang, "Track", "Utwor"),
                    tr(lang, "Silent", "Cisza")
                )
            }
        }
        OptionId::ChunkThreads => {
            let val = if s.chunk_threads == 0 {
                tr(lang, "Auto", "Auto").to_string()
            } else {
                s.chunk_threads.to_string()
            };
            format!(
                "{}: {val} {}",
                tr(lang, "Chunk Threads", "Watki chunkow"),
                tr(lang, "(restart)", "(restart)")
            )
        }
        OptionId::DeferChunkUpdates => {
            let st = if s.defer_chunk_updates { "ON" } else { "OFF" };
            format!(
                "{}: {st}",
                tr(lang, "Defer Chunk Updates", "Odl. aktual. chunkow")
            )
        }
    }
}

fn translate_label(key: LabelKey, lang: UiLanguage) -> &'static str {
    match key {
        LabelKey::SingleplayerTitle => tr(lang, "Select World", "Wybierz Swiat"),
        LabelKey::CreateWorldTitle => tr(lang, "Generate New World", "Wygeneruj Nowy Swiat"),
        LabelKey::OptionsTitle => tr(lang, "Options", "Opcje"),
        LabelKey::OptionsGraphicsHeader => tr(
            lang,
            "Graphics & Engine Settings",
            "Ustawienia Grafiki i Silnika",
        ),
        LabelKey::OptionsPacksHeader => {
            tr(lang, "Packs & World Settings", "Paczki i Ustawienia Swiata")
        }
        LabelKey::OptionsAudioHeader => tr(
            lang,
            "Audio & Sound Settings",
            "Ustawienia Dzwieku i Muzyki",
        ),
        LabelKey::PauseTitle => tr(lang, "Game Menu", "Menu Gry"),
        LabelKey::ModsTitle => tr(lang, "Mods", "Mody"),
        LabelKey::InventoryCraftingHeader => {
            tr(lang, "Crafting & Inventory", "Ekwipunek i Crafting")
        }
        LabelKey::CreativeHeader => tr(
            lang,
            "JEI - Items & Recipes",
            "JEI - Przedmioty i receptury",
        ),
        LabelKey::CreativeHint => tr(
            lang,
            "LMB: x64 | RMB: +1 | Scroll",
            "LPM: x64 | PPM: +1 | Przewijaj",
        ),
        LabelKey::DebugSeedHint => tr(
            lang,
            "Enter debug for the all-block showcase",
            "Wpisz debug, aby zobaczyc wszystkie bloki",
        ),
    }
}

fn translate_stone_key(key: StoneTextKey, lang: UiLanguage, raytracing: bool) -> &'static str {
    match key {
        StoneTextKey::Singleplayer => tr(lang, "Singleplayer", "Tryb jednoosobowy"),
        StoneTextKey::Multiplayer => tr(lang, "Multiplayer", "Tryb wieloosobowy"),
        StoneTextKey::Mods => tr(lang, "Mods", "Mody"),
        StoneTextKey::Options => tr(lang, "Options...", "Opcje..."),
        StoneTextKey::LanguageTitle => tr(lang, "Language: EN", "Jezyk: Polski"),
        StoneTextKey::ExitGame => tr(lang, "Exit", "Wyjdz z gry"),
        StoneTextKey::GenerateWorld => tr(lang, "Generate World", "Wygeneruj Swiat"),
        StoneTextKey::LoadWorld => tr(lang, "Load World", "Wczytaj Swiat"),
        StoneTextKey::DeleteWorld => tr(lang, "Delete World", "Usun Swiat"),
        StoneTextKey::Back => tr(lang, "Back", "Powrot"),
        StoneTextKey::CreateAndPlay => tr(lang, "Create & Play", "Utworz i Graj"),
        StoneTextKey::HostServer => tr(lang, "Host Game", "Hostuj Gre"),
        StoneTextKey::JoinServer => tr(lang, "Join Server", "Dolacz do Serwera"),
        StoneTextKey::Cancel => tr(lang, "Cancel", "Anuluj"),
        StoneTextKey::GeneralOptions => tr(lang, "General", "Ogolne"),
        StoneTextKey::CloudOptions => {
            if raytracing { "Raytracing - Clouds" } else { tr(lang, "Clouds", "Chmury") }
        }
        StoneTextKey::ShaftOptions => tr(lang, "Sun / Moon Shafts", "Promienie"),
        StoneTextKey::WaterOptions => {
            if raytracing { "Raytracing - Water" } else { tr(lang, "Water", "Woda") }
        }
        StoneTextKey::ShaderOptions => {
            if raytracing { "Raytracing - Shaders" } else { tr(lang, "Shader Settings", "Ustawienia shaderow") }
        }
        StoneTextKey::RtFxOptions => {
            if raytracing { "Raytracing - FX" } else { "RT FX (RT only)" }
        }
        StoneTextKey::ApplyChanges => tr(lang, "Apply Changes", "Zastosuj Zmiany"),
        StoneTextKey::BackToGame => tr(lang, "Back to Game", "Wroc do Gry"),
        StoneTextKey::SaveWorld => tr(lang, "Save World", "Zapisz Swiat"),
        StoneTextKey::SaveAndQuit => tr(lang, "Save & Main Menu", "Zapisz i Wyjdz"),
        StoneTextKey::ReloadMods => tr(lang, "Reload Mods", "Przeladuj Mody"),
        StoneTextKey::OpenModsFolder => tr(lang, "Open mods/", "Folder mods/"),
        StoneTextKey::StartBenchmark => tr(lang, "Start Benchmark", "Uruchom benchmark"),
    }
}

pub fn apply_fov(
    settings: Res<RuntimeSettings>,
    session: Res<GameSession>,
    mut cameras: Query<&mut Projection, With<Camera3d>>,
) {
    if session.screen != AppScreen::Playing || session.photo_mode_active {
        return;
    }
    let fov = settings.0.fov.clamp(50.0, 110.0).to_radians();
    for mut projection in &mut cameras {
        if let Projection::Perspective(persp) = projection.bypass_change_detection() {
            if persp.fov != fov {
                persp.fov = fov;
                projection.set_changed();
            }
        }
    }
}

pub fn update_photo_mode_hud(
    photo_mode: Res<PhotoModeState>,
    mut labels: Query<&mut Text, With<PhotoModeHudText>>,
) {
    let text = format!(
        "PhotoMode\nWASD: move | Mouse: look\nSpace / Shift: up / down\nWheel: zoom ({:.0} deg FOV)\nCtrl: faster | F2: screenshot\nEsc: exit",
        photo_mode.fov_degrees
    );
    for mut label in &mut labels {
        set_text_if_changed(&mut label, &text);
    }
}

// ---------- Menu & Options Action Handlers ----------

#[derive(SystemParam)]
pub struct WorldMenuParams<'w, 's> {
    commands: Commands<'w, 's>,
    meshes: ResMut<'w, Assets<Mesh>>,
    world: ResMut<'w, WorldState>,
    streamer: ResMut<'w, ChunkStreamer>,
    entity_map: ResMut<'w, ChunkEntityMap>,
    render_assets: ResMut<'w, ChunkRenderAssets>,
    day_time: ResMut<'w, DayTime>,
    inventory: ResMut<'w, InventoryState>,
    microscene: ResMut<'w, MenuMicroscene>,
    player_query: Query<'w, 's, (&'static mut Transform, &'static mut Player)>,
    chunk_entities: Query<'w, 's, Entity, With<ChunkMesh>>,
    water_entities: Query<'w, 's, Entity, With<ChunkWaterMesh>>,
    windows: Query<'w, 's, &'static mut CursorOptions, With<PrimaryWindow>>,
    multiplayer_mirror: ResMut<'w, MultiplayerBlockMirror>,
}

#[derive(SystemParam)]
pub struct OptionsAssetParams<'w, 's> {
    pack: ResMut<'w, ResourcePack>,
    item_icons: ResMut<'w, ItemIconAssets>,
    hud_sprites: ResMut<'w, HudSpriteAssets>,
    render_assets: ResMut<'w, ChunkRenderAssets>,
    images: ResMut<'w, Assets<Image>>,
    compressed_image_formats: Res<'w, bevy::image::CompressedImageFormatSupport>,
    materials: ResMut<'w, Assets<crate::shader_pack::VoxelMaterial>>,
    std_materials: ResMut<'w, Assets<StandardMaterial>>,
    music_library: Res<'w, crate::audio::MusicLibrary>,
    windows: Query<'w, 's, &'static mut CursorOptions, With<PrimaryWindow>>,
}

#[allow(deprecated)]
pub fn pause_menu_actions(
    mouse: Res<ButtonInput<MouseButton>>,
    mut menu: ResMut<MenuState>,
    settings: Res<RuntimeSettings>,
    mut session: ResMut<GameSession>,
    mut audio: ResMut<AudioState>,
    mut photo_mode: ResMut<PhotoModeState>,
    mut exit: MessageWriter<AppExit>,
    mut p: WorldMenuParams,
    btns: Query<(&Interaction, &PauseBtn)>,
) {
    if session.returning_to_title {
        if !session.return_thumbnail_ready {
            return;
        }
        crate::enter_main_menu_microscene(
            &mut p.commands,
            &mut p.meshes,
            &mut p.world,
            &mut p.streamer,
            &mut p.entity_map,
            &p.render_assets,
            &mut p.microscene,
            &mut p.day_time,
            &mut session,
            &mut menu,
            &mut p.inventory,
            &p.chunk_entities,
            &p.water_entities,
            &mut p.windows,
        );
        return;
    }

    if session.screen != AppScreen::Playing || !menu.open || menu.options_open {
        return;
    }
    if !mouse.just_pressed(MouseButton::Left) {
        return;
    }

    for (interaction, action) in &btns {
        if *interaction != Interaction::Pressed {
            continue;
        }
        audio.play(Cue::UiClick);
        match *action {
            PauseBtn::BackToGame => {
                menu.open = false;
                sync_cursor(&mut p.windows, false);
            }
            PauseBtn::PhotoMode => {
                if let Ok((transform, player)) = p.player_query.single() {
                    photo_mode.original_transform = Some((*transform).clone());
                    photo_mode.original_fov = None;
                    photo_mode.avatar_entity = None;
                    photo_mode.screenshot_pending = false;
                    photo_mode.yaw = player.yaw;
                    photo_mode.pitch = player.pitch;
                    session.photo_mode_active = true;
                    menu.open = false;
                    sync_cursor(&mut p.windows, false);
                } else {
                    eprintln!("Could not enter PhotoMode without an active player camera");
                }
                return;
            }
            PauseBtn::OpenOptions => {
                menu.draft_settings = Some(settings.0.clone());
                menu.options_open = true;
            }
            PauseBtn::SaveWorld => {
                let player_ok = p.player_query.single().ok();
                let player_state = player_ok.as_ref().map(|(t, pl)| (&**t, &**pl));
                match crate::save_current_world(
                    &mut p.world,
                    &mut session,
                    &settings,
                    &p.day_time,
                    &p.inventory,
                    player_state,
                ) {
                    Ok(()) => {
                        session.status_message = "World saved!".to_string();
                        session.thumbnail_capture_attempts = 0;
                        session.thumbnail_capture_retry_delay = 0.0;
                        session.thumbnail_capture_requested = true;
                    }
                    Err(err) => session.status_message = format!("Save error: {err}"),
                }
            }
            PauseBtn::SaveAndQuitToTitle => {
                let player_ok = p.player_query.single().ok();
                let player_state = player_ok.as_ref().map(|(t, pl)| (&**t, &**pl));
                if let Err(err) = crate::save_current_world(
                    &mut p.world,
                    &mut session,
                    &settings,
                    &p.day_time,
                    &p.inventory,
                    player_state,
                ) {
                    eprintln!("Could not save world before returning to title: {err}");
                    session.status_message = format!("Save error: {err}");
                }
                session.returning_to_title = true;
                session.thumbnail_capture_attempts = 0;
                session.thumbnail_capture_retry_delay = 0.0;
                session.thumbnail_capture_requested = true;
                session.return_thumbnail_ready = false;
                return;
            }
            PauseBtn::Quit => {
                exit.write(AppExit::Success);
            }
        }
    }
}

#[allow(deprecated)]
pub fn options_actions(
    mouse: Res<ButtonInput<MouseButton>>,
    session: Res<GameSession>,
    mut menu: ResMut<MenuState>,
    mut settings: ResMut<RuntimeSettings>,
    mut shader_state: ResMut<ShaderPackState>,
    mut audio: ResMut<AudioState>,
    mut assets: OptionsAssetParams,
    btns: Query<(&Interaction, &OptionAction)>,
    mut pages: Query<(&OptionsPage, &mut Node)>,
) {
    // Runs also while the Minecraft-style panels are open (their cycle
    // buttons reuse OptionAction); hidden buttons never produce clicks.
    let left_click = mouse.just_pressed(MouseButton::Left);
    let right_click = mouse.just_pressed(MouseButton::Right);
    if !left_click && !right_click {
        return;
    }
    let forward = left_click;

    for (interaction, action) in &btns {
        let clicked = (left_click && *interaction == Interaction::Pressed)
            || (right_click && *interaction == Interaction::Hovered);
        if !clicked {
            continue;
        }
        match *action {
            OptionAction::ShowSettingsTab(tab) => {
                for (page, mut node) in &mut pages {
                    node.display = if page.0 == tab {
                        Display::Flex
                    } else {
                        Display::None
                    };
                }
                audio.play(Cue::UiClick);
                return;
            }
            OptionAction::Cycle(id) => {
                // The legacy Options modal edits a draft that "Apply Changes"
                // commits; the Minecraft-style panels edit the live settings,
                // so every click takes effect immediately (and is persisted).
                let live = !menu.options_open;
                let before = if live { Some(settings.0.clone()) } else { None };
                let mut need_restart_notice = false;
                let draft: &mut GameSettings = if live {
                    &mut settings.0
                } else {
                    menu.draft_settings
                        .get_or_insert_with(|| settings.0.clone())
                };
                if option_disabled_reason(id, draft).is_some() {
                    continue;
                }
                match id {
                    OptionId::GraphicsApi => {
                        draft.step_graphics_api(forward);
                        need_restart_notice = true;
                    }
                    OptionId::RenderEngine => {
                        draft.step_render_engine(forward);
                    }
                    OptionId::TerrainLighting => {
                        draft.lightweight_terrain = !draft.lightweight_terrain;
                    }
                    OptionId::PostProcessPreset => {
                        draft.post_process_preset = draft.post_process_preset.step(forward);
                    }
                    OptionId::ShadowBudget => {
                        draft.shadow_budget = draft.shadow_budget.step(forward);
                    }
                    OptionId::Fsr => draft.step_fsr_mode(forward),
                    OptionId::FsrVersion => draft.step_fsr_version(forward),
                    OptionId::AntiLag => draft.step_anti_lag(forward),
                    OptionId::MotionBlur => draft.step_motion_blur(forward),
                    OptionId::Resolution => draft.step_resolution(forward),
                    OptionId::DisplayMode => draft.fullscreen = !draft.fullscreen,
                    OptionId::FrameLimit => draft.step_frame_limit(forward),
                    OptionId::Shadows => draft.shadows_enabled = !draft.shadows_enabled,
                    OptionId::Bloom => draft.bloom_enabled = !draft.bloom_enabled,
                    OptionId::AmbientLight => draft.step_ambient_light(forward),
                    OptionId::PbrFormat => {
                        let choices = ["Auto", "labPBR", "seusPBR"];
                        let index = choices
                            .iter()
                            .position(|v| *v == draft.pbr_format)
                            .unwrap_or(0);
                        draft.pbr_format =
                            choices[(index + if forward { 1 } else { 2 }) % 3].into();
                    }
                    OptionId::ShaderProfile => {
                        let current = crate::shader_pack::ShaderProfile::from_str(&draft.shader_profile);
                        let next = if draft.shader_profile_custom { current } else if forward {
                            current.next()
                        } else {
                            current.next().next().next()
                        };
                        next.apply_to(draft);
                    }
                    OptionId::SolariPrimary
                    | OptionId::SolariSecondary
                    | OptionId::SolariBounces
                    | OptionId::SolariRestir
                    | OptionId::SolariWorldCache
                    | OptionId::SolariGiDistance
                    | OptionId::SolariRtShadows
                    | OptionId::SolariRtReflections
                    | OptionId::SolariColoredGlass
                    | OptionId::SolariDenoiser
                    | OptionId::SolariPreset => {
                        use crate::settings::SolariQuality;
                        // Silnik: Normalny / Szybki / Solari RT. Legacy PT nadal obsługiwany dla starych zapisów.
                        let pt = draft.render_engine_mode() == crate::settings::RenderEngineMode::Pathtracing;
                        let quality = draft.solari_quality_mut();
                        match id {
                            OptionId::SolariPreset => {
                                let next = match (quality.preset, forward) {
                                    (0, true) => 1,
                                    (0, false) => 3,
                                    (1, true) => 2,
                                    (1, false) => 3,
                                    (2, true) => 3,
                                    (2, false) => 1,
                                    (3, true) => 1,
                                    _ => 2,
                                };
                                // Dla Solari RT preset Max = Path Tracing (legacy PT używa starej gałęzi)
                                let use_pt = pt;
                                quality.apply_preset(use_pt, next);

                            }
                            OptionId::SolariDenoiser => {
                                SolariQuality::step(&mut quality.denoiser, &SolariQuality::DENOISER, forward);
                                quality.mark_custom();
                            }
                            OptionId::SolariPrimary => {
                                SolariQuality::step(&mut quality.primary, &SolariQuality::SAMPLES, forward);
                                quality.mark_custom();
                            }
                            OptionId::SolariSecondary => {
                                SolariQuality::step(&mut quality.secondary, &SolariQuality::SAMPLES, forward);
                                quality.mark_custom();
                            }
                            OptionId::SolariBounces => {
                                SolariQuality::step(&mut quality.bounces, &SolariQuality::BOUNCES, forward);
                                quality.mark_custom();
                            }
                            OptionId::SolariRestir => {
                                SolariQuality::step(&mut quality.restir, &SolariQuality::RESTIR, forward);
                                quality.mark_custom();
                            }
                            OptionId::SolariWorldCache => {
                                SolariQuality::step(&mut quality.world_cache, &SolariQuality::WORLD_CACHE, forward);
                                quality.mark_custom();
                            }
                            OptionId::SolariGiDistance => {
                                SolariQuality::step(&mut quality.gi_distance, &SolariQuality::GI_DISTANCE, forward);
                                quality.mark_custom();
                            }
                            OptionId::SolariRtShadows => {
                                quality.rt_shadows = !quality.rt_shadows;
                                quality.mark_custom();
                            }
                            OptionId::SolariRtReflections => {
                                quality.rt_reflections = !quality.rt_reflections;
                                quality.mark_custom();
                            }
                            _ => {
                                quality.rt_colored_glass = !quality.rt_colored_glass;
                                quality.mark_custom();
                            }
                        }
                    }
                    OptionId::ChunkUpdateLimit => {
                        crate::settings::SolariQuality::step(
                            &mut draft.chunk_update_limit,
                            &crate::settings::GameSettings::CHUNK_UPDATE_LIMITS,
                            forward,
                        );
                    }
                    OptionId::ObjectShadowDistance => {
                        crate::settings::SolariQuality::step(
                            &mut draft.object_shadow_distance,
                            &crate::settings::GameSettings::OBJECT_SHADOW_DISTANCES,
                            forward,
                        );
                    }
                    OptionId::ObjectLodDistance => {
                        crate::settings::SolariQuality::step(
                            &mut draft.object_lod_distance,
                            &crate::settings::GameSettings::OBJECT_LOD_DISTANCES,
                            forward,
                        );
                    }
                    OptionId::ResourcePack => {
                        let mut choices: Vec<String> = assets.pack.available_packs.clone();
                        choices.push("Built-in".to_string());
                        let len = choices.len();
                        let cur_name = draft
                            .selected_pack
                            .as_deref()
                            .or(assets.pack.selected_name.as_deref());
                        let cur_idx = cur_name
                            .and_then(|cur| choices.iter().position(|n| n == cur))
                            .unwrap_or(0);
                        let next_idx = if forward {
                            (cur_idx + 1) % len
                        } else {
                            (cur_idx + len - 1) % len
                        };
                        draft.selected_pack = Some(choices[next_idx].clone());
                    }
                    OptionId::ShaderPack => draft.shaders_enabled = !draft.shaders_enabled,
                    OptionId::RtCloud(option) => match option {
                        RtCloudOption::Enabled => draft.rt_clouds_enabled = !draft.rt_clouds_enabled,
                        RtCloudOption::BaseHeight => {
                            const LEVELS: [u16; 8] = [120, 140, 160, 180, 200, 220, 240, 260];
                            let i = LEVELS.iter().position(|v| *v == draft.rt_cloud_base).unwrap_or(1);
                            draft.rt_cloud_base = LEVELS[(i + if forward { 1 } else { LEVELS.len() - 1 }) % LEVELS.len()];
                            if draft.rt_cloud_top < draft.rt_cloud_base + 16 {
                                draft.rt_cloud_top = (draft.rt_cloud_base + 16).min(320);
                            }
                        }
                        RtCloudOption::TopHeight => {
                            const LEVELS: [u16; 8] = [180, 200, 220, 240, 260, 280, 300, 320];
                            let i = LEVELS.iter().position(|v| *v == draft.rt_cloud_top).unwrap_or(2);
                            let mut next = LEVELS[(i + if forward { 1 } else { LEVELS.len() - 1 }) % LEVELS.len()];
                            if next < draft.rt_cloud_base + 16 { next = (draft.rt_cloud_base + 16).min(320); }
                            draft.rt_cloud_top = next;
                        }
                        RtCloudOption::Density => {
                            const LEVELS: [u8; 8] = [25, 50, 75, 100, 125, 150, 175, 200];
                            let i = LEVELS.iter().position(|v| *v == draft.rt_cloud_density).unwrap_or(3);
                            draft.rt_cloud_density = LEVELS[(i + if forward { 1 } else { LEVELS.len() - 1 }) % LEVELS.len()];
                        }
                        RtCloudOption::WindSpeed => {
                            const LEVELS: [u8; 9] = [0, 25, 50, 70, 100, 125, 150, 175, 200];
                            let i = LEVELS.iter().position(|v| *v == draft.rt_cloud_wind_speed).unwrap_or(3);
                            draft.rt_cloud_wind_speed = LEVELS[(i + if forward { 1 } else { LEVELS.len() - 1 }) % LEVELS.len()];
                        }
                        RtCloudOption::ShadowStrength => {
                            const LEVELS: [u8; 6] = [0, 20, 40, 55, 75, 100];
                            let i = LEVELS.iter().position(|v| *v == draft.rt_cloud_shadow_strength).unwrap_or(3);
                            draft.rt_cloud_shadow_strength = LEVELS[(i + if forward { 1 } else { LEVELS.len() - 1 }) % LEVELS.len()];
                        }
                        RtCloudOption::Steps => {
                            const LEVELS: [u8; 6] = [8, 12, 16, 24, 32, 48];
                            let i = LEVELS.iter().position(|v| *v == draft.rt_cloud_steps).unwrap_or(3);
                            draft.rt_cloud_steps = LEVELS[(i + if forward { 1 } else { LEVELS.len() - 1 }) % LEVELS.len()];
                        }
                    },
                    OptionId::RtFx(option) => match option {
                        RtFxOption::Tonemapper => {
                            draft.rt_fx_tonemapper = match draft.rt_fx_tonemapper {
                                crate::settings::RtTonemapper::Aces => crate::settings::RtTonemapper::AgX,
                                crate::settings::RtTonemapper::AgX => crate::settings::RtTonemapper::Aces,
                            };
                        }
                        RtFxOption::Bloom => draft.rt_fx_bloom_enabled = !draft.rt_fx_bloom_enabled,
                        RtFxOption::BloomStrength => {
                            const LEVELS: [u8; 4] = [3, 5, 8, 12];
                            let i = LEVELS.iter().position(|v| *v == draft.rt_fx_bloom_strength).unwrap_or(1);
                            draft.rt_fx_bloom_strength = LEVELS[(i + if forward { 1 } else { LEVELS.len() - 1 }) % LEVELS.len()];
                        }
                        RtFxOption::DepthOfField => draft.rt_fx_dof_enabled = !draft.rt_fx_dof_enabled,
                        RtFxOption::FocusDistance => {
                            const LEVELS: [u8; 7] = [8, 12, 16, 24, 32, 48, 64];
                            let i = LEVELS.iter().position(|v| *v == draft.rt_fx_focus_distance).unwrap_or(3);
                            draft.rt_fx_focus_distance = LEVELS[(i + if forward { 1 } else { LEVELS.len() - 1 }) % LEVELS.len()];
                        }
                        RtFxOption::ColorGrade => {
                            use crate::settings::RtColorGrade::*;
                            draft.rt_fx_color_grade = match (draft.rt_fx_color_grade, forward) {
                                (Neutral, true) | (Cinematic, false) => Warm,
                                (Warm, true) | (Neutral, false) => Cool,
                                (Cool, true) | (Warm, false) => Cinematic,
                                (Cinematic, true) | (Cool, false) => Neutral,
                            };
                        }
                    },
                    OptionId::ClassicClouds => draft.classic_clouds = !draft.classic_clouds,
                    OptionId::CloudVoronoi => {
                        let levels = [0, 14, 28, 50, 75, 100];
                        let index = levels
                            .iter()
                            .position(|&n| n == draft.cloud_voronoi)
                            .unwrap_or(2);
                        draft.cloud_voronoi = levels
                            [(index + if forward { 1 } else { levels.len() - 1 }) % levels.len()];
                    }
                    OptionId::CloudPerlin => {
                        let levels = [0, 14, 28, 50, 75, 100];
                        let index = levels
                            .iter()
                            .position(|&n| n == draft.cloud_perlin)
                            .unwrap_or(2);
                        draft.cloud_perlin = levels
                            [(index + if forward { 1 } else { levels.len() - 1 }) % levels.len()];
                    }
                    OptionId::CloudDensity => {
                        let levels = [25, 50, 75, 100, 125, 150, 200];
                        let index = levels
                            .iter()
                            .position(|&n| n == draft.cloud_density)
                            .unwrap_or(3);
                        draft.cloud_density = levels
                            [(index + if forward { 1 } else { levels.len() - 1 }) % levels.len()];
                    }
                    OptionId::RainDensity => {
                        let levels = [0, 50, 100, 150, 175, 200];
                        let index = levels
                            .iter()
                            .position(|&n| n == draft.rain_density)
                            .unwrap_or(3);
                        draft.rain_density = levels
                            [(index + if forward { 1 } else { levels.len() - 1 }) % levels.len()];
                    }
                    OptionId::StormDarkening => {
                        let levels = [0, 25, 50, 75, 100];
                        let index = levels
                            .iter()
                            .position(|&n| n == draft.storm_darkening)
                            .unwrap_or(3);
                        draft.storm_darkening = levels
                            [(index + if forward { 1 } else { levels.len() - 1 }) % levels.len()];
                    }
                    OptionId::CloudThreshold => {
                        let levels = [25, 35, 48, 55, 65, 75];
                        let index = levels
                            .iter()
                            .position(|&n| n == draft.cloud_density_threshold)
                            .unwrap_or(2);
                        draft.cloud_density_threshold = levels
                            [(index + if forward { 1 } else { levels.len() - 1 }) % levels.len()];
                    }
                    OptionId::CausticsThreshold => {
                        let levels = [12, 25, 40, 50, 60, 70];
                        let index = levels
                            .iter()
                            .position(|&n| n == draft.caustics_threshold)
                            .unwrap_or(2);
                        draft.caustics_threshold = levels
                            [(index + if forward { 1 } else { levels.len() - 1 }) % levels.len()];
                    }
                    OptionId::CausticsBrightness => {
                        let levels = [15, 30, 48, 65, 85, 100];
                        let index = levels
                            .iter()
                            .position(|&n| n == draft.caustics_brightness)
                            .unwrap_or(2);
                        draft.caustics_brightness = levels
                            [(index + if forward { 1 } else { levels.len() - 1 }) % levels.len()];
                    }
                    OptionId::CausticsSpeed => {
                        let levels = [50, 100, 150, 200, 300, 400];
                        let index = levels
                            .iter()
                            .position(|&n| n == draft.caustics_speed)
                            .unwrap_or(3);
                        draft.caustics_speed = levels
                            [(index + if forward { 1 } else { levels.len() - 1 }) % levels.len()];
                    }
                    OptionId::SunshaftsSamples => {
                        let levels = GameSettings::SHAFT_SAMPLE_OPTIONS;
                        let index = levels
                            .iter()
                            .position(|&n| n == draft.sunshafts_samples)
                            .unwrap_or(1);
                        draft.sunshafts_samples = levels
                            [(index + if forward { 1 } else { levels.len() - 1 }) % levels.len()];
                    }
                    OptionId::SunshaftsBlur => {
                        draft.sunshafts_blur =
                            (draft.sunshafts_blur.min(3) + if forward { 1 } else { 3 }) % 4;
                    }
                    OptionId::ShaderEffect(ShaderEffect::SunShafts) => {
                        draft.sunshafts_power =
                            (draft.sunshafts_level() + if forward { 1 } else { 6 }) % 7;
                        draft.shader_effects |= ShaderEffect::SunShafts.bit();
                    }
                    OptionId::ShaderEffect(effect) => draft.shader_effects ^= effect.bit(),
                    OptionId::RenderDistance => {
                        let delta = if forward { 2 } else { -2 };
                        let cur = draft.render_distance as i16 + delta;
                        draft.render_distance = if cur > 32 {
                            4
                        } else if cur < 4 {
                            32
                        } else {
                            cur as u8
                        };
                    }
                    OptionId::Fov => {
                        let delta = if forward { 5.0 } else { -5.0 };
                        let next = draft.fov + delta;
                        draft.fov = if next > 110.0 {
                            50.0
                        } else if next < 50.0 {
                            110.0
                        } else {
                            next
                        };
                    }
                    OptionId::GameMode => draft.creative = !draft.creative,
                    OptionId::Language => draft.toggle_language(),
                    OptionId::DaySpeed => {
                        let speeds = [0.0, 0.5, 1.0, 2.0, 4.0];
                        let idx = speeds
                            .iter()
                            .position(|&v| (v - draft.day_speed).abs() < 0.15)
                            .unwrap_or(2);
                        let next = if forward {
                            (idx + 1) % speeds.len()
                        } else {
                            (idx + speeds.len() - 1) % speeds.len()
                        };
                        draft.day_speed = speeds[next];
                    }
                    OptionId::Gamma => draft.step_gamma(forward),
                    OptionId::Sound => draft.muted = !draft.muted,
                    OptionId::MasterVolume => {
                        draft.master_volume =
                            GameSettings::step_volume(draft.master_volume, forward);
                    }
                    OptionId::MusicEnabled => draft.music_enabled = !draft.music_enabled,
                    OptionId::MusicVolume => {
                        draft.music_volume = GameSettings::step_volume(draft.music_volume, forward);
                    }
                    OptionId::SfxVolume => {
                        draft.sfx_volume = GameSettings::step_volume(draft.sfx_volume, forward);
                    }
                    OptionId::AmbientVolume => {
                        draft.ambient_volume =
                            GameSettings::step_volume(draft.ambient_volume, forward);
                    }
                    OptionId::MusicAlbum => {
                        let albums = assets.music_library.album_names();
                        draft.step_music_album(&albums, forward);
                    }
                    OptionId::NextTrack => {
                        audio.request_next_track(Some(draft.music_album.clone()));
                    }
                    OptionId::ChunkThreads => draft.step_chunk_threads(forward),
                    OptionId::DeferChunkUpdates => {
                        draft.defer_chunk_updates = !draft.defer_chunk_updates;
                    }
                }
                if matches!(id,
                    OptionId::ShaderEffect(_) | OptionId::PostProcessPreset | OptionId::ShadowBudget
                    | OptionId::Shadows | OptionId::Bloom | OptionId::AmbientLight
                    | OptionId::CloudVoronoi | OptionId::CloudPerlin | OptionId::CloudDensity
                    | OptionId::CloudThreshold | OptionId::CausticsThreshold | OptionId::CausticsBrightness
                    | OptionId::CausticsSpeed | OptionId::SunshaftsSamples | OptionId::SunshaftsBlur
                ) {
                    draft.shader_profile_custom = true;
                }
                if need_restart_notice {
                    menu.restart_notice = true;
                }
                if let Some(before) = before {
                    // Minecraft-style panels: apply the change live, the same
                    // work the legacy modal's "Apply Changes" performs.
                    let pack_changed = settings.0.selected_pack != before.selected_pack
                        || settings.0.pbr_format != before.pbr_format;
                    if settings.0.graphics_api != before.graphics_api {
                        menu.restart_notice = true;
                    }
                    crate::render_engine::sync_atomics_from_settings(&settings.0);
                    save_settings(&settings.0);
                    shader_state.enabled = settings.0.shaders_enabled;
                    shader_state.profile =
                        crate::shader_pack::ShaderProfile::from_str(&settings.0.shader_profile);
                    audio.muted = settings.0.muted;
                    audio.clear_album_override();
                    if pack_changed {
                        crate::reload_resource_pack_assets(
                            &settings.0,
                            &mut assets.pack,
                            &mut assets.item_icons,
                            &mut assets.hud_sprites,
                            &mut assets.render_assets,
                            &mut assets.images,
                            assets.compressed_image_formats.0,
                            &mut assets.materials,
                            &mut assets.std_materials,
                        );
                    }
                }
                audio.play(Cue::UiClick);
            }
            OptionAction::Apply => {
                if let Some(draft) = menu.draft_settings.take() {
                    let pack_changed = draft.selected_pack != settings.0.selected_pack
                        || draft.pbr_format != settings.0.pbr_format;
                    let api_changed = draft.graphics_api != settings.0.graphics_api;
                    if api_changed {
                        menu.restart_notice = true;
                    }

                    settings.0 = draft;
                    crate::render_engine::sync_atomics_from_settings(&settings.0);
                    save_settings(&settings.0);
                    shader_state.enabled = settings.0.shaders_enabled;
                    shader_state.profile =
                        crate::shader_pack::ShaderProfile::from_str(&settings.0.shader_profile);
                    audio.muted = settings.0.muted;
                    audio.clear_album_override();

                    if pack_changed {
                        crate::reload_resource_pack_assets(
                            &settings.0,
                            &mut assets.pack,
                            &mut assets.item_icons,
                            &mut assets.hud_sprites,
                            &mut assets.render_assets,
                            &mut assets.images,
                            assets.compressed_image_formats.0,
                            &mut assets.materials,
                            &mut assets.std_materials,
                        );
                    }
                }
                audio.play(Cue::UiClick);
                menu.options_open = false;
                sync_cursor(
                    &mut assets.windows,
                    session.screen != AppScreen::Playing || menu.open,
                );
                return;
            }
            OptionAction::Cancel => {
                audio.clear_album_override();
                audio.play(Cue::UiClick);
                menu.draft_settings = None;
                menu.options_open = false;
                sync_cursor(
                    &mut assets.windows,
                    session.screen != AppScreen::Playing || menu.open,
                );
                return;
            }
        }
    }
}

#[allow(deprecated)]
pub fn main_menu_actions(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut session: ResMut<GameSession>,
    mut settings: ResMut<RuntimeSettings>,
    mut mods: ResMut<ModManager>,
    mut menu: ResMut<MenuState>,
    mut audio: ResMut<AudioState>,
    mut benchmark: ResMut<crate::benchmark::BenchmarkState>,
    mut p: WorldMenuParams,
    mut exit: MessageWriter<AppExit>,
    btns: Query<(&Interaction, &MainMenuBtn)>,
    world_cards: Query<(&Interaction, &WorldCardSlot)>,
) {
    if session.screen != AppScreen::MainMenu || menu.options_open {
        return;
    }

    if session.editing_name
        || session.editing_seed
        || session.editing_server_address
        || session.editing_server_world
    {
        handle_text_input(&keys, &mut session);
    }

    if !mouse.just_pressed(MouseButton::Left) {
        return;
    }

    for (interaction, action) in &btns {
        if *interaction != Interaction::Pressed {
            continue;
        }
        audio.play(Cue::UiClick);
        match *action {
            MainMenuBtn::OpenSingleplayer => {
                session.worlds_cache = save_load::list_worlds();
                if session.selected_world_id.is_none() {
                    session.selected_world_id = session.worlds_cache.first().map(|w| w.id.clone());
                }
                session.menu_page = MainMenuPage::Singleplayer;
            }
            MainMenuBtn::OpenCreateWorld => {
                session.editing_name = false;
                session.editing_seed = false;
                session.menu_page = MainMenuPage::CreateWorld;
            }
            MainMenuBtn::OpenMultiplayer => {
                session.status_message.clear();
                session.menu_page = MainMenuPage::Multiplayer;
            }
            MainMenuBtn::HostServer => {
                session.editing_server_address = false;
                session.editing_server_world = false;
                let address = session.server_address.clone();
                let world_id = session.server_world_name.clone();
                match connect_multiplayer(&address, Some(&world_id)) {
                    Ok(server_info) => {
                        enter_multiplayer_world(
                            server_info,
                            address,
                            &mut session,
                            &mut settings,
                            &mut menu,
                            &mut p,
                        );
                        return;
                    }
                    Err(error) => session.status_message = error,
                }
            }
            MainMenuBtn::JoinServer => {
                session.editing_server_address = false;
                session.editing_server_world = false;
                let address = session.server_address.clone();
                match connect_multiplayer(&address, None) {
                    Ok(server_info) => {
                        enter_multiplayer_world(
                            server_info,
                            address,
                            &mut session,
                            &mut settings,
                            &mut menu,
                            &mut p,
                        );
                        return;
                    }
                    Err(error) => session.status_message = error,
                }
            }
            MainMenuBtn::OpenMods => {
                session.menu_page = MainMenuPage::Mods;
            }
            MainMenuBtn::OpenBenchmark => {
                session.menu_page = MainMenuPage::Benchmark;
            }
            MainMenuBtn::StartBenchmark => {
                benchmark.requested = true;
                benchmark.status = "Preparing the showcase and warming up the renderer...".into();
            }
            MainMenuBtn::OpenOptions => {
                menu.draft_settings = Some(settings.0.clone());
                menu.options_open = true;
            }
            MainMenuBtn::ToggleLanguage => {
                settings.0.toggle_language();
                save_settings(&settings.0);
            }
            MainMenuBtn::BackToTitle => {
                session.editing_name = false;
                session.editing_seed = false;
                session.editing_server_address = false;
                session.editing_server_world = false;
                session.menu_page = MainMenuPage::Title;
            }
            MainMenuBtn::BackToSingleplayer => {
                session.editing_name = false;
                session.editing_seed = false;
                session.editing_server_address = false;
                session.editing_server_world = false;
                session.menu_page = MainMenuPage::Singleplayer;
            }
            MainMenuBtn::EditName => {
                session.editing_name = !session.editing_name;
                session.editing_seed = false;
                session.editing_server_address = false;
                session.editing_server_world = false;
            }
            MainMenuBtn::EditSeed => {
                session.editing_seed = !session.editing_seed;
                session.editing_name = false;
                session.editing_server_address = false;
                session.editing_server_world = false;
            }
            MainMenuBtn::EditServerAddress => {
                session.editing_server_address = !session.editing_server_address;
                session.editing_server_world = false;
                session.editing_name = false;
                session.editing_seed = false;
            }
            MainMenuBtn::EditServerWorld => {
                session.editing_server_world = !session.editing_server_world;
                session.editing_server_address = false;
                session.editing_name = false;
                session.editing_seed = false;
            }
            MainMenuBtn::RandomSeed => {
                session.seed_counter = session
                    .seed_counter
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                session.new_world_seed = ((session.seed_counter >> 24) % 99_999_999).to_string();
                session.editing_name = false;
                session.editing_seed = false;
            }
            MainMenuBtn::ToggleMode => {
                session.new_world_creative = !session.new_world_creative;
            }
            MainMenuBtn::CreateAndPlay => {
                session.editing_name = false;
                session.editing_seed = false;
                let name = if session.new_world_name.trim().is_empty() {
                    format!("World {}", session.worlds_cache.len() + 1)
                } else {
                    session.new_world_name.trim().to_string()
                };
                let seed = parse_seed(&session.new_world_seed);
                let meta = save_load::WorldMetadata::new(name, seed, session.new_world_creative);
                if seed != crate::world::BENCHMARK2_SEED {
                    if let Err(err) = save_load::save_world_meta(&meta) {
                        session.status_message = format!("Could not create world: {err}");
                        continue;
                    }
                }
                session.selected_world_id = (seed != crate::world::BENCHMARK2_SEED)
                    .then(|| meta.id.clone());
                let next_idx = session.worlds_cache.len() + 2;
                session.new_world_name = format!("World {next_idx}");
                crate::enter_world(
                    meta,
                    true,
                    &mut p.commands,
                    &mut p.meshes,
                    &mut p.world,
                    &mut p.streamer,
                    &mut p.entity_map,
                    &p.render_assets,
                    &mut settings,
                    &mut p.day_time,
                    &mut p.inventory,
                    &mut session,
                    &mut menu,
                    &mut p.player_query,
                    &p.chunk_entities,
                    &p.water_entities,
                    &mut p.windows,
                );
                return;
            }
            MainMenuBtn::PrevWorld | MainMenuBtn::NextWorld => {
                if session.worlds_cache.is_empty() {
                    continue;
                }
                let current_idx = session
                    .selected_world_id
                    .as_ref()
                    .and_then(|id| session.worlds_cache.iter().position(|w| &w.id == id))
                    .unwrap_or(0);
                let len = session.worlds_cache.len();
                let next_idx = if matches!(*action, MainMenuBtn::PrevWorld) {
                    (current_idx + len - 1) % len
                } else {
                    (current_idx + 1) % len
                };
                session.selected_world_id = Some(session.worlds_cache[next_idx].id.clone());
            }
            MainMenuBtn::PlaySelected => {
                let Some(sel_id) = session.selected_world_id.clone() else {
                    session.status_message = "No world selected.".to_string();
                    continue;
                };
                let Some(meta) = session
                    .worlds_cache
                    .iter()
                    .find(|w| w.id == sel_id)
                    .cloned()
                else {
                    session.status_message = "Selected world not found.".to_string();
                    continue;
                };
                crate::enter_world(
                    meta,
                    false,
                    &mut p.commands,
                    &mut p.meshes,
                    &mut p.world,
                    &mut p.streamer,
                    &mut p.entity_map,
                    &p.render_assets,
                    &mut settings,
                    &mut p.day_time,
                    &mut p.inventory,
                    &mut session,
                    &mut menu,
                    &mut p.player_query,
                    &p.chunk_entities,
                    &p.water_entities,
                    &mut p.windows,
                );
                return;
            }
            MainMenuBtn::DeleteSelected => {
                let Some(sel_id) = session.selected_world_id.clone() else {
                    continue;
                };
                match save_load::delete_world(&sel_id) {
                    Ok(()) => {
                        session.worlds_cache = save_load::list_worlds();
                        session.selected_world_id =
                            session.worlds_cache.first().map(|w| w.id.clone());
                        session.status_message = "World deleted.".to_string();
                    }
                    Err(err) => {
                        session.status_message = format!("Delete failed: {err}");
                    }
                }
            }
            MainMenuBtn::ReloadMods => {
                *mods = ModManager::discover("mods");
                p.world.0.custom_blocks = mods.blocks.clone();
            }
            MainMenuBtn::OpenModsFolder => {
                open_folder("mods");
            }
            MainMenuBtn::Quit => {
                exit.write(AppExit::Success);
            }
        }
    }

    for (interaction, slot) in &world_cards {
        if *interaction != Interaction::Pressed {
            continue;
        }
        if let Some(world) = session.worlds_cache.get(slot.0) {
            session.selected_world_id = Some(world.id.clone());
            audio.play(Cue::UiClick);
        }
    }
}

fn connect_multiplayer(
    address: &str,
    host_world: Option<&str>,
) -> Result<crate::server::ServerInfo, String> {
    let socket: std::net::SocketAddr = address
        .trim()
        .parse()
        .map_err(|error| format!("Enter a valid IPv4:port address (example 127.0.0.1:21370): {error}"))?;

    if let Some(world_name) = host_world {
        let world_id = crate::server::validate_world_id(world_name.trim())?;
        if let Ok(existing) = crate::server::query_server(address) {
            if existing.world_id == world_id {
                return Ok(existing);
            }
            return Err(format!(
                "Another world ('{}') is already listening at {address}.",
                existing.world_id
            ));
        }

        let executable_name = if cfg!(target_os = "windows") {
            "pbc-server.exe"
        } else {
            "pbc-server"
        };
        let executable = std::env::current_exe()
            .map_err(|error| format!("Could not locate the game executable: {error}"))?
            .parent()
            .map(|directory| directory.join(executable_name))
            .filter(|path| path.is_file())
            .ok_or_else(|| {
                format!(
                    "Dedicated server executable not found beside the game. Build it first with `cargo build --release --bin palmbeachcraft --bin pbc-server`."
                )
            })?;
        let bind = format!("0.0.0.0:{}", socket.port());
        Command::new(executable)
            .arg("--world")
            .arg(&world_id)
            .arg("--bind")
            .arg(bind)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("Could not start the dedicated server: {error}"))?;

        let client_address = if socket.ip().is_unspecified() {
            format!("127.0.0.1:{}", socket.port())
        } else {
            address.trim().to_string()
        };
        for _ in 0..30 {
            if let Ok(info) = crate::server::query_server(&client_address) {
                if info.world_id != world_id {
                    return Err(format!("Connected server hosts unexpected world '{}'.", info.world_id));
                }
                return Ok(info);
            }
            thread::sleep(Duration::from_millis(100));
        }
        return Err(format!("Server did not start listening at {client_address}."));
    }

    crate::server::query_server(address)
}

fn enter_multiplayer_world(
    server_info: crate::server::ServerInfo,
    mut address: String,
    session: &mut GameSession,
    settings: &mut RuntimeSettings,
    menu: &mut MenuState,
    p: &mut WorldMenuParams<'_, '_>,
) {
    if let Ok(socket) = address.parse::<std::net::SocketAddr>() {
        if socket.ip().is_unspecified() {
            address = format!("127.0.0.1:{}", socket.port());
        }
    }
    let display_name = format!("Online - {}", server_info.world_id);
    let meta = save_load::WorldMetadata::new(display_name, server_info.seed, server_info.creative);
    if let Err(error) = save_load::save_world_meta(&meta) {
        session.status_message = format!("Connected, but could not create local session metadata: {error}");
        return;
    }
    session.connected_server = Some(address.clone());
    crate::enter_world(
        meta,
        true,
        &mut p.commands,
        &mut p.meshes,
        &mut p.world,
        &mut p.streamer,
        &mut p.entity_map,
        &p.render_assets,
        settings,
        &mut p.day_time,
        &mut p.inventory,
        session,
        menu,
        &mut p.player_query,
        &p.chunk_entities,
        &p.water_entities,
        &mut p.windows,
    );
    session.connected_server = Some(address.clone());
    p.multiplayer_mirror.server_address = None;
    p.multiplayer_mirror.snapshots = p
        .world
        .0
        .loaded
        .iter()
        .map(|(&key, chunk)| (key, chunk.blocks.clone()))
        .collect();
    session.status_message = format!("Connected to {} ({})", server_info.world_id, address);
}

fn save_settings(settings: &GameSettings) {
    if let Err(error) = settings.save("settings.json") {
        eprintln!("Could not save settings.json: {error}");
    }
}

fn open_folder(path: &str) {
    let _ = fs::create_dir_all(path);
    #[cfg(target_os = "windows")]
    let _ = Command::new("explorer").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(path).spawn();
}

fn parse_seed(raw: &str) -> u64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0xC0FFEE;
    }
    if trimmed.eq_ignore_ascii_case("debug") || trimmed.eq_ignore_ascii_case("pbc-debug") {
        return crate::world::DEBUG_SHOWCASE_SEED;
    }
    if trimmed.eq_ignore_ascii_case("sky") {
        return crate::world::SKYBLOCK_SEED;
    }
    if trimmed.eq_ignore_ascii_case("benchmark2") {
        return crate::world::BENCHMARK2_SEED;
    }
    if trimmed.eq_ignore_ascii_case("flat") {
        return crate::world::SUPERFLAT_SEED;
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        if let Ok(num) = u64::from_str_radix(hex, 16) {
            return num;
        }
    }
    if let Ok(num) = trimmed.parse::<u64>() {
        return num;
    }
    let mut hash = 0xcbf29ce484222325u64;
    for b in trimmed.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn handle_text_input(keys: &ButtonInput<KeyCode>, session: &mut GameSession) {
    if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::Escape) {
        session.editing_name = false;
        session.editing_seed = false;
        session.editing_server_address = false;
        session.editing_server_world = false;
        return;
    }

    let (target, max_len) = if session.editing_server_address {
        (&mut session.server_address, 48)
    } else if session.editing_server_world {
        (&mut session.server_world_name, 40)
    } else if session.editing_name {
        (&mut session.new_world_name, 22)
    } else {
        (&mut session.new_world_seed, 22)
    };

    if keys.just_pressed(KeyCode::Backspace) {
        target.pop();
        return;
    }

    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    if target.len() >= max_len {
        return;
    }

    let mappings: [(KeyCode, char, char); 40] = [
        (KeyCode::KeyA, 'a', 'A'),
        (KeyCode::KeyB, 'b', 'B'),
        (KeyCode::KeyC, 'c', 'C'),
        (KeyCode::KeyD, 'd', 'D'),
        (KeyCode::KeyE, 'e', 'E'),
        (KeyCode::KeyF, 'f', 'F'),
        (KeyCode::KeyG, 'g', 'G'),
        (KeyCode::KeyH, 'h', 'H'),
        (KeyCode::KeyI, 'i', 'I'),
        (KeyCode::KeyJ, 'j', 'J'),
        (KeyCode::KeyK, 'k', 'K'),
        (KeyCode::KeyL, 'l', 'L'),
        (KeyCode::KeyM, 'm', 'M'),
        (KeyCode::KeyN, 'n', 'N'),
        (KeyCode::KeyO, 'o', 'O'),
        (KeyCode::KeyP, 'p', 'P'),
        (KeyCode::KeyQ, 'q', 'Q'),
        (KeyCode::KeyR, 'r', 'R'),
        (KeyCode::KeyS, 's', 'S'),
        (KeyCode::KeyT, 't', 'T'),
        (KeyCode::KeyU, 'u', 'U'),
        (KeyCode::KeyV, 'v', 'V'),
        (KeyCode::KeyW, 'w', 'W'),
        (KeyCode::KeyX, 'x', 'X'),
        (KeyCode::KeyY, 'y', 'Y'),
        (KeyCode::KeyZ, 'z', 'Z'),
        (KeyCode::Digit0, '0', '0'),
        (KeyCode::Digit1, '1', '1'),
        (KeyCode::Digit2, '2', '2'),
        (KeyCode::Digit3, '3', '3'),
        (KeyCode::Digit4, '4', '4'),
        (KeyCode::Digit5, '5', '5'),
        (KeyCode::Digit6, '6', '6'),
        (KeyCode::Digit7, '7', '7'),
        (KeyCode::Digit8, '8', '8'),
        (KeyCode::Digit9, '9', '9'),
        (KeyCode::Space, ' ', ' '),
        (KeyCode::Minus, '-', '_'),
        (KeyCode::Period, '.', '.'),
        (KeyCode::Semicolon, ';', ':'),
    ];
    for (code, lo, hi) in mappings {
        if keys.just_pressed(code) {
            target.push(if shift { hi } else { lo });
            break;
        }
    }
}

#[allow(deprecated)]
fn interactive_button() -> impl Bundle {
    (Button, Interaction::None)
}

// ---------- Loading Screen & Effects & Visibility Sync ----------

pub fn update_loading_screen(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut session: ResMut<GameSession>,
    mut bars: Query<&mut Node, With<LoadingBarFill>>,
    mut phases: Query<(&DynamicText, &mut Text)>,
) {
    if session.screen != AppScreen::Loading {
        return;
    }

    const LOADING_DURATION: f32 = 2.0;
    session.loading_timer += time.delta_secs();
    if session.loading_timer >= 0.45
        && (keys.just_pressed(KeyCode::Space)
            || keys.just_pressed(KeyCode::Enter)
            || mouse.just_pressed(MouseButton::Left))
    {
        session.loading_timer = LOADING_DURATION;
    }

    let progress = (session.loading_timer / LOADING_DURATION).clamp(0.0, 1.0);
    if let Ok(mut fill) = bars.single_mut() {
        fill.width = Val::Percent(progress * 100.0);
    }
    let next = if progress < 0.35 {
        "PalmBeach Engine: Initializing PBR voxel atlas & normal/ORM maps..."
    } else if progress < 0.70 {
        "PalmBeach Engine: Calibrating AMD FidelityFX FSR 4.1.2 / 3.1.6 upscaler..."
    } else {
        "PalmBeach Engine: Preparing 12-biome generator & nighttime menu scene..."
    };
    for (tag, mut text) in &mut phases {
        if matches!(tag, DynamicText::LoadingPhase) {
            set_text_if_changed(&mut text, next);
        }
    }

    if session.loading_timer >= LOADING_DURATION {
        session.screen = AppScreen::Logo;
    }
}

pub fn update_title_effects(
    time: Res<Time>,
    session: Res<GameSession>,
    menu: Res<MenuState>,
    mut transforms: Query<
        (
            &mut UiTransform,
            Option<&TitleLayoutGroup>,
            Option<&TitleSplashNode>,
        ),
        Or<(With<TitleLayoutGroup>, With<TitleSplashNode>)>,
    >,
) {
    if session.screen != AppScreen::MainMenu
        || session.menu_page != MainMenuPage::Title
        || menu.options_open
    {
        return;
    }
    // UiScale is the single source of menu sizing (Auto and manual settings).
    // Never multiply it by a second viewport-dependent shrink on the title root.
    let pulse = 1.0 + (time.elapsed_secs() * 6.0).sin().abs() * 0.08;

    for (mut tr, layout, splash) in &mut transforms {
        if layout.is_some() {
            tr.scale = Vec2::ONE;
        } else if splash.is_some() {
            tr.scale = Vec2::splat(pulse);
        }
    }
}

#[allow(deprecated)]
pub fn update_stone_buttons(
    session: Res<GameSession>,
    menu: Res<MenuState>,
    settings: Res<crate::RuntimeSettings>,
    buttons: Query<&Interaction, With<StoneButton>>,
    actions: Query<&OptionAction>,
    mut parts: Query<
        (
            &StonePart,
            Option<&mut BackgroundColor>,
            Option<&mut TextColor>,
        ),
        (
            Without<HotbarSlotUi>,
            Without<QuickCraftBtn>,
            Without<HeartPip>,
            Without<HungerPip>,
        ),
    >,
) {
    if session.screen == AppScreen::Loading {
        return;
    }
    if session.screen == AppScreen::Playing && !menu.open && !menu.options_open {
        return;
    }
    let view = menu.draft_settings.as_ref().unwrap_or(&settings.0);
    for (part, bg, text_col) in &mut parts {
        let hovered = buttons
            .get(part.owner)
            .is_ok_and(|interaction| *interaction != Interaction::None);
        let disabled = actions
            .get(part.owner)
            .ok()
            .and_then(|a| match a {
                OptionAction::Cycle(id) => option_disabled_reason(*id, view),
                _ => None,
            })
            .is_some();
        match part.role {
            StonePartRole::Body => {
                if let Some(mut bg) = bg {
                    let next = if disabled {
                        rgb_u8(68, 68, 68)
                    } else if hovered {
                        rgb_u8(112, 124, 160)
                    } else {
                        rgb_u8(111, 111, 111)
                    };
                    set_bg_if_changed(&mut bg, next);
                }
            }
            StonePartRole::Highlight => {
                if let Some(mut bg) = bg {
                    let next = if disabled {
                        rgb_u8(90, 90, 90)
                    } else if hovered {
                        rgb_u8(170, 180, 215)
                    } else {
                        rgb_u8(180, 180, 180)
                    };
                    set_bg_if_changed(&mut bg, next);
                }
            }
            StonePartRole::Shadow => {
                if let Some(mut bg) = bg {
                    let next = if disabled {
                        rgb_u8(30, 30, 30)
                    } else if hovered {
                        rgb_u8(52, 58, 86)
                    } else {
                        rgb_u8(50, 50, 50)
                    };
                    set_bg_if_changed(&mut bg, next);
                }
            }
            StonePartRole::TextShadow => {
                if let Some(mut col) = text_col {
                    let next = if disabled {
                        rgb_u8(45, 45, 45)
                    } else if hovered {
                        rgb_u8(63, 63, 40)
                    } else {
                        rgb_u8(63, 63, 63)
                    };
                    if col.0 != next {
                        col.0 = next;
                    }
                }
            }
            StonePartRole::TextMain => {
                if let Some(mut col) = text_col {
                    let next = if disabled {
                        Color::srgb(0.57, 0.57, 0.57)
                    } else if hovered {
                        rgb_u8(255, 255, 160)
                    } else {
                        Color::WHITE
                    };
                    if col.0 != next {
                        col.0 = next;
                    }
                }
            }
        }
    }
}

// ---------- Opisy opcji (tooltip podążający za kursorem) ----------

/// Root of the standalone settings tooltip overlay.
#[derive(Component)]
pub struct OptionTooltip;

/// Text lives on a child; the background and position belong to the root.
#[derive(Component)]
pub(crate) struct OptionTooltipText;

fn desc_badge(score: i8) -> &'static str {
    match score {
        n if n <= -3 => "[---]",
        -2 => "[--]",
        -1 => "[-]",
        0 => "[0]",
        1 => "[+]",
        2 => "[++]",
        _ => "[+++]", // 3+
    }
}

#[allow(dead_code)]
fn badge_suffix(score: i8, lang: UiLanguage) -> String {
    let b = desc_badge(score);
    format!(" {b} {}", tr(lang, match score { 0 => "neutral", n if n > 0 => "lighter", _ => "heavier" }, match score { 0 => "neutralne", n if n > 0 => "lżej", _ => "ciężej" }))
}

// Mapowanie score dla tooltipów — bez dostępu do RuntimeSettings, używamy względnych pozycji w liście wyborów.
// Dla trybów FSR / RenderEngine / ShaderProfile itd. każdy wiersz wyboru dostaje swój badge.
fn fsr_mode_score(mode: crate::settings::FsrMode) -> i8 {
    match mode {
        crate::settings::FsrMode::Off => 0,
        crate::settings::FsrMode::NativeAa => -1,
        crate::settings::FsrMode::UltraQuality => 1,
        crate::settings::FsrMode::Quality => 1,
        crate::settings::FsrMode::Balanced => 2,
        crate::settings::FsrMode::Performance | crate::settings::FsrMode::UltraPerformance => 3,
    }
}
fn fsr_version_score(v: crate::settings::FsrVersion) -> i8 {
    match v {
        crate::settings::FsrVersion::V1 => 2,
        crate::settings::FsrVersion::V2 => 0,
        crate::settings::FsrVersion::V3 => -1,
        crate::settings::FsrVersion::V4 => -2,
    }
}

/// Compare the available choices without changing the setting. Cost guidance
/// is relative to the other choices, not a prediction of measured FPS.
fn option_description(id: OptionId, lang: UiLanguage) -> String {
    use crate::settings::{FsrMode, FsrVersion, GraphicsApi, RenderEngineMode};
    let desc = match id {
        OptionId::GraphicsApi => {
            let choices = GraphicsApi::available().iter().map(|api| {
                let detail = match api {
                    GraphicsApi::Vulkan => tr(lang, "supports the native FSR path on Windows.", "obsługuje natywną ścieżkę FSR w Windows."),
                    GraphicsApi::Dx12 => tr(lang, "Windows alternative; compare on your GPU.", "alternatywa w Windows; porównaj na swoim GPU."),
                    GraphicsApi::OpenGl => tr(lang, "compatibility option, without Solari.", "opcja zgodności, bez Solari."),
                    GraphicsApi::Auto => tr(lang, "lets the game select a backend.", "gra wybiera API automatycznie."),
                };
                format!("{} — {detail} [0]", api.as_str())
            }).collect::<Vec<_>>().join("\n");
            return format!("{}\n{choices}", tr(lang, "Changing the graphics API requires a restart.", "Zmiana API grafiki wymaga restartu."));
        }
        OptionId::RenderEngine => {
            let choices = [
                (RenderEngineMode::Raster, "Future+ — standard lighting with modern effects.", "Future+ — standardowe oświetlenie z nowoczesnymi efektami.", 0),
                (RenderEngineMode::UltraPerformance, "Compatibility — lightest; disables shadows/shaders/FSR.", "Compatibility — najlżejszy; wyłącza cienie/shadery/FSR.", 3i8),
                (RenderEngineMode::Raytracing, "Solari RT — raytraced GI; Max preset is Pathtracing Overdrive [BOSS].", "Solari RT — GI śledzone promieniami; Max preset to Pathtracing Overdrive [BOSS].", -3),
            ];
            return choices.iter().map(|&(mode, en, pl, s)| {
                format!("{} {} — {}", desc_badge(s), mode.label_localized(lang), tr(lang, en, pl))
            }).collect::<Vec<_>>().join("\n");
        }
        OptionId::SolariPrimary => tr(lang,
            "Auto [0] / 1 [++] / 2 [+] / 4 [-] / 8 [---] — more direct-light samples reduce noise at a higher GPU cost.",
            "Auto [0] / 1 [++] / 2 [+] / 4 [-] / 8 [---] — więcej próbek światła bezpośredniego zmniejsza szum, ale zwiększa koszt GPU.",
        ),
        OptionId::SolariSecondary => tr(lang,
            "Auto [0] / 1 [++] / 2 [+] / 4 [-] / 8 [---] — more samples at each bounce reduce indirect-light noise at a higher GPU cost.",
            "Auto [0] / 1 [++] / 2 [+] / 4 [-] / 8 [---] — więcej próbek na odbicie zmniejsza szum światła pośredniego, ale zwiększa koszt GPU.",
        ),
        OptionId::SolariBounces => tr(lang,
            "Auto [0] / 1 [++] / 2 [+] / 3 [-] / 4 [--] / 5 [---] — more bounces improve indirect light and reflections, but cost more GPU time.",
            "Auto [0] / 1 [++] / 2 [+] / 3 [-] / 4 [--] / 5 [---] — więcej odbić poprawia światło pośrednie i odbicia, ale bardziej obciąża GPU.",
        ),
        OptionId::SolariRestir => tr(lang,
            "ReSTIR spatiotemporal resampling (Auto [0] / On [-] / Off [+]). On improves convergence at low sample counts; Off is raw reference.",
            "ReSTIR (Auto [0] / Wł. [-] / Wył. [+]). Włączony poprawia jakość przy małej liczbie próbek; Wył. daje czysty obraz referencyjny.",
        ),
        OptionId::SolariWorldCache => tr(lang,
            "World GI cache quality (Auto [++] / Low [++] / Medium [0] / High [-] / Ultra [--]). Higher tiers reduce noise and flicker at higher GPU cost.",
            "Jakość cache świata GI (Auto [++] / Niski [++] / Średni [0] / Wysoki [-] / Ultra [--]). Wyższe poziomy zmniejszają szum kosztem GPU.",
        ),
        OptionId::SolariGiDistance => tr(lang,
            "Max GI ray distance (Auto [+] / 48 [+] / 96 [0] / 144 [-] / 192 [--]). Longer range lights distant caves/halls at higher GPU cost.",
            "Zasięg promieni GI (Auto [+] / 48 [+] / 96 [0] / 144 [-] / 192 [--]). Większy zasięg doświetla dalsze jaskinie kosztem GPU.",
        ),
        OptionId::SolariRtShadows => tr(lang,
            "Hardware ray-traced direct shadows (On [--] / Off [++]). Off disables primary DI shadow rays for higher FPS.",
            "Sprzętowe cienie bezpośrednie RT (Wł. [--] / Wył. [++]). Wyłączenie oszczędza promienie cieni dla wyższego FPS.",
        ),
        OptionId::SolariRtReflections => tr(lang,
            "Include water surfaces in the RT scene (On / Off). This affects reflections that hit water.",
            "Uwzględnia powierzchnie wody w scenie RT (Wł. / Wył.). Wpływa na odbicia, których promienie trafiają w wodę.",
        ),
        OptionId::SolariColoredGlass => tr(lang,
            "Screen-space color transmission through stained glass over the RT/PT image (On [-] / Off [+]).",
            "Ekranowe barwienie obrazu RT/PT przez kolorowe szkło (Wł. [-] / Wył. [+]).",
        ),
        OptionId::SolariDenoiser => tr(lang,
            "RT/PT denoising & temporal accumulation (Auto [0] / Temporal [-] / Strong [--] / Off [+]). Strong smooths noise at low samples.",
            "Odszumianie i akumulacja czasowa RT/PT (Auto [0] / Czasowe [-] / Silne [--] / Wył. [+]). Silne wygładza szum przy niskich próbkach.",
        ),
        OptionId::SolariPreset => tr(lang,
            "Lite [++] limits RT geometry to nearby chunks (about 64 m), while terrain remains visible at the configured render distance. Balance and Pathtracing Overdrive use the full loaded RT scene.",
            "Lite [++] śledzi promienie w geometrii bliskich chunków (około 64 m). Teren nadal widać do ustawionego zasięgu renderowania. Balance i Pathtracing Overdrive używają całej wczytanej sceny RT.",
        ),
        OptionId::ChunkUpdateLimit => tr(lang,
            "Per-frame chunk update / mesh build limit (1 [+] / 2 [0] / 4 [-] / 6 [--] / 8 [---] / 10 [---]). Higher loads chunks faster but can cause frame spikes.",
            "Limit aktualizacji chunków / budowania meshy na klatkę (1 [+] / 2 [0] / 4 [-] / 6 [--] / 8 [---] / 10 [---]). Wyższy ładuje świat szybciej, ale może powodować spadki FPS.",
        ),
        OptionId::ObjectShadowDistance => tr(lang,
            "Shadow casting distance for non-terrain objects (Off [+] / 24 [+] / 48 [0] / 72 [-] / 96 [--]). Lower saves shadow pass cost; terrain uses Shadow Budget.",
            "Odległość cieni dla obiektów poza terenem (Wył. [+] / 24 [+] / 48 [0] / 72 [-] / 96 [--]). Niższa oszczędza GPU; teren używa budżetu cieni.",
        ),
        OptionId::ObjectLodDistance => tr(lang,
            "LOD / visibility range for non-terrain objects (24 [++] / 48 [+] / 72 [0] / 96 [-] / Unlimited [--]). Shorter range hides distant objects for higher FPS.",
            "Zasięg LOD / widoczności obiektów poza terenem (24 [++] / 48 [+] / 72 [0] / 96 [-] / Bez limitu [--]). Krótszy zasięg ukrywa odległe obiekty dla wyższego FPS.",
        ),
        OptionId::TerrainLighting => tr(lang,
            "Terrain lighting (raster only)\nLite [++] — faster; keeps sky light, torch light and AO.\nPBR [-] — richer materials and lighting; typically a moderate GPU cost versus Lite.",
            "Oświetlenie terenu (tryby rastrowe)\nLekki [++] — poprawia wydajność; zostawia światło nieba, pochodni i AO.\nPBR [-] — bogatsze materiały i światło; zwykle umiarkowanie obciąża GPU względem trybu Lekkiego.",
        ),
        OptionId::PostProcessPreset => tr(lang,
            "Current [0] — keeps camera anti-aliasing and sharpening if enabled.\nNo AA [+] — skips camera anti-aliasing; lighter.\nMinimal [++] — also skips camera sharpening (CAS); lightest.\nThese presets do not turn off FSR or the BSL display transform.",
            "Bieżący [0] — zostawia wygładzanie i wyostrzanie kamery, jeśli są włączone.\nBez AA [+] — pomija wygładzanie kamery; lżejszy.\nMinimalny [++] — pomija też wyostrzanie kamery (CAS); najlżejszy.\nTe presety nie wyłączają FSR ani transformacji obrazu BSL.",
        ),
        OptionId::ShadowBudget => tr(lang,
            "Profile [---] — uses the shadow settings of the shader profile.\n72 m [+] — caps cascade range and map size on higher profiles.\n48 m [++] — shortest range and cheaper filtering; lightest.\nOnly affects raster sun shadows when enabled.",
            "Profil [---] — używa ustawień cieni z profilu shaderów.\n72 m [+] — ogranicza zasięg kaskad i rozmiar mapy na wyższych profilach.\n48 m [++] — najkrótszy zasięg i tańszy filtr; najlżejszy.\nDziała tylko przy włączonych rastrowych cieniach słońca.",
        ),
        OptionId::FsrVersion => {
            let choices = FsrVersion::ALL.iter().rev().map(|&version| {
                let detail = match version {
                    FsrVersion::V4 => tr(lang, "ML upscaling where supported; the heaviest fallback.", "rekonstrukcja ML na zgodnym sprzęcie; najcięższy tryb zastępczy."),
                    FsrVersion::V3 => tr(lang, "temporal; fallback adds sharpening.", "korzysta z poprzednich klatek; tryb zastępczy dodaje wyostrzanie."),
                    FsrVersion::V2 => tr(lang, "temporal; spatial EASU fallback.", "korzysta z poprzednich klatek; zastępczo przestrzenne EASU."),
                    FsrVersion::V1 => tr(lang, "lightest spatial option; no frame history.", "najlżejsza opcja przestrzenna; bez historii klatek."),
                };
                format!("{} {} — {detail}", desc_badge(fsr_version_score(version)), version.label())
            }).collect::<Vec<_>>().join("\n");
            return format!("{}\n{choices}\n{}",
                tr(lang, "FSR version", "Wersja FSR"),
                tr(lang, "If the AMD provider is unavailable, the game uses a spatial fallback. No effect with FSR Off.", "Gdy dostawca AMD jest niedostępny, gra używa skalowania przestrzennego. Bez efektu przy FSR Off."));
        }
        OptionId::Fsr => {
            let choices = FsrMode::ALL.iter().map(|&mode| {
                let detail = match mode {
                    FsrMode::Off => tr(lang, "native rendering; no upscaling.", "natywna rozdzielczość; bez skalowania."),
                    FsrMode::NativeAa => tr(lang, "native AA (no upscaling, FSR anti-aliasing only).", "natywny AA (bez skalowania, tylko wygładzanie FSR)."),
                    FsrMode::UltraQuality => tr(lang, "closest to native resolution.", "najbliżej natywnej rozdzielczości."),
                    FsrMode::Quality => tr(lang, "prioritizes detail.", "stawia na szczegóły."),
                    FsrMode::Balanced => tr(lang, "middle ground.", "kompromis jakości i wydajności."),
                    FsrMode::Performance => tr(lang, "lighter on the GPU, less detail.", "lżej dla GPU, mniej szczegółów."),
                    FsrMode::UltraPerformance => tr(lang, "fewest pixels, biggest loss of detail.", "najmniej pikseli i największa utrata detali."),
                };
                format!("{} {} — {detail}", desc_badge(fsr_mode_score(mode)), mode.label())
            }).collect::<Vec<_>>().join("\n");
            return format!("{}\n{choices}", tr(lang, "Internal resolution (% of width and height) — Native AA = 100% + FSR AA only", "Rozdzielczość wewnętrzna (% szerokości i wysokości) — Native AA = 100% + tylko AA z FSR"));
        }
        OptionId::MotionBlur => tr(lang,
            "Off [+] — no motion blur; cheapest.\nLow [-] / Medium [-] / High [--] — progressively stronger blur and more samples. High is the most expensive when the effect is active.",
            "Off [+] — bez rozmycia ruchu; najlżej.\nLow [-] / Medium [-] / High [--] — coraz mocniejsze rozmycie i więcej próbek. High kosztuje najwięcej, gdy efekt jest aktywny.",
        ),
        OptionId::AntiLag => tr(
            lang,
            "Vulkan VK_AMD_anti_lag input-to-present pacing.\nDriver — follows AMD Adrenalin driver control.\nOn — forces Anti-Lag active.\nOff — disables Anti-Lag.",
            "Synchronizacja opóźnienia wejścia przez Vulkan VK_AMD_anti_lag.\nSterownik — podąża za ustawieniem sterownika AMD Adrenalin.\nWł. — wymusza Anti-Lag.\nWył. — wyłącza Anti-Lag.",
        ),
        OptionId::Resolution => {
            let choices = crate::settings::RESOLUTION_PRESETS.iter()
                .map(|(w, h)| format!("{w}×{h}"))
                .collect::<Vec<_>>().join(" · ");
            return format!("{}\n{choices}", tr(lang,
                "Window sizes: smaller renders fewer pixels and usually costs less GPU time. Borderless fullscreen uses the monitor output.",
                "Rozmiary okna: niższa rozdzielczość to mniej pikseli i zwykle mniejszy koszt GPU. Pełny ekran bez ramek używa rozdzielczości monitora."));
        }
        OptionId::DisplayMode => tr(lang,
            "Windowed — uses the selected window size.\nFullscreen — borderless, uses the monitor resolution. At the same resolution neither is inherently faster.",
            "Okno — używa wybranego rozmiaru okna.\nPełny ekran — bez ramek, używa rozdzielczości monitora. Przy tej samej rozdzielczości żaden tryb nie jest z założenia szybszy.",
        ),
        OptionId::FrameLimit => {
            let choices = crate::settings::FRAME_LIMIT_PRESETS.iter().copied()
                .filter(|value| value.parse::<u32>().is_ok()).collect::<Vec<_>>().join(" / ");
            return format!("{choices} FPS — {}", tr(lang,
                "lower caps can save power.\nVSync — syncs to the display; less tearing, may add latency.\nUnlimited — no cap; can use more CPU/GPU.",
                "niższy limit może ograniczyć zużycie energii.\nVSync — synchronizacja z ekranem; mniej rozrywania obrazu, możliwe większe opóźnienie.\nUnlimited — bez limitu; może bardziej obciążyć CPU/GPU."));
        }
        OptionId::Shadows => tr(lang, "Off [++] — lighter.\nOn [-] — sun shadows; can cost GPU time. Compatibility Mode disables them.", "Off [++] — lżej.\nOn [-] — cienie słońca; mogą obciążać GPU. Tryb kompatybilności je wyłącza."),
        OptionId::Bloom => tr(lang, "Off [+] — no glow; lighter.\nOn [-] — bright surfaces glow; an extra GPU effect when active.", "Off [+] — bez poświaty; lżej.\nOn [-] — poświata jasnych powierzchni; dodatkowy efekt GPU, jeśli jest aktywny."),
        OptionId::AmbientLight => tr(lang, "0–200% [0]: ambient brightness, 100% is the default. Lowering brightness doesn't turn off lighting calculations.", "0–200% [0]: jasność światła otoczenia, 100% to wartość domyślna. Zmniejszenie jasności nie wyłącza obliczeń oświetlenia."),
        OptionId::Gamma => tr(lang, "0.6–1.6 [0]: adjusts image brightness. No meaningful FPS difference is expected.", "0,6–1,6 [0]: zmienia jasność obrazu. Nie powinno istotnie wpływać na FPS."),
        OptionId::ShaderProfile => tr(lang,
            "Low [++] — lightest; smallest shadow maps.\nMedium [0] — larger shadow maps.\nHigh [-] — enables higher-tier effects like ambient occlusion and fog when allowed.\nUltra [--] — largest shadow maps; also permits depth of field. Usually the heaviest.",
            "Low [++] — najlżejszy; najmniejsze mapy cieni.\nMedium [0] — większe mapy cieni.\nHigh [-] — umożliwia m.in. okluzję otoczenia i mgłę wolumetryczną.\nUltra [--] — największe mapy cieni; pozwala też na głębię ostrości. Zwykle najcięższy.",
        ),
        OptionId::PbrFormat => tr(lang,
            "Auto — detects the format.\nlabPBR / seusPBR — force the pack's material format. Match the pack rather than choosing for FPS.",
            "Auto — wykrywa format.\nlabPBR / seusPBR — wymuszają format materiałów paczki. Wybierz format zgodny z paczką, nie pod FPS.",
        ),
        OptionId::RenderDistance => tr(lang, "Lower [++] (≤6) / [++] — fewer loaded chunks, less CPU/GPU work and memory.\nHigher [---] (≥18) — see farther, at a higher cost, especially when moving.", "Mniej [++] (≤6) — mniej wczytanych chunków, pracy CPU/GPU i zużytej pamięci.\nWięcej [---] (≥18) — widzisz dalej kosztem wydajności, zwłaszcza w ruchu."),
        OptionId::Fov => tr(lang, "50°–110°: wider view shows more of the world and can render more geometry. Narrow [+] / Medium [0] / Wide [-].", "50°–110°: szerszy kąt odsłania więcej świata i może zwiększyć ilość rysowanej geometrii. Wąski [+] / Średni [0] / Szeroki [-]."),
        OptionId::GameMode => tr(lang, "Survival — collect resources and survive.\nCreative — free building and flight.", "Survival — zbieranie zasobów i przetrwanie.\nCreative — swobodne budowanie i latanie."),
        OptionId::Language => tr(lang, "English / Polski — interface language.", "English / Polski — język interfejsu."),
        OptionId::DaySpeed => tr(lang, "0× pauses the day/night cycle. 0.5× / 1× / 2× / 4× changes its speed, not graphics quality.", "0× zatrzymuje cykl dnia i nocy. 0,5× / 1× / 2× / 4× zmienia jego tempo, nie jakość grafiki."),
        OptionId::ResourcePack => tr(lang, "Built-in uses the game's textures. High-resolution packs can use more VRAM.", "Built-in używa tekstur gry. Paczki o wyższej rozdzielczości mogą zajmować więcej VRAM."),
        OptionId::ShaderPack => tr(lang, "Off [++] — disables built-in shader effects, usually lighter.\nOn [--] — enables the effects selected in the shader menu.", "Off [++] — wyłącza wbudowane efekty, zwykle lżej.\nOn [--] — pozwala działać efektom wybranym w menu shaderów."),
        OptionId::SunshaftsSamples => {
            let choices = GameSettings::SHAFT_SAMPLE_OPTIONS.map(|n| n.to_string()).join(" / ");
            return format!("{choices} — {}", tr(lang, "more samples give smoother light shafts but cost GPU time.", "więcej próbek wygładza promienie, ale zwiększa koszt GPU."));
        }
        OptionId::SunshaftsBlur => tr(lang, "Off — uses the unblurred path.\nLow / Medium / High — progressively wider blur, not more blur samples.", "Off — promienie bez rozmycia.\nLow / Medium / High — coraz szersze rozmycie, ale bez zwiększania liczby próbek rozmycia."),
        OptionId::CloudVoronoi => tr(lang,
            "Cloud Voronoi — blends in rounded cloud cells.\n0% — skips Voronoi calculations; lightest.\n14 / 28 / 50 / 75 / 100% — all use the same Voronoi calculation where needed; the value changes the blend, not the sample count. 100% is not lighter than 0%.",
            "Voronoi chmur — dodaje zaokrąglone komórki do kształtu chmur.\n0% — pomija obliczenia Voronoi; najlżejsze.\n14 / 28 / 50 / 75 / 100% — uruchamiają te same obliczenia Voronoi tam, gdzie są potrzebne. Zmienia się udział efektu, nie liczba próbek. 100% nie jest lżejsze od 0%.",
        ),
        OptionId::CloudPerlin => tr(lang,
            "0% — ignores the fine noise in the cloud shape.\n14 / 28 / 50 / 75 / 100% — adds more irregularity. The noise is sampled even at 0%, so this is not a direct GPU quality slider.",
            "0% — drobny szum nie wpływa na kształt chmur.\n14 / 28 / 50 / 75 / 100% — coraz więcej nieregularności. Shader pobiera próbki szumu także przy 0%, więc to nie jest bezpośrednia regulacja kosztu GPU.",
        ),
        OptionId::ClassicClouds => tr(lang,
            "Classic 2D replaces volumetric clouds with a simple blocky layer in Voxel and RT, even with shaders off. Volumetric restores the existing cloud settings.",
            "Klasyczne 2D zastępują chmury wolumetryczne prostą kanciastą warstwą w Voxel i RT, także przy wyłączonych shaderach. Tryb wolumetryczny przywraca poprzednie ustawienia."),
        OptionId::CloudDensity => tr(lang, "25–200%: low makes clouds thinner, high makes them more opaque. 100% is the default. Cost can vary with coverage; it is not a quality preset.", "25–200%: niskie wartości dają cieńsze chmury, wysokie zwiększają ich nieprzezroczystość. 100% to domyślna gęstość. Koszt może zależeć od pokrycia, to nie preset jakości."),
        OptionId::RainDensity => tr(lang,
            "0% — disables rain. 50 / 100 / 150 / 200% — adjusts the number of spatial rain drops around the camera. Higher density costs more GPU time.",
            "0% — wyłącza deszcz. 50 / 100 / 150 / 200% — zmienia liczbę przestrzennych kropli wokół kamery. Większa gęstość bardziej obciąża GPU.",
        ),
        OptionId::StormDarkening => tr(lang,
            "Sets how strongly rain darkens daylight, ambient light, fog and cloud cover. 0% keeps the clear-weather lighting; 100% gives the strongest overcast storm.",
            "Ustawia siłę przyciemnienia światła dziennego, otoczenia, mgły i pokrywy chmur podczas deszczu. 0% zachowuje oświetlenie pogodne; 100% daje najmocniejszy mrok burzowy.",
        ),
        OptionId::CloudThreshold => tr(lang, "25–75%: low allows more cloud coverage; high leaves more clear sky. Cost can vary with the scene.", "25–75%: niższy próg daje więcej chmur, wyższy odsłania więcej nieba. Koszt może się zmieniać zależnie od sceny."),
        OptionId::CausticsThreshold => tr(lang, "12–70%: higher values keep only the strongest underwater light patterns. Does not change the number of samples.", "12–70%: wyższy próg zostawia tylko najsilniejsze wzory światła pod wodą. Nie zmienia liczby próbek."),
        OptionId::CausticsBrightness => tr(lang, "15–100%: intensity of underwater light patterns. Lower values don't disable the effect.", "15–100%: siła świetlnych wzorów pod wodą. Niższa wartość nie wyłącza efektu."),
        OptionId::CausticsSpeed => tr(lang, "50–400%: higher values animate underwater light patterns faster, without adding samples.", "50–400%: wyższe wartości przyspieszają animację świetlnych wzorów pod wodą bez dodawania próbek."),
        OptionId::Sound => tr(lang, "On — game audio.\nOff — mute the game.", "On — dźwięk gry.\nOff — wyciszenie gry."),
        OptionId::MusicEnabled => tr(lang, "On — play music.\nOff — no music; leaves other sounds enabled.", "On — odtwarza muzykę.\nOff — wyłącza muzykę, ale nie inne dźwięki."),
        OptionId::MasterVolume => tr(lang, "0–100%, in steps of 10% — all game audio.", "0–100%, co 10% — wszystkie dźwięki gry."),
        OptionId::MusicVolume => tr(lang, "0–100%, in steps of 10% — music volume.", "0–100%, co 10% — głośność muzyki."),
        OptionId::SfxVolume => tr(lang, "0–100%, in steps of 10% — effects such as footsteps and blocks.", "0–100%, co 10% — efekty, np. kroki i dźwięki bloków."),
        OptionId::AmbientVolume => tr(lang, "0–100%, in steps of 10% — ambient sounds such as wind and caves.", "0–100%, co 10% — dźwięki otoczenia, np. wiatr i jaskinie."),
        OptionId::MusicAlbum => tr(lang, "All plays from every album. Select an album to limit the playlist.", "All odtwarza utwory ze wszystkich albumów. Wybierz album, by zawęzić listę."),
        OptionId::NextTrack => tr(lang, "Skip to the next music track.", "Przeskakuje do następnego utworu."),
        OptionId::ChunkThreads => tr(lang, "Auto — chooses the worker count from your CPU.\n2 / 4 / 6 / 8 — more workers can load terrain faster but compete with the main thread. Applied at startup.", "Auto — dobiera liczbę wątków do procesora.\n2 / 4 / 6 / 8 — więcej wątków może szybciej wczytywać teren, ale zostawia mniej czasu CPU dla gry. Zmiana działa po restarcie."),
        OptionId::DeferChunkUpdates => tr(lang, "Off — rebuilds are scheduled during loading.\nOn — postpones rebuilds while chunks stream in; can reduce frame spikes, but visible updates may arrive later.", "Off — przebudowy są planowane także podczas wczytywania.\nOn — odracza przebudowy przy wczytywaniu chunków; może zmniejszyć przycięcia, ale teren może odświeżać się później."),
        OptionId::RtCloud(option) => match option {
            RtCloudOption::Enabled => tr(lang,
                "Dedicated Solari RT volumetric clouds. Raster cloud shaders stay disabled in RT mode.",
                "Osobne chmury wolumetryczne Solari RT. Rastrowe shadery chmur pozostają wyłączone w trybie RT."),
            RtCloudOption::BaseHeight => tr(lang, "Cloud layer base height in world blocks (120–260 m).", "Wysokość podstawy warstwy chmur w blokach świata (120–260 m)."),
            RtCloudOption::TopHeight => tr(lang, "Cloud layer top height; stays at least 16 m above the base.", "Górna granica chmur; co najmniej 16 m nad podstawą."),
            RtCloudOption::Density => tr(lang, "Cloud extinction density (25–200%). Higher density produces thicker clouds and stronger shadows.", "Gęstość ekstynkcji chmur (25–200%). Większa wartość daje grubsze chmury i mocniejsze cienie."),
            RtCloudOption::WindSpeed => tr(lang, "Cloud advection speed (0–200%). The cloud field moves with world time.", "Prędkość przesuwania chmur (0–200%). Pole chmur porusza się wraz z czasem świata."),
            RtCloudOption::ShadowStrength => tr(lang, "Strength of the low-resolution cloud transmittance shadow map. Ambient fill is preserved.", "Siła cieni z mapy transmitancji chmur o niskiej rozdzielczości. Światło ambientowe pozostaje."),
            RtCloudOption::Steps => tr(lang, "Maximum adaptive raymarch steps (8–48). Lower is faster; higher reduces noise and banding.", "Maksymalna liczba adaptacyjnych kroków raymarchingu (8–48). Mniej przyspiesza, więcej ogranicza szum i pasy."),
        },
        OptionId::RtFx(option) => match option {
            RtFxOption::Tonemapper => tr(lang,
                "HDR output is on in Solari RT. Switch the display transform between ACES and AgX.",
                "HDR jest włączone w Solari RT. Zmień transformację obrazu między ACES i AgX."),
            RtFxOption::Bloom => tr(lang,
                "Subtle HDR highlight bloom. This is separate from raster shader bloom.",
                "Subtelna poświata jasnych punktów HDR. To osobne ustawienie od bloom w shaderach rastrowych."),
            RtFxOption::BloomStrength => tr(lang,
                "Bloom intensity from 3% to 12%; lower values keep highlights restrained.",
                "Siła bloom od 3% do 12%; niskie wartości ograniczają poświatę."),
            RtFxOption::DepthOfField => tr(lang,
                "Optional Gaussian depth of field. It costs GPU time; disabled by default.",
                "Opcjonalna, gaussowska głębia ostrości. Obciąża GPU; domyślnie wyłączona."),
            RtFxOption::FocusDistance => tr(lang,
                "Focus distance in world meters (8–64 m). Used only when RT depth of field is enabled.",
                "Odległość ostrości w metrach świata (8–64 m). Działa tylko przy włączonej głębi RT."),
            RtFxOption::ColorGrade => tr(lang,
                "Choose a subtle neutral, warm, cool or cinematic camera grade for Solari RT only.",
                "Wybierz subtelny neutralny, ciepły, chłodny lub kinowy grade obrazu tylko dla Solari RT."),
        },
        OptionId::ShaderEffect(ShaderEffect::SunShafts) => tr(lang, "Off — no light shafts.\n1×–6× — stronger light shafts, not more samples. Use the sample setting to change quality and cost.", "Off — wyłącza promienie.\n1×–6× — wzmacnia smugi, nie zwiększa liczby próbek. Jakość i koszt reguluje opcja próbek."),
        OptionId::ShaderEffect(ShaderEffect::Clouds) => tr(lang,
            "Off [+] — skips volumetric clouds; lighter.\nOn [--] — renders three-dimensional clouds; can noticeably cost GPU time.",
            "Off [+] — pomija chmury wolumetryczne; lżej.\nOn [--] — rysuje trójwymiarowe chmury; może zauważalnie obciążyć GPU.",
        ),
        OptionId::ShaderEffect(ShaderEffect::WaterSsr) => tr(lang,
            "Off [+] — skips screen-space reflections.\nOn [--] — water reflects objects visible on screen; extra GPU work when active.",
            "Off [+] — pomija odbicia SSR.\nOn [--] — woda odbija obiekty widoczne na ekranie; dodatkowa praca GPU, gdy efekt jest aktywny.",
        ),
        OptionId::ShaderEffect(ShaderEffect::IceNormals) => tr(lang,
            "Off [0] — flat ice normals.\nOn [-] — uses the resource pack's normal maps for ice, packed ice and blue ice in the raster shader (Medium or higher).",
            "Off [0] — płaskie normalne lodu.\nOn [-] — używa normalmap paczki dla lodu, zbitego i niebieskiego lodu w shaderze rastrowym (Medium lub wyżej).",
        ),
        OptionId::ShaderEffect(ShaderEffect::Caustics) => tr(lang,
            "Off [+] — no underwater light patterns; lighter.\nOn [--] — simulates moving highlights cast by waves onto submerged blocks.",
            "Off [+] — bez świetlnych wzorów pod wodą; lżej.\nOn [--] — symuluje ruchome refleksy rzucane przez fale na bloki pod wodą.",
        ),
        OptionId::ShaderEffect(ShaderEffect::WaterDisplacement) => tr(lang,
            "Off [+] — flat water geometry.\nOn [-] — moves the surface vertices to shape visible waves; adds vertex work.",
            "Off [+] — płaska geometria wody.\nOn [-] — przesuwa wierzchołki powierzchni, tworząc fale; dodaje pracę shaderowi wierzchołków.",
        ),
        OptionId::ShaderEffect(ShaderEffect::AmbientOcclusion) => tr(lang,
            "Off [+] — skips material AO.\nOn [-] — darkens crevices using material textures where supported, not the chunk mesh AO setting.",
            "Off [+] — pomija AO materiałów.\nOn [-] — przyciemnia zagłębienia na podstawie tekstur materiału, jeśli są dostępne. Nie steruje AO zapisanym w siatce chunków.",
        ),
        OptionId::ShaderEffect(effect) => {
            let (en, pl) = effect.labels();
            return format!("{}\n{}", tr(lang, en, pl), tr(lang, "Off [+] — skip the effect.\nOn [-/--] — allows the effect when supported by the current profile and renderer.", "Off [+] — pomija efekt.\nOn [-/--] — pozwala działać efektowi, jeśli obsługuje go profil i silnik."));
        }
    };
    desc.to_string()
}

fn monitor_output_label(monitor: &bevy::window::Monitor) -> String {
    let refresh = monitor
        .refresh_rate_millihertz
        .map(|rate| format!(" @ {:.0} Hz", f64::from(rate) / 1000.0))
        .unwrap_or_default();
    format!(
        "{}x{}{}",
        monitor.physical_width, monitor.physical_height, refresh
    )
}

/// Timings from the most recent frames while the monitor was visible.
fn frame_window_stats(frames: &VecDeque<f64>) -> Option<(f64, f64, f64, f64)> {
    let latest = *frames.back()?;
    let mut sorted: Vec<_> = frames.iter().copied().collect();
    sorted.sort_unstable_by(f64::total_cmp);
    let average = sorted.iter().sum::<f64>() / sorted.len() as f64;
    let p99_rank = (sorted.len() * 99).div_ceil(100);
    Some((latest, average, sorted[p99_rank - 1], *sorted.last()?))
}

/// Bevy can report overlapping spans and a pass may stop emitting samples
/// after a graphics change. Show the latest fresh spans individually, never as
/// a total frame time or a CPU wait estimate.
fn top_render_scopes(store: Option<&DiagnosticsStore>, suffix: &str, limit: usize) -> String {
    let Some(store) = store else {
        return "N/A".to_string();
    };
    let mut scopes: Vec<_> = store
        .iter()
        .filter_map(|diagnostic| {
            let path = diagnostic
                .path()
                .as_str()
                .strip_prefix("render/")?
                .strip_suffix(suffix)?;
            let sample = diagnostic.measurement()?;
            (sample.time.elapsed() <= Duration::from_secs(1)
                && sample.value.is_finite()
                && sample.value > 0.0)
                .then_some((path, sample.value))
        })
        .collect();
    scopes.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    if scopes.is_empty() {
        return "N/A".to_string();
    }
    scopes
        .into_iter()
        .take(limit)
        .map(|(path, ms)| {
            let leaf = path.rsplit('/').next().unwrap_or(path);
            format!("{} {ms:.2} ms", sanitize_ascii(leaf, 27))
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn push_bounded_sample(history: &mut VecDeque<f64>, value: f64, capacity: usize) {
    if !value.is_finite() || capacity == 0 {
        return;
    }
    if history.len() == capacity {
        history.pop_front();
    }
    history.push_back(value);
}

fn ascii_history_chart(history: &VecDeque<f64>, max_value: f64) -> String {
    const LEVELS: &[u8] = b" .:-=+*#%@";
    const WIDTH: usize = 40;
    if history.is_empty() || max_value <= 0.0 {
        return "collecting...".to_string();
    }
    history
        .iter()
        .skip(history.len().saturating_sub(WIDTH))
        .map(|value| {
            let level = ((value.max(0.0) / max_value).clamp(0.0, 1.0)
                * (LEVELS.len() - 1) as f64)
                .round() as usize;
            LEVELS[level] as char
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn build_advanced_stats_text(
    settings: &GameSettings,
    shader_state: &ShaderPackState,
    monitor: Option<&bevy::window::Monitor>,
    window: Option<&Window>,
    frame_history: &VecDeque<f64>,
    fps_history: &VecDeque<f64>,
    cpu_history: &VecDeque<f64>,
    gpu_history: &VecDeque<f64>,
    update_wall_ms: Option<f64>,
    streamer: Option<&ChunkStreamer>,
    chunk_entities: Option<&crate::ChunkEntityMap>,
    benchmark_active: bool,
    diagnostics: Option<&DiagnosticsStore>,
    system_info: Option<&SystemInfo>,
    adapter_info: Option<&RenderAdapterInfo>,
    cpu_threads: &[f32],
    show_core_usage: bool,
    cpu_work_ms_per_frame: Option<f64>,
    gpu_metrics: &GpuMetrics,
    app_vram_allocated: Option<u64>,
    app_vram_reserved: Option<u64>,
) -> String {
    let (frame_summary, frame_tails) = frame_window_stats(frame_history).map_or_else(
        || ("Collecting samples...".to_string(), "".to_string()),
        |(latest, avg, p99, max)| {
            (
                format!("{:.0} FPS avg | last {latest:.2} ms | avg {avg:.2} ms", 1000.0 / avg),
                format!("P99 {p99:.2} ms | max {max:.2} ms | {} frames", frame_history.len()),
            )
        },
    );
    let metric_line = |label: &str, history: &VecDeque<f64>, scale: f64| {
        let current = history
            .back()
            .map(|value| format!("{value:>5.1}"))
            .unwrap_or_else(|| "  N/A".to_string());
        format!("{label:<4} {current}  [{}]", ascii_history_chart(history, scale))
    };
    let performance_history = format!(
        "RECENT HISTORY  (left=older, right=newer; 0.5 s/sample)\n{}  (0-240 FPS)\n{}  (0-100% app CPU)\n{}  (0-100% GPU busy)",
        metric_line("FPS", fps_history, 240.0),
        metric_line("CPU", cpu_history, 100.0),
        metric_line("GPU", gpu_history, 100.0),
    );

    let app_cpu = diagnostics
        .and_then(|store| store.get(&SystemInformationDiagnosticsPlugin::PROCESS_CPU_USAGE))
        .and_then(|diagnostic| diagnostic.smoothed())
        .map(|usage| format!("{usage:.1}%"))
        .unwrap_or_else(|| "N/A".to_string());
    let system_cpu = diagnostics
        .and_then(|store| store.get(&SystemInformationDiagnosticsPlugin::SYSTEM_CPU_USAGE))
        .and_then(|diagnostic| diagnostic.smoothed())
        .map(|usage| format!("{usage:.1}%"))
        .unwrap_or_else(|| "N/A".to_string());
    let app_ram = diagnostics
        .and_then(|store| store.get(&SystemInformationDiagnosticsPlugin::PROCESS_MEM_USAGE))
        .and_then(|diagnostic| diagnostic.value())
        .map(|memory| format!("{memory:.2} GiB"))
        .unwrap_or_else(|| "N/A".to_string());
    let system_ram = diagnostics
        .and_then(|store| store.get(&SystemInformationDiagnosticsPlugin::SYSTEM_MEM_USAGE))
        .and_then(|diagnostic| diagnostic.value())
        .map(|usage| format!("{usage:.1}%"))
        .unwrap_or_else(|| "N/A".to_string());
    let total_ram = system_info
        .map(|info| sanitize_ascii(&info.memory, 20))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "N/A".to_string());
    let cpu_name = system_info
        .map(|info| sanitize_ascii(&info.cpu, 40))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "CPU".to_string());

    let thread_count = if cpu_threads.is_empty() {
        system_info
            .and_then(|info| info.core_count.parse::<usize>().ok())
            .map(|count| format!("{count} logical threads"))
            .unwrap_or_else(|| "logical threads".to_string())
    } else {
        format!("{} logical threads", cpu_threads.len())
    };
    let host_peak = cpu_threads
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, load)| load.is_finite())
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(cpu, usage)| format!("CPU {cpu:02} {usage:.0}% (system-wide)"))
        .unwrap_or_else(|| "sampling...".to_string());
    let core_usage = if show_core_usage {
        if cpu_threads.is_empty() {
            "CPU CORES (F4 to hide): sampling...\n".to_string()
        } else {
            let mut rows = String::from("CPU CORES (host load, F4 to hide):\n");
            for (row, chunk) in cpu_threads.chunks(6).enumerate() {
                let values = chunk.iter().enumerate().map(|(col, load)| {
                    format!("{:02}:{load:>3.0}%", row * 6 + col)
                }).collect::<Vec<_>>().join("  ");
                rows.push_str(&values);
                rows.push('\n');
            }
            rows
        }
    } else {
        "CPU CORES hidden (F4 to show)\n".to_string()
    };
    let cpu_work = cpu_work_ms_per_frame
        .map(|milliseconds| format!("{milliseconds:.2} ms/frame across threads"))
        .unwrap_or_else(|| "sampling...".to_string());

    let gpu_name = adapter_info
        .map(|info| sanitize_ascii(&info.name, 44))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "GPU".to_string());
    let gpu_usage = gpu_metrics.busy_percent.map_or_else(
        || "N/A".to_string(),
        |usage| {
            let engine = gpu_metrics.busy_engine.as_deref().unwrap_or("");
            let source = gpu_metrics.busy_scope.unwrap_or("GPU engine");
            format!("{usage}% {engine} ({source})")
        },
    );
    let update_wall = update_wall_ms.map_or_else(|| "N/A".to_string(), |ms| format!("{ms:.2} ms"));
    let render_cpu = top_render_scopes(diagnostics, "/elapsed_cpu", 1);
    let render_gpu = top_render_scopes(diagnostics, "/elapsed_gpu", 2);
    let app_vram = match (app_vram_allocated, app_vram_reserved) {
        (Some(allocated), Some(reserved)) => format!(
            "App {} allocated / {} reserved",
            format_bytes_iec(allocated),
            format_bytes_iec(reserved)
        ),
        _ => "App allocation N/A".to_string(),
    };
    let system_vram = match (gpu_metrics.vram_used_bytes, gpu_metrics.vram_total_bytes) {
        (Some(used), Some(total)) => format!(
            "System {} / {}",
            format_bytes_iec(used),
            format_bytes_iec(total)
        ),
        (Some(used), None) => format!("System {}", format_bytes_iec(used)),
        _ => "System VRAM N/A".to_string(),
    };

    let engine = crate::render_engine::active_mode().as_str();
    let terrain = if crate::render_engine::lightweight_terrain_for(settings) {
        "Lite"
    } else {
        "PBR"
    };
    let requested = i32::from(settings.render_distance);
    let render_distance = match chunk_entities.map(|chunks| chunks.last_evict_radius) {
        Some(radius) if radius > 0 && radius < requested => format!("{radius}/{requested}"),
        _ => requested.to_string(),
    };
    let post_fx = settings.post_process_preset;
    let shadow_lod = settings.shadow_budget;
    let fsr_enabled = crate::render_engine::fsr_active_for(settings);
    let fsr_status = if fsr_enabled {
        format!(
            "ON | selected {} | {} | active {}",
            settings.fsr_version_enum().label(),
            settings.fsr_mode_enum().short_label(),
            crate::render_engine::fsr::selection_backend_label(settings.fsr_version_enum())
        )
    } else {
        "OFF".to_string()
    };
    let shader_status = if settings.render_engine_mode().uses_raytracing() {
        "RT - shaders"
    } else if settings.active_shader_effects() != 0 {
        shader_state.profile.as_str()
    } else {
        "effects off"
    };
    let monitor_mode = monitor
        .map(monitor_output_label)
        .unwrap_or_else(|| "N/A".to_string());
    let (output, present) = window.map_or_else(
        || ("N/A".to_string(), "N/A".to_string()),
        |window| {
            (
                format!("{}x{}", window.physical_width(), window.physical_height()),
                format!("{:?}", window.present_mode),
            )
        },
    );
    let terrain_lod = if benchmark_active || crate::render_engine::rt_active() {
        "inactive in this mode".to_string()
    } else {
        settings.terrain_lod_radius().map_or_else(
            || "off".to_string(),
            |radius| format!("full detail {radius} chunks"),
        )
    };
    let chunk_jobs = if benchmark_active {
        "paused in benchmark".to_string()
    } else if let Some(streamer) = streamer {
        let (cached, cache_hits) = streamer.cache_stats();
        format!(
            "{} workers | {} in flight | {} ready | RAM {cached}, {cache_hits} hits",
            streamer.worker_count,
            streamer.pending.len() + streamer.rebuilding.len(),
            streamer.ready_count() + streamer.ready_rebuild_count(),
        )
    } else {
        "N/A".to_string()
    };
    let cap = settings.frame_limit_label();
    let mode = if benchmark_active { "BENCHMARK" } else { "LIVE" };

    format!(
        "{mode}  {frame_summary}\n\
         {frame_tails}\n\
         {performance_history}\n\
         OUTPUT  {output} | monitor {monitor_mode}\n\
         PRESENT  {present} requested | cap {cap}\n\
         UPDATE  {update_wall} wall (last completed Update)\n\
         RENDER CPU  {render_cpu}\n\
         RENDER GPU  {render_gpu}\n\
         Spans can overlap; present wait is not measured.\n\
         CPU  {cpu_name} | {thread_count}\n\
         CPU WORK  {cpu_work}\n\
         CPU LOAD  App {app_cpu} | Host {system_cpu} | Peak {host_peak}\n\
         {core_usage}GPU  {gpu_name} | Busy {gpu_usage}\n\
         RAM  {app_ram} app | {system_ram} host of {total_ram}\n\
         VRAM  {app_vram} | {system_vram}\n\
         ENGINE  {engine} | Terrain {terrain} | {render_distance} chunks\n\
         TERRAIN LOD  {terrain_lod}\n\
         CHUNK JOBS  {chunk_jobs}\n\
         FX  {post_fx:?} | Shaders {shader_status} | Shadow LOD {shadow_lod:?}\n\
         FSR  {fsr_status}",
    )
}

fn is_4k_output(width: u32, height: u32) -> bool {
    width >= 3800 && height >= 2000
}

/// Show a non-interactive comparison card for settings, including the chunk sliders.
#[allow(deprecated)]
pub(crate) fn update_option_tooltip(
    settings: Res<RuntimeSettings>,
    menu: Res<MenuState>,
    mc_ui: Res<crate::ui_mc::McUiState>,
    ui_scale: Res<UiScale>,
    mouse: Res<ButtonInput<MouseButton>>,
    pack: Res<ResourcePack>,
    music: Res<crate::audio::MusicLibrary>,
    windows: Query<&Window, With<PrimaryWindow>>,
    buttons: Query<
        (
            &Interaction,
            &InheritedVisibility,
            Option<&OptionAction>,
            Option<&crate::ui_mc::McNav>,
        ),
        Or<(With<OptionAction>, With<crate::ui_mc::McNav>)>,
    >,
    sliders: Query<(
        &crate::ui_mc::GraphicsSlider,
        &bevy::ui::RelativeCursorPosition,
        &InheritedVisibility,
    )>,
    mut tip: Query<(&mut Visibility, &mut Node, &ComputedNode), With<OptionTooltip>>,
    mut label: Query<&mut Text, With<OptionTooltipText>>,
) {
    use crate::ui_mc::{nav_disabled_reason, GraphicsSlider, McPanel};
    let (Ok((mut vis, mut node, computed)), Ok(mut text)) = (tip.single_mut(), label.single_mut()) else {
        return;
    };
    let content = (|| {
        let window = windows.single().ok()?;
        let cursor = window.cursor_position()?;
        if mc_ui.panel.is_none() && !menu.options_open {
            return None;
        }
        let lang = settings.0.ui_language();
        let desc = if let Some(id) = buttons.iter().find_map(|(interaction, visible, action, nav)| {
            if !visible.get() || *interaction != Interaction::Hovered {
                return None;
            }
            match (action, nav) {
                (Some(OptionAction::Cycle(id)), _) => Some(Some(*id)),
                (_, Some(nav)) if nav_disabled_reason(*nav, &settings.0).is_some() => Some(None),
                _ => None,
            }
        }) {
            match id {
                Some(id) => {
                    let mut desc = option_description(id, lang);
                    let opt_view = menu.draft_settings.as_ref().unwrap_or(&settings.0);
                    if let Some(reason) = option_disabled_reason(id, opt_view) {
                        desc = format!("{reason}\n{desc}");
                    }
                    match id {
                        OptionId::ResourcePack => {
                            let packs = pack.available_packs.iter().map(String::as_str)
                                .filter(|name| *name != "Built-in");
                            append_tooltip_choices(&mut desc, lang, std::iter::once("Built-in").chain(packs));
                        }
                        OptionId::MusicAlbum => {
                            let albums = music.album_names();
                            let albums = albums.iter().map(String::as_str)
                                .filter(|name| !name.eq_ignore_ascii_case("All"));
                            append_tooltip_choices(&mut desc, lang, std::iter::once("All").chain(albums));
                        }
                        _ => {}
                    }
                    desc
                }
                None => buttons.iter().find_map(|(interaction, visible, _, nav)| {
                    if !visible.get() || *interaction != Interaction::Hovered { return None; }
                    nav.and_then(|nav| nav_disabled_reason(*nav, &settings.0))
                })?.to_string(),
            }
        } else if mc_ui.panel == Some(McPanel::Video) && !mouse.pressed(MouseButton::Left) {
            let (kind, _, _) = sliders.iter().find(|(_, cursor, visible)| visible.get() && cursor.cursor_over())?;
            match kind {
                GraphicsSlider::Brightness => option_description(OptionId::Gamma, lang),
                GraphicsSlider::GuiScale => tr(lang,
                    "Auto [0] fits the window. 0.75× [+++] – 3.00× [---] are fixed sizes, limited by menu width. Only changes the interface, not 3D resolution. Larger GUI scale is slightly heavier, but this is not a GPU quality setting.",
                    "Auto [0] dopasowuje interfejs do okna. 0,75× [+++] – 3,00× [---] to stałe rozmiary, ograniczone szerokością menu. Nie zmienia rozdzielczości 3D. Większa skala interfejsu jest odrobinę cięższa, ale to nie jest ustawienie jakości GPU.",
                ).to_string(),
                GraphicsSlider::Render => option_description(OptionId::RenderDistance, lang),
                GraphicsSlider::FullDetail => tr(lang,
                    "Off [---] — full detail across the entire render distance; highest terrain cost.\n2 [+++] – 8 [++] — simpler terrain beyond this radius. Smaller radii are lighter.\nIgnored in Solari and the fixed benchmark.",
                    "Wył. [---] — pełne detale w całym zasięgu; największy koszt terenu.\n2 [+++] – 8 [++] — dalej teren jest uproszczony. Mniejszy promień jest lżejszy.\nNie działa w Solari ani w stałym benchmarku.",
                ).to_string(),
            }
        } else {
            return None;
        };
        let scale = ui_scale.0;
        let viewport = window.size() / scale;
        let height = computed.size().y * computed.inverse_scale_factor;
        Some((desc, tooltip_position(cursor / scale, viewport, height)))
    })();
    let Some((desc, (position, width))) = content else {
        vis.set_if_neq(Visibility::Hidden);
        return;
    };
    set_text_if_changed(&mut text, &desc);
    let (left, top, width) = (Val::Px(position.x), Val::Px(position.y), Val::Px(width));
    if (node.left, node.top, node.width) != (left, top, width) {
        node.left = left;
        node.top = top;
        node.width = width;
    }
    vis.set_if_neq(Visibility::Visible);
}

fn append_tooltip_choices<'a>(text: &mut String, lang: UiLanguage, choices: impl Iterator<Item = &'a str>) {
    use std::fmt::Write as _;
    const MAX_SHOWN: usize = 6;
    let mut count = 0;
    for name in choices {
        if count < MAX_SHOWN {
            let _ = write!(text, "\n• {}", name);
        }
        count += 1;
    }
    if count > MAX_SHOWN {
        let _ = write!(text, "\n{} {}", tr(lang, "More choices:", "Dalsze opcje:"), count - MAX_SHOWN);
    }
}

/// Cursor, viewport and UI layout share the same unscaled logical units here.
fn tooltip_position(cursor: Vec2, viewport: Vec2, height: f32) -> (Vec2, f32) {
    const MARGIN: f32 = 4.0;
    const GAP: f32 = 16.0;
    let width = (viewport.x - 2.0 * MARGIN).clamp(0.0, 440.0);
    let place = |pointer: f32, available: f32, size: f32| {
        let after = pointer + GAP;
        let end = (available - size - MARGIN).max(MARGIN);
        let start = if after <= end { after } else { pointer - GAP - size };
        start.clamp(MARGIN, end)
    };
    (Vec2::new(place(cursor.x, viewport.x, width), place(cursor.y, viewport.y, height)), width)
}

pub fn sync_menu_visibility(
    session: Res<GameSession>,
    menu: Res<MenuState>,
    photo_mode: Res<PhotoModeState>,
    mc_ui: Res<crate::ui_mc::McUiState>,
    inventory: Res<InventoryState>,
    inventory_ui: Res<InventoryUiState>,
    settings: Res<RuntimeSettings>,
    benchmark: Res<crate::benchmark::BenchmarkState>,
    fps_tracker: Res<FpsTracker>,
    mut photo_hud_nodes: Query<(&mut Node, &mut Visibility), With<PhotoModeHud>>,
    mut benchmark_nodes: Query<
        (
            &mut Node,
            &mut Visibility,
            Option<&MainMenuBenchmarkPage>,
            Option<&BenchmarkOverlay>,
        ),
        (
            Or<(With<MainMenuBenchmarkPage>, With<BenchmarkOverlay>)>,
            Without<PhotoModeHud>,
        ),
    >,
    mut nodes: Query<
        (
            &mut Node,
            &mut Visibility,
            (
                (
                    Option<&LoadingModal>,
                    Option<&MainMenuModal>,
                    Option<&MainMenuTitlePage>,
                    Option<&MainMenuSingleplayerPage>,
                    Option<&MainMenuCreatePage>,
                    Option<&MainMenuNoticePage>,
                    Option<&MainMenuModsPage>,
                ),
                (
                    Option<&GameplayHud>,
                    Option<&F3StatsPanel>,
                    Option<&SurvivalBarsRoot>,
                    Option<&InventoryModal>,
                    Option<&CreativeCatalogPanel>,
                    Option<&PauseModal>,
                    Option<&OptionsModal>,
                    Option<&DynamicText>,
                    Option<&Text>,
                ),
            ),
        ),
        (
            Or<(
                With<LoadingModal>,
                With<MainMenuModal>,
                With<MainMenuTitlePage>,
                With<MainMenuSingleplayerPage>,
                With<MainMenuCreatePage>,
                With<MainMenuNoticePage>,
                With<MainMenuModsPage>,
                With<GameplayHud>,
                With<F3StatsPanel>,
                With<SurvivalBarsRoot>,
                With<InventoryModal>,
                With<CreativeCatalogPanel>,
                With<PauseModal>,
                With<OptionsModal>,
            )>,
            Without<LoadingBarFill>,
            Without<MiningBarBg>,
            Without<MiningBarFill>,
            Without<XpBarFill>,
            Without<SlotIcon>,
            Without<PhotoModeHud>,
            Without<MainMenuBenchmarkPage>,
            Without<BenchmarkOverlay>,
        ),
    >,
) {
    let loading = session.screen == AppScreen::Loading;
    let main_menu = session.screen == AppScreen::MainMenu && mc_ui.panel.is_none();
    let playing = session.screen == AppScreen::Playing;

    for (
        mut node,
        mut visibility,
        (
            (
                load_m,
                main_m,
                title_p,
                sp_p,
                create_p,
                notice_p,
                mods_p,
            ),
            (
                hud,
                f3_stats,
                surv_bars,
                inv_m,
                creative_p,
                pause_m,
                opts_m,
                dynamic_text,
                panel_text,
            ),
        ),
    ) in &mut nodes
    {
        let show = if session.returning_to_title
            || session.thumbnail_capture_requested
            || session.thumbnail_capture_in_flight
            || session.photo_mode_active
        {
            false
        } else if load_m.is_some() {
            loading
        } else if main_m.is_some() {
            main_menu && !menu.options_open
        } else if title_p.is_some() {
            main_menu && !menu.options_open && session.menu_page == MainMenuPage::Title
        } else if sp_p.is_some() {
            main_menu && !menu.options_open && session.menu_page == MainMenuPage::Singleplayer
        } else if create_p.is_some() {
            main_menu && !menu.options_open && session.menu_page == MainMenuPage::CreateWorld
        } else if notice_p.is_some() {
            main_menu && !menu.options_open && session.menu_page == MainMenuPage::Multiplayer
        } else if mods_p.is_some() {
            main_menu && !menu.options_open && session.menu_page == MainMenuPage::Mods
        } else if f3_stats.is_some() {
            playing
                && !benchmark.is_active()
                && fps_tracker.debug_open
                && !fps_tracker.performance_open
        } else if matches!(dynamic_text, Some(DynamicText::VillageInfo)) {
            playing
                && panel_text
                    .is_some_and(|text| !text.0.trim().is_empty())
        } else if hud.is_some() {
            playing && !benchmark.is_active()
        } else if surv_bars.is_some() {
            playing && !settings.0.creative
        } else if inv_m.is_some() {
            playing && inventory.open && !menu.open && !menu.options_open
        } else if creative_p.is_some() {
            playing && inventory.open && !menu.open && !menu.options_open
                && !inventory_ui.catalog_collapsed
        } else if pause_m.is_some() {
            // MC-style settings panels replace the pause screen while open
            // (otherwise the pause buttons show through the panel's gaps).
            playing
                && menu.open
                && !menu.options_open
                && mc_ui.panel.is_none()
                && !benchmark.is_active()
        } else {
            opts_m.is_some()
                && menu.options_open
                && matches!(session.screen, AppScreen::Playing | AppScreen::MainMenu)
        };

        let display = if show { Display::Flex } else { Display::None };
        let visible = if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if node.display != display {
            node.display = display;
        }
        if *visibility != visible {
            *visibility = visible;
        }
    }

    for (mut node, mut visibility, benchmark_page, benchmark_overlay) in &mut benchmark_nodes {
        let show = if session.returning_to_title
            || session.thumbnail_capture_requested
            || session.thumbnail_capture_in_flight
            || session.photo_mode_active
        {
            false
        } else if benchmark_page.is_some() {
            main_menu && !menu.options_open && session.menu_page == MainMenuPage::Benchmark
        } else {
            benchmark_overlay.is_some() && benchmark.is_active()
        };
        let display = if show { Display::Flex } else { Display::None };
        let visible = if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if node.display != display {
            node.display = display;
        }
        if *visibility != visible {
            *visibility = visible;
        }
    }

    let show_photo_mode_hud = playing
        && session.photo_mode_active
        && !photo_mode.screenshot_pending
        && !session.returning_to_title
        && !session.thumbnail_capture_requested
        && !session.thumbnail_capture_in_flight;
    for (mut node, mut visibility) in &mut photo_hud_nodes {
        node.display = if show_photo_mode_hud {
            Display::Flex
        } else {
            Display::None
        };
        *visibility = if show_photo_mode_hud {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
    }
}

#[cfg(test)]
mod tests {
    use super::{
        catalog_item_description, category_matches, handle_slot_left_click,
        handle_slot_right_click, is_4k_output, monitor_output_label, next_scroll_position,
        parse_seed, CatalogCategory,
    };
    use crate::inventory_crafting::{ItemStack, Recipe};

    #[test]
    fn unchanged_layout_values_do_not_mark_node_changed() {
        use super::*;
        let mut world = World::new();
        let entity = world.spawn(Node {
            width: Val::Px(120.0), right: Val::Px(8.0),
            max_height: Val::Px(400.0), display: Display::None, ..default()
        }).id();
        world.clear_trackers();
        {
            let mut node = world.get_mut::<Node>(entity).unwrap();
            set_width_if_changed(&mut node, Val::Px(120.0));
            set_right_if_changed(&mut node, Val::Px(8.0));
            set_max_height_if_changed(&mut node, Val::Px(400.0));
            set_display_if_changed(&mut node, Display::None);
            assert!(!node.is_changed());
            set_width_if_changed(&mut node, Val::Percent(50.0));
            assert!(node.is_changed());
            assert_eq!(node.width, Val::Percent(50.0));
        }
        world.clear_trackers();
        let mut node = world.get_mut::<Node>(entity).unwrap();
        set_width_if_changed(&mut node, Val::Percent(50.0));
        assert!(!node.is_changed(), "unchanged XP percentage must not dirty layout");
    }

    #[test]
    #[allow(deprecated)]
    fn inventory_search_accepts_e_and_releases_the_shortcut_on_escape() {
        use super::*;

        let mut app = App::new();
        app.insert_resource(GameSession { screen: AppScreen::Playing, ..default() })
            .insert_resource(InventoryState { open: true, ..default() })
            .init_resource::<MenuState>()
            .init_resource::<InventoryUiState>()
            .init_resource::<crate::ui_mc::McUiState>()
            .init_resource::<crate::benchmark::BenchmarkState>()
            .init_resource::<crate::item_debug::ItemDebugState>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .add_message::<KeyboardInput>()
            .add_systems(Update, (toggle_pause, inventory_ui_interactions).chain());

        let world = app.world_mut();
        world.spawn((CatalogSearchField, Interaction::Pressed));
        world.resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.update();
        let world = app.world_mut();
        world.resource_mut::<ButtonInput<MouseButton>>().reset_all();
        world.resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyE);
        world.write_message(KeyboardInput {
            key_code: KeyCode::KeyE,
            logical_key: Key::Character("E".into()),
            state: ButtonState::Pressed,
            text: Some("E".into()),
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
        assert!(app.world().resource::<InventoryState>().open);
        assert_eq!(app.world().resource::<InventoryUiState>().search, "E");

        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.reset_all();
        keys.press(KeyCode::Escape);
        app.update();
        assert!(app.world().resource::<InventoryState>().open);
        assert!(!app.world().resource::<InventoryUiState>().search_focused);

        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.reset_all();
        keys.press(KeyCode::KeyE);
        app.update();
        assert!(!app.world().resource::<InventoryState>().open);
    }

    #[test]
    fn compact_layout_is_idle_until_inputs_change() {
        use super::*;
        let mut app = App::new();
        app.init_resource::<UiScale>()
            .init_resource::<InventoryUiState>()
            .insert_resource(InventoryState { open: true, ..default() })
            .insert_resource(RuntimeSettings(GameSettings::default()))
            .add_systems(Update, layout_compact_inventory);
        let window = app.world_mut().spawn((Window::default(), PrimaryWindow)).id();
        let card = app.world_mut().spawn((Node::default(), CompactInventoryCard)).id();
        app.update();
        app.world_mut().clear_trackers();
        app.update();
        // Use a separate query after the system, without taking a mutable Node.
        assert!(!app.world().get_entity(card).unwrap().get_ref::<Node>().unwrap().is_changed());
        let before = app.world().get::<Node>(card).unwrap().max_height;
        app.world_mut().get_mut::<Window>(window).unwrap().resolution.set(1920.0, 500.0);
        app.update();
        assert_ne!(app.world().get::<Node>(card).unwrap().max_height, before);
    }

    #[test]
    #[allow(deprecated)]
    fn option_tooltip_updates_child_text_and_hides_when_hover_ends() {
        use super::*;
        use crate::ui_mc::{McPanel, McUiState};

        let mut app = App::new();
        let settings = GameSettings { language: "pl".into(), ..default() };
        app.insert_resource(RuntimeSettings(settings))
            .insert_resource(McUiState { panel: Some(McPanel::Video), ..default() })
            .init_resource::<MenuState>()
            .init_resource::<UiScale>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ResourcePack>()
            .init_resource::<crate::audio::MusicLibrary>()
            .add_systems(Update, update_option_tooltip);

        let mut window = Window::default();
        window.set_cursor_position(Some(Vec2::new(100.0, 100.0)));
        let world = app.world_mut();
        world.spawn((window, PrimaryWindow));
        let button = world.spawn((
            Interaction::Hovered,
            InheritedVisibility::VISIBLE,
            OptionAction::Cycle(OptionId::FsrVersion),
        )).id();
        let tip = world.spawn((OptionTooltip, Node::default(), Visibility::Hidden))
            .with_children(|root| { root.spawn((OptionTooltipText, Text::new(""))); })
            .id();
        let label = world.get::<Children>(tip).unwrap().first().copied().unwrap();

        world.run_schedule(Update);
        assert_eq!(world.get::<Visibility>(tip), Some(&Visibility::Visible));
        let text = &world.get::<Text>(label).unwrap().0;
        for version in crate::settings::FsrVersion::ALL {
            assert!(text.contains(version.label()));
        }
        assert!(text.starts_with("Wersja FSR"));

        *world.get_mut::<Interaction>(button).unwrap() = Interaction::None;
        world.run_schedule(Update);
        assert_eq!(world.get::<Visibility>(tip), Some(&Visibility::Hidden));
    }

    #[test]
    fn graphics_availability_keeps_basic_controls_and_gates_dependent_effects() {
        use super::*;
        use crate::settings::RenderEngineMode;
        let mut settings = GameSettings { render_engine: RenderEngineMode::UltraPerformance.as_str().into(), ..default() };
        assert!(option_disabled_reason(OptionId::Gamma, &settings).is_none());
        assert!(option_disabled_reason(OptionId::Fsr, &settings).is_some());
        assert!(option_disabled_reason(OptionId::ShaderPack, &settings).is_some());
        settings.render_engine = RenderEngineMode::Raster.as_str().into();
        settings.shader_effects &= !ShaderEffect::Caustics.bit();
        assert!(option_disabled_reason(OptionId::CausticsThreshold, &settings).is_some());
        settings.shader_effects |= ShaderEffect::Caustics.bit();
        assert!(option_disabled_reason(OptionId::CausticsThreshold, &settings).is_none());
    }

    #[test]
    fn cloud_tooltips_distinguish_weight_from_shader_cost() {
        use super::*;

        let voronoi = option_description(OptionId::CloudVoronoi, UiLanguage::Pl);
        let perlin = option_description(OptionId::CloudPerlin, UiLanguage::Pl);
        assert!(voronoi.contains("0% — pomija obliczenia Voronoi"));
        assert!(voronoi.contains("100% nie jest lżejsze od 0%"));
        assert!(perlin.contains("także przy 0%"));
    }

    #[test]
    fn tooltip_position_flips_near_bottom_right_and_fits_narrow_windows() {
        use super::*;

        assert_eq!(
            tooltip_position(Vec2::new(790.0, 590.0), Vec2::new(800.0, 600.0), 180.0),
            (Vec2::new(334.0, 394.0), 440.0),
        );
        assert_eq!(
            tooltip_position(Vec2::ZERO, Vec2::new(320.0, 240.0), 120.0),
            (Vec2::new(4.0, 16.0), 312.0),
        );
    }

    #[test]
    fn debug_seed_alias_and_hex_are_stable() {
        let seed = crate::world::DEBUG_SHOWCASE_SEED;
        assert_eq!(parse_seed("debug"), seed);
        assert_eq!(parse_seed(" PBC-DEBUG "), seed);
        assert_eq!(parse_seed(&format!("0x{seed:016X}")), seed);
        assert_eq!(parse_seed(&seed.to_string()), seed);
    }

    #[test]
    fn fullscreen_output_reports_ultrawide_resolution_and_refresh() {
        let monitor = bevy::window::Monitor {
            name: Some("Ultrawide".into()),
            physical_width: 3440,
            physical_height: 1440,
            physical_position: bevy::math::IVec2::ZERO,
            refresh_rate_millihertz: Some(175_000),
            scale_factor: 1.0,
            video_modes: Vec::new(),
        };
        assert_eq!(monitor_output_label(&monitor), "3440x1440 @ 175 Hz");
        assert!(!is_4k_output(3440, 1440));
        assert!(is_4k_output(3840, 2160));
    }

    #[test]
    fn creative_catalog_scroll_moves_and_stays_within_content_bounds() {
        assert_eq!(next_scroll_position(100.0, 40.0, 200.0), 60.0);
        assert_eq!(next_scroll_position(10.0, 40.0, 200.0), 0.0);
        assert_eq!(next_scroll_position(190.0, -40.0, 200.0), 200.0);
        assert_eq!(next_scroll_position(40.0, -1.0, -1.0), 0.0);
    }

    #[test]
    fn catalog_categories_match_expected_equipment_and_items() {
        assert!(category_matches(CatalogCategory::Armor, "iron_chestplate"));
        assert!(category_matches(CatalogCategory::Weapons, "diamond_sword"));
        assert!(category_matches(CatalogCategory::Tools, "iron_pickaxe"));
        assert!(category_matches(CatalogCategory::Food, "apple"));
        assert!(category_matches(CatalogCategory::Blocks, "oak_planks"));
        assert!(!category_matches(CatalogCategory::Food, "oak_planks"));
    }

    #[test]
    fn catalog_description_lists_recipe_ingredients() {
        let recipe = Recipe {
            pattern: vec![vec![Some("oak_planks".to_string())]],
            output: ItemStack {
                id: "stick".to_string(),
                count: 4,
            },
        };
        let description = catalog_item_description("stick", &[recipe]);
        assert!(description.contains("Stick x4"));
        assert!(description.contains("Oak Planks x1"));
    }

    #[test]
    fn bucket_items_do_not_merge_or_split_like_regular_stacks() {
        let mut slot = Some(ItemStack {
            id: "water_bucket".into(),
            count: 1,
        });
        let mut held = Some(ItemStack {
            id: "water_bucket".into(),
            count: 1,
        });
        handle_slot_left_click(&mut slot, &mut held);
        assert_eq!(slot.as_ref().unwrap().count, 1);
        assert_eq!(held.as_ref().unwrap().count, 1);

        let mut legacy_stack = Some(ItemStack {
            id: "lava_bucket".into(),
            count: 64,
        });
        let mut held = None;
        handle_slot_right_click(&mut legacy_stack, &mut held);
        assert_eq!(legacy_stack.as_ref().unwrap().count, 63);
        assert_eq!(held.as_ref().unwrap().count, 1);
    }
}
