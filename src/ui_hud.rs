use bevy::{
    app::AppExit,
    asset::RenderAssetUsages,
    diagnostic::{
        DiagnosticsStore, FrameTimeDiagnosticsPlugin, SystemInfo,
        SystemInformationDiagnosticsPlugin,
    },
    ecs::system::SystemParam,
    image::{CompressedImageFormats, ImageSampler, ImageType},
    input::mouse::{MouseScrollUnit, MouseWheel},
    picking::hover::HoverMap,
    prelude::*,
    render::{
        diagnostic::MeshAllocatorDiagnosticPlugin,
        renderer::{RenderAdapterInfo, RenderDevice},
    },
    ui_widgets::Button,
    window::{CursorGrabMode, CursorOptions, PrimaryWindow},
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use crate::{
    audio::{AudioState, Cue},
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

#[derive(Resource, Default)]
pub struct FpsTracker {
    pub elapsed: f32,
    pub frames: u32,
    pub displayed_fps: f32,
    pub debug_open: bool,
    pub vram_poll_elapsed: f32,
    pub cached_vram_alloc_bytes: Option<u64>,
    pub cached_vram_reserved_bytes: Option<u64>,
    pub cached_sys_vram_used: Option<u64>,
    pub cached_sys_vram_total: Option<u64>,
    pub cached_sys_gpu_busy: Option<u8>,
    /// Throttle for the heavy HUD/debug text block (~10 Hz rebuilds).
    pub hud_text_refresh: f32,
}

#[derive(Clone, Copy, Default)]
struct CachedSysGpuMetrics {
    vram_used_bytes: Option<u64>,
    vram_total_bytes: Option<u64>,
    gpu_busy_percent: Option<u8>,
}

fn read_sysfs_u64(path: &Path) -> Option<u64> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn poll_linux_drm_gpu_metrics() -> CachedSysGpuMetrics {
    let mut out = CachedSysGpuMetrics::default();
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("card") || name_str.contains('-') {
            continue;
        }
        let dev = entry.path().join("device");
        let vram_used = read_sysfs_u64(&dev.join("mem_info_vram_used"));
        let vram_total = read_sysfs_u64(&dev.join("mem_info_vram_total"));
        let gpu_busy = read_sysfs_u64(&dev.join("gpu_busy_percent")).map(|v| v.min(100) as u8);
        if vram_total.is_some() || vram_used.is_some() || gpu_busy.is_some() {
            out.vram_used_bytes = vram_used;
            out.vram_total_bytes = vram_total;
            out.gpu_busy_percent = gpu_busy;
            break;
        }
    }
    out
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
pub struct CreativeCatalogScroll;

#[derive(Component)]
pub struct CreativeCatalogBtn(pub usize);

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
    Clouds,
    Shafts,
    Water,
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
    CraftGrid(usize),
    CraftOutput,
}

// ---------- Dynamic Text Tagging (single zero-conflict Text query) ----------

#[derive(Component, Clone, Copy)]
pub enum DynamicText {
    HudInfo,
    HotbarLabel,
    XpLevel,
    HeldItem,
    CreativeHover,
    SlotCount(SlotKind),
    QuickCraftLabel(usize),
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
    OptionsRestartNotice,
    OptionValue(OptionId),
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
    CloudOptions,
    ShaftOptions,
    WaterOptions,
    BackToGame,
    SaveWorld,
    SaveAndQuit,
    ReloadMods,
    OpenModsFolder,
}

// ---------- Interactive Action Enums ----------

#[derive(Component, Clone, Copy)]
pub enum MainMenuBtn {
    OpenSingleplayer,
    OpenCreateWorld,
    OpenMultiplayer,
    EditServerAddress,
    EditServerWorld,
    HostServer,
    JoinServer,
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
    Fsr,
    FsrVersion,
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
    SunshaftsSamples,
    SunshaftsBlur,
    CloudVoronoi,
    CloudPerlin,
    CloudDensity,
    CloudThreshold,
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
}

#[derive(Resource, Default)]
pub struct CreativeHoverState {
    pub hovered_item: Option<&'static str>,
}

// ---------- Setup UI ----------

pub fn setup_ui(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    icons: Res<ItemIconAssets>,
    hud_sprites: Res<HudSpriteAssets>,
    inv: Res<InventoryState>,
) {
    commands.init_resource::<CreativeHoverState>();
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
        DynamicText::HudInfo,
        Text::new(
            "WASD move | LMB mine | RMB place | 1-9 hotbar | E inventory | Esc pause | F3 debug",
        ),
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

    // 5. Inventory & Creative All-Items Modal (E, styled after image-4.png)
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
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(14.0),
                    align_items: AlignItems::Stretch,
                    ..default()
                })
                .with_children(|both| {
                    // Left panel: Classic beveled Minecraft inventory + 3x3 crafting + quick craft
                    both.spawn((
                        Node {
                            flex_direction: FlexDirection::Column,
                            padding: UiRect::all(Val::Px(14.0)),
                            row_gap: Val::Px(10.0),
                            border: UiRect::all(Val::Px(3.0)),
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
                                    DynamicText::HeldItem,
                                    Text::new("Click slot to move items"),
                                    TextFont {
                                        font_size: FontSize::Px(13.0),
                                        ..default()
                                    },
                                    TextColor(rgb_u8(62, 62, 62)),
                                ));
                            });

                        // Crafting 2x2 + Arrow + Output + Compact Quick Craft
                        panel
                            .spawn(Node {
                                flex_direction: FlexDirection::Row,
                                column_gap: Val::Px(12.0),
                                align_items: AlignItems::Center,
                                ..default()
                            })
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

                                // Quick-craft grid
                                craft_row
                                    .spawn((
                                        Node {
                                            width: Val::Px(218.0),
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

                        // Main Inventory 3x9 (slots 9..36)
                        panel
                            .spawn(Node {
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(4.0),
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
                    });

                    // Right panel: Creative All-Items Catalog (image-4.png reference)
                    let items = all_creative_items();
                    both.spawn((
                        CreativeCatalogPanel,
                        Node {
                            height: Val::Vh(82.0),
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
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            ..default()
                        })
                        .with_children(|hdr| {
                            hdr.spawn((
                                DynamicText::TranslatedLabel(LabelKey::CreativeHeader),
                                Text::new("All Items (Creative)"),
                                TextFont {
                                    font_size: FontSize::Px(15.0),
                                    ..default()
                                },
                                TextColor(Color::WHITE),
                            ));
                            hdr.spawn((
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
                            Node {
                                width: Val::Percent(100.0),
                                min_height: Val::Px(0.0),
                                flex_grow: 1.0,
                                flex_shrink: 1.0,
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(3.0),
                                overflow: Overflow::scroll_y(),
                                ..default()
                            },
                            ScrollPosition::default(),
                            CreativeCatalogScroll,
                        ))
                        .with_children(|grid| {
                            for row_chunk in items.chunks(8).enumerate() {
                                let (r_idx, slice) = row_chunk;
                                grid.spawn(Node {
                                    flex_direction: FlexDirection::Row,
                                    column_gap: Val::Px(3.0),
                                    flex_shrink: 0.0,
                                    ..default()
                                })
                                .with_children(|row_node| {
                                    for (c_idx, item_id) in slice.iter().enumerate() {
                                        let global_idx = r_idx * 8 + c_idx;
                                        let mut btn = row_node.spawn((
                                            interactive_button(),
                                            CreativeCatalogBtn(global_idx),
                                            Node {
                                                width: Val::Px(40.0),
                                                height: Val::Px(40.0),
                                                flex_shrink: 0.0,
                                                border: UiRect::all(Val::Px(1.5)),
                                                justify_content: JustifyContent::Center,
                                                align_items: AlignItems::Center,
                                                ..default()
                                            },
                                            BackgroundColor(Color::srgba(0.16, 0.17, 0.21, 0.9)),
                                            BorderColor::all(Color::srgba(0.32, 0.35, 0.42, 0.9)),
                                        ));
                                        btn.with_children(|slot| {
                                            if let Some(handle) = icons.icons.get(*item_id) {
                                                slot.spawn((
                                                    StaticItemIcon((*item_id).to_string()),
                                                    ImageNode::new(handle.clone()),
                                                    Node {
                                                        width: Val::Px(32.0),
                                                        height: Val::Px(32.0),
                                                        ..default()
                                                    },
                                                ));
                                            }
                                        });
                                    }
                                });
                            }
                        });

                        cat.spawn((
                            DynamicText::CreativeHover,
                            Text::new("Hover an item to inspect"),
                            TextFont {
                                font_size: FontSize::Px(12.0),
                                ..default()
                            },
                            TextColor(rgb_u8(255, 240, 150)),
                        ));
                    });
                });
        });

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
                        Val::Px(142.0),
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
                        OptionId::ShaderEffect(ShaderEffect::Clouds),
                        OptionId::ShaderEffect(ShaderEffect::CloudHaze),
                        OptionId::CloudVoronoi,
                        OptionId::CloudPerlin,
                        OptionId::CloudDensity,
                        OptionId::CloudThreshold,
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
                            title_box
                                .spawn(Node {
                                    position_type: PositionType::Relative,
                                    width: Val::Px(900.0),
                                    height: Val::Px(94.0),
                                    justify_content: JustifyContent::Center,
                                    align_items: AlignItems::Center,
                                    ..default()
                                })
                                .with_children(|logo| {
                                    logo.spawn((
                                        ImageNode::new(
                                            asset_server.load("textures/Logo/mainscreen.png"),
                                        ),
                                        Node {
                                            width: Val::Px(900.0),
                                            height: Val::Px(94.0),
                                            ..default()
                                        },
                                    ));
                                });

                            title_box
                                .spawn(Node {
                                    position_type: PositionType::Relative,
                                    width: Val::Px(640.0),
                                    height: Val::Px(78.0),
                                    margin: UiRect::top(Val::Px(3.0)),
                                    ..default()
                                })
                                .with_children(|edition| {
                                    edition.spawn((
                                        ImageNode::new(
                                            asset_server.load("textures/Logo/edition.png"),
                                        ),
                                        Node {
                                            width: Val::Px(640.0),
                                            height: Val::Px(78.0),
                                            ..default()
                                        },
                                    ));
                                    edition
                                        .spawn((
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
                             - AMD FidelityFX FSR 4.1.2 / FSR 4 Lite / 3.1.6 (Auto-Recommended for RT/PT)\n\
                             - Physically Based Rendering (64x Albedo, Normal/Height & ORM Atlas)\n\
                             - Atmospheric Post Pipeline (BSL Filmic Tonemap, Motion Blur, Bloom, SMAA)\n\
                             - 12-Biome Procedural World & Multithreaded Chunk Mesh Streaming",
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
                font_size: FontSize::Px(13.5),
                ..default()
            },
            TextLayout::no_wrap(),
            TextColor(Color::WHITE),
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

// ---------- Input & Gameplay Systems ----------

pub fn toggle_pause(
    keys: Res<ButtonInput<KeyCode>>,
    mut session: ResMut<GameSession>,
    mut menu: ResMut<MenuState>,
    mut inventory: ResMut<InventoryState>,
    mut mc_ui: ResMut<crate::ui_mc::McUiState>,
    item_debug: Res<crate::item_debug::ItemDebugState>,
    mut windows: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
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
    settings: Res<RuntimeSettings>,
    mut scroll_nodes: Query<(&mut ScrollPosition, &ComputedNode), With<CreativeCatalogScroll>>,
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
        || !settings.0.creative
    {
        return;
    }

    let Ok((mut position, computed)) = scroll_nodes.single_mut() else {
        return;
    };
    let max_scroll = ((computed.content_size().y - computed.size().y)
        * computed.inverse_scale_factor())
    .max(0.0);
    position.0.y = next_scroll_position(position.0.y, scroll_delta, max_scroll);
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

    // 5. Creative All-Items Catalog (right panel)
    if settings.0.creative {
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
            if left_click {
                let count = if is_single_stack_item(item_id) { 1 } else { 64 };
                inv_state.held = Some(ItemStack {
                    id: item_id.to_string(),
                    count,
                });
                audio.play(Cue::UiClick);
            } else if r_click {
                match &mut inv_state.held {
                    Some(h)
                        if h.id == item_id && !is_single_stack_item(item_id) && h.count < 64 =>
                    {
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
    } else {
        hover_state.hovered_item = None;
    }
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
    player_query: Query<'w, 's, (&'static Transform, &'static Player)>,
}

#[derive(SystemParam)]
pub struct DebugStatsParams<'w, 's> {
    diagnostics: Option<Res<'w, DiagnosticsStore>>,
    sys_info: Option<Res<'w, SystemInfo>>,
    render_device: Option<Res<'w, RenderDevice>>,
    adapter_info: Option<Res<'w, RenderAdapterInfo>>,
    streamer: Option<Res<'w, ChunkStreamer>>,
    visible_chunks: Query<'w, 's, &'static ViewVisibility, With<ChunkMesh>>,
    visible_water: Query<'w, 's, &'static ViewVisibility, With<ChunkWaterMesh>>,
}

#[allow(clippy::too_many_arguments)]
pub fn refresh_hud(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut fps_tracker: ResMut<FpsTracker>,
    ctx: HudReadContext,
    debug: DebugStatsParams,
    hover_state: Res<CreativeHoverState>,
    icons: Res<ItemIconAssets>,
    hud_sprites: Res<HudSpriteAssets>,
    mut texts: Query<(&DynamicText, &mut Text)>,
    mut panels: HudPanels,
    mut slots: HudSlots,
) {
    let HudReadContext {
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
        player_query,
    } = ctx;
    fps_tracker.elapsed += time.delta_secs();
    fps_tracker.frames += 1;
    if fps_tracker.elapsed >= 0.4 {
        fps_tracker.displayed_fps = fps_tracker.frames as f32 / fps_tracker.elapsed;
        fps_tracker.elapsed = 0.0;
        fps_tracker.frames = 0;
    }
    if session.screen == AppScreen::Playing
        && keys.just_pressed(KeyCode::F3)
        && !session.editing_name
        && !session.editing_seed
    {
        fps_tracker.debug_open = !fps_tracker.debug_open;
        if fps_tracker.debug_open {
            // Poll allocator and DRM sysfs metrics immediately on open.
            fps_tracker.vram_poll_elapsed = 1.0;
        }
    }
    if session.screen == AppScreen::Playing && fps_tracker.debug_open {
        fps_tracker.vram_poll_elapsed += time.delta_secs();
        if fps_tracker.vram_poll_elapsed >= 0.35 {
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
            let sys_gpu = poll_linux_drm_gpu_metrics();
            fps_tracker.cached_sys_vram_used = sys_gpu.vram_used_bytes;
            fps_tracker.cached_sys_vram_total = sys_gpu.vram_total_bytes;
            fps_tracker.cached_sys_gpu_busy = sys_gpu.gpu_busy_percent;
        }
    }
    let fps = fps_tracker.displayed_fps;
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
            SlotKind::CraftGrid(i) => inv_state.crafting_grid.get(i).and_then(Clone::clone),
            SlotKind::CraftOutput => craft_output.clone(),
        }
    };

    // Active settings (draft inside Options, runtime elsewhere)
    let opt_view: &GameSettings = menu.draft_settings.as_ref().unwrap_or(&settings.0);
    let opt_lang = opt_view.ui_language();
    let effective_lang = if menu.options_open { opt_lang } else { lang };

    // Update all DynamicText nodes in a single query pass
    for (tag, mut text) in &mut texts {
        match *tag {
            DynamicText::HudInfo => {
                if session.screen != AppScreen::Playing {
                    continue;
                }
                // The F3 block is a big multi-line string rebuilt from
                // diagnostics; refreshing it every frame forces constant text
                // re-shaping and UI re-extraction. ~10 Hz is plenty.
                fps_tracker.hud_text_refresh -= time.delta_secs();
                if fps_tracker.hud_text_refresh > 0.0 {
                    continue;
                }
                fps_tracker.hud_text_refresh = 0.1;
                if fps_tracker.debug_open {
                    let wx = transform.translation.x.floor() as i32;
                    let wz = transform.translation.z.floor() as i32;
                    let biome = world.0.biome_at(wx, wz);

                    let diag = debug.diagnostics.as_deref();
                    let diag_fps = diag
                        .and_then(|d| d.get(&FrameTimeDiagnosticsPlugin::FPS))
                        .and_then(|d| d.smoothed())
                        .unwrap_or(fps as f64);
                    let avg_fps = diag
                        .and_then(|d| d.get(&FrameTimeDiagnosticsPlugin::FPS))
                        .and_then(|d| d.average())
                        .unwrap_or(diag_fps);
                    let frame_ms = diag
                        .and_then(|d| d.get(&FrameTimeDiagnosticsPlugin::FRAME_TIME))
                        .and_then(|d| d.smoothed())
                        .or_else(|| {
                            let dt = time.delta_secs() as f64;
                            (dt > 0.0).then_some(dt * 1000.0)
                        });
                    let frame_ms_str = frame_ms
                        .map(|ms| format!("{ms:.2} ms"))
                        .unwrap_or_else(|| "N/A".to_string());

                    let app_cpu = diag
                        .and_then(|d| d.get(&SystemInformationDiagnosticsPlugin::PROCESS_CPU_USAGE))
                        .and_then(|d| d.smoothed())
                        .map(|v| format!("{v:.1}%"))
                        .unwrap_or_else(|| "N/A".to_string());
                    let sys_cpu = diag
                        .and_then(|d| d.get(&SystemInformationDiagnosticsPlugin::SYSTEM_CPU_USAGE))
                        .and_then(|d| d.smoothed())
                        .map(|v| format!("{v:.1}%"))
                        .unwrap_or_else(|| "N/A".to_string());
                    let app_ram = diag
                        .and_then(|d| d.get(&SystemInformationDiagnosticsPlugin::PROCESS_MEM_USAGE))
                        .and_then(|d| d.value())
                        .map(|v| format!("{v:.2} GiB"))
                        .unwrap_or_else(|| "N/A".to_string());
                    let sys_ram_pct = diag
                        .and_then(|d| d.get(&SystemInformationDiagnosticsPlugin::SYSTEM_MEM_USAGE))
                        .and_then(|d| d.value())
                        .map(|v| format!("{v:.1}%"))
                        .unwrap_or_else(|| "N/A".to_string());

                    let cpu_name = debug
                        .sys_info
                        .as_deref()
                        .map(|s| sanitize_ascii(&s.cpu, 34))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "CPU".to_string());
                    let cores_str = debug
                        .sys_info
                        .as_deref()
                        .map(|s| sanitize_ascii(&s.core_count, 8))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "?".to_string());
                    let sys_mem_total = debug
                        .sys_info
                        .as_deref()
                        .map(|s| sanitize_ascii(&s.memory, 16))
                        .filter(|s| !s.is_empty());
                    let sys_ram_str = match sys_mem_total {
                        Some(tot) => format!("{sys_ram_pct} of {tot}"),
                        None => sys_ram_pct,
                    };

                    let gpu_name = debug
                        .adapter_info
                        .as_deref()
                        .map(|a| sanitize_ascii(&a.name, 34))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Unknown GPU".to_string());
                    let gpu_backend = debug
                        .adapter_info
                        .as_deref()
                        .map(|a| sanitize_ascii(&format!("{:?}", a.backend), 12))
                        .unwrap_or_else(|| settings.0.graphics_api_enum().as_str().to_string());

                    let mut gpu_ms_sum = 0.0f64;
                    let mut has_gpu_ms = false;
                    if let Some(store) = diag {
                        for d in store.iter() {
                            let path = d.path().as_str();
                            let mut segs = path.split('/');
                            if segs.next() == Some("render")
                                && segs.next().is_some()
                                && segs.next() == Some("elapsed_gpu")
                                && segs.next().is_none()
                            {
                                if let Some(val) = d.smoothed() {
                                    gpu_ms_sum += val;
                                    has_gpu_ms = true;
                                }
                            }
                        }
                    }
                    let gpu_ms = has_gpu_ms.then_some(gpu_ms_sum);
                    let gpu_usage_str = match (fps_tracker.cached_sys_gpu_busy, gpu_ms, frame_ms) {
                        (Some(pct), Some(ms), _) => format!("{pct}% ({ms:.2} ms)"),
                        (Some(pct), None, _) => format!("{pct}%"),
                        (None, Some(ms), Some(fms)) if fms > 0.05 => {
                            let est = ((ms / fms) * 100.0).clamp(0.0, 100.0);
                            format!("~{est:.0}% ({ms:.2} ms)")
                        }
                        (None, Some(ms), _) => format!("{ms:.2} ms"),
                        (None, None, _) => "N/A".to_string(),
                    };

                    let mesh_slabs_bytes = diag
                        .and_then(|d| {
                            d.get(MeshAllocatorDiagnosticPlugin::slabs_size_diagnostic_path())
                        })
                        .and_then(|d| d.value())
                        .map(|v| v.max(0.0) as u64);
                    let mut vram_parts: Vec<String> = Vec::new();
                    if let (Some(alloc), Some(res)) = (
                        fps_tracker.cached_vram_alloc_bytes,
                        fps_tracker.cached_vram_reserved_bytes,
                    ) {
                        vram_parts.push(format!(
                            "Alloc {} / Res {}",
                            format_bytes_iec(alloc),
                            format_bytes_iec(res),
                        ));
                    }
                    if let Some(slabs) = mesh_slabs_bytes {
                        vram_parts.push(format!("MeshSlabs {}", format_bytes_iec(slabs)));
                    }
                    if let Some(sys_used) = fps_tracker.cached_sys_vram_used {
                        if let Some(sys_tot) = fps_tracker.cached_sys_vram_total {
                            vram_parts.push(format!(
                                "Sys {} / {}",
                                format_bytes_iec(sys_used),
                                format_bytes_iec(sys_tot),
                            ));
                        } else {
                            vram_parts.push(format!("Sys {}", format_bytes_iec(sys_used)));
                        }
                    }
                    let vram_str = if vram_parts.is_empty() {
                        "N/A".to_string()
                    } else {
                        vram_parts.join(" | ")
                    };

                    let mut tot_opaque = 0usize;
                    let mut vis_opaque = 0usize;
                    for vis in &debug.visible_chunks {
                        tot_opaque += 1;
                        if vis.get() {
                            vis_opaque += 1;
                        }
                    }
                    let mut tot_water = 0usize;
                    let mut vis_water = 0usize;
                    for vis in &debug.visible_water {
                        tot_water += 1;
                        if vis.get() {
                            vis_water += 1;
                        }
                    }
                    let loaded_chunks = world.0.loaded.len();
                    let dirty_chunks = world.0.dirty_chunks.len();
                    let updating_chunks = debug
                        .streamer
                        .as_deref()
                        .map(|s| {
                            s.pending.len()
                                + s.rebuilding.len()
                                + s.ready_count()
                                + s.ready_rebuild_count()
                        })
                        .unwrap_or(0);

                    let day_len = crate::lighting::DAY_LENGTH_SECS;
                    let phase = day_time.0.rem_euclid(day_len);
                    let day_tag = if phase < day_len * 0.12 {
                        "Dawn"
                    } else if phase < day_len * 0.44 {
                        "Day"
                    } else if phase < day_len * 0.56 {
                        "Dusk"
                    } else if phase < day_len * 0.94 {
                        "Night"
                    } else {
                        "Dawn"
                    };
                    let mins_of_day = ((day_time.0 + 360.0).rem_euclid(day_len)) as u32;
                    let hour = mins_of_day / 60;
                    let minute = mins_of_day % 60;

                    let hand_item = inv_state
                        .inventory
                        .selected_item()
                        .map(|s| sanitize_ascii(&display_name(&s.id), 20))
                        .unwrap_or_else(|| "Empty".to_string());
                    let shader_lbl = if shader_state.enabled {
                        shader_state.profile.as_str()
                    } else {
                        "Off"
                    };
                    let fsr_mode_cur = settings.0.fsr_mode_enum();
                    let fsr_dbg = if fsr_mode_cur == crate::settings::FsrMode::Off {
                        String::from("Off")
                    } else {
                        format!(
                            "{} [{}]",
                            fsr_mode_cur.as_str(),
                            crate::render_engine::fsr::active_backend_label()
                        )
                    };

                    let eng_dbg = crate::render_engine::active_mode().as_str().to_string();

                    let dbg = format!(
                        "PalmBeachCraft F3 Debug | {} | Engine: {} | Seed: 0x{:08X}\n\
                         FPS: {:.0} (avg {:.0}) | Frame: {} | Cap: {} | FSR: {} | Shaders: {}\n\
                         CPU: {} ({}c) | Usage: App {} / Sys {}\n\
                         RAM: App {} | Sys: {}\n\
                         GPU: {} ({}) | Usage: {}\n\
                         VRAM: {}\n\
                         Chunks: Vis {}/{} (Water {}/{}) | Loaded {} | Updating {} | Dirty {}\n\
                         XYZ: {:.1} / {:.1} / {:.1} | Chunk: {}, {} | Biome: {} | {:02}:{:02} ({})\n\
                         HP: {:.0}/20 | Hunger: {:.0}/20 | XP: Lvl {} | Hand: {}",
                        if settings.0.creative {
                            "Creative"
                        } else {
                            "Survival"
                        },
                        eng_dbg,
                        world.0.seed,
                        diag_fps,
                        avg_fps,
                        frame_ms_str,
                        settings.0.frame_limit_label(),
                        fsr_dbg,
                        shader_lbl,
                        cpu_name,
                        cores_str,
                        app_cpu,
                        sys_cpu,
                        app_ram,
                        sys_ram_str,
                        gpu_name,
                        gpu_backend,
                        gpu_usage_str,
                        vram_str,
                        vis_opaque,
                        tot_opaque,
                        vis_water,
                        tot_water,
                        loaded_chunks,
                        updating_chunks,
                        dirty_chunks,
                        transform.translation.x,
                        transform.translation.y,
                        transform.translation.z,
                        wx.div_euclid(16),
                        wz.div_euclid(16),
                        biome.name(),
                        hour,
                        minute,
                        day_tag,
                        player.health,
                        player.hunger,
                        player.xp_level,
                        hand_item,
                    );
                    set_text_if_changed(&mut text, &dbg);
                } else {
                    let next = tr(
                        lang,
                        "WASD move | LMB mine | RMB place | 1-9 hotbar | E inventory | Esc pause | F3 debug",
                        "WASD ruch | LPM kop | PPM postaw | 1-9 pasek | E ekwipunek | Esc pauza | F3 debug",
                    );
                    set_text_if_changed(&mut text, next);
                }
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
                if !inv_state.open || !settings.0.creative {
                    continue;
                }
                let next = match hover_state.hovered_item {
                    Some(id) => display_name(id).to_string(),
                    None => tr(lang, "Hover an item to inspect", "Najedz na przedmiot").to_string(),
                };
                set_text_if_changed(&mut text, &next);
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
                let backend = crate::render_engine::fsr::active_backend_label();
                let eng = crate::render_engine::active_mode().as_str();
                let next = if mode == crate::settings::FsrMode::Off {
                    format!("Engine: {eng} | Upscaling: {backend} (Off)")
                } else {
                    format!(
                        "Engine: {eng} | Upscaling: {backend} ({})",
                        mode.short_label()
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
                    "Host a world or join a server using an IP address and port. Default port: 21370.",
                    "Hostuj swiat lub dolacz do serwera, podajac adres IP i port. Domyslny port: 21370.",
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
            DynamicText::OptionsRestartNotice => {
                let api_changed = opt_view.graphics_api != settings.0.graphics_api;
                let rt_wanted = opt_view.any_rt_requested();
                let hw_rt_ok = crate::render_engine::rt_hardware_supported();
                let fsr_off = opt_view.fsr_mode_enum() == crate::settings::FsrMode::Off;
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
                        "Recommended: Turn ON PalmBeachFSR (Quality/Balanced) for smooth Raytracing / Pathtracing FPS!",
                        "Zalecane: Wlacz PalmBeachFSR (Quality/Balanced) dla plynnego dzialania Raytracingu / Pathtracingu!",
                    )
                } else if rt_wanted {
                    tr(
                        opt_lang,
                        "RT/PT Ready: PalmBeachFSR active (recommended for RT).",
                        "RT/PT Gotowe: PalmBeachFSR aktywne (zalecane dla RT).",
                    )
                } else if fsr_off && opt_view.window_width >= 3000 {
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
                let next =
                    format_option_label(id, opt_view, &pack, &shader_state, &day_time, &audio);
                set_text_if_changed(&mut text, &next);
            }
            DynamicText::TranslatedLabel(key) => {
                let next = translate_label(key, effective_lang);
                set_text_if_changed(&mut text, next);
            }
            DynamicText::StoneLabel { key, .. } => {
                let next = translate_stone_key(key, effective_lang);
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
        xp_node.width = Val::Percent(pct);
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

fn format_option_label(
    id: OptionId,
    s: &GameSettings,
    pack: &ResourcePack,
    _shader_state: &ShaderPackState,
    day_time: &DayTime,
    audio: &AudioState,
) -> String {
    let lang = s.ui_language();
    match id {
        OptionId::GraphicsApi => {
            format!("Graphics API: {}", s.graphics_api_enum().as_str())
        }
        OptionId::RenderEngine => {
            format!(
                "{}: {}",
                tr(lang, "Engine", "Silnik"),
                s.render_engine_mode().label_localized(lang)
            )
        }
        OptionId::Fsr => {
            let fsr = s.fsr_mode_enum();
            if s.any_rt_requested() {
                if fsr == crate::settings::FsrMode::Off {
                    format!("PalmBeachFSR: Off [{}]", tr(lang, "Rec: ON", "Zalecane"))
                } else {
                    format!(
                        "PalmBeachFSR: {} [{}]",
                        fsr.short_label(),
                        tr(lang, "RT Rec", "RT")
                    )
                }
            } else {
                format!("PalmBeachFSR: {}", fsr.short_label())
            }
        }
        OptionId::FsrVersion => {
            format!(
                "{}: {}",
                tr(lang, "FSR Version", "Wersja FSR"),
                s.fsr_version_enum().label()
            )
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
            format!(
                "{}: {}",
                tr(lang, "Resolution", "Rozdzielczosc"),
                s.resolution_label()
            )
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
        OptionId::PbrFormat => format!("PBR: {}", s.pbr_format),
        OptionId::ShaderProfile => {
            format!(
                "{}: {}",
                tr(lang, "Shader Quality", "Jakosc shadera"),
                s.shader_profile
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
            format!("Ambient Light: {:.0}%", s.ambient_light * 100.0)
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
        OptionId::CloudDensity => format!(
            "{}: {}%",
            tr(lang, "Cloud density", "Gestosc chmur"),
            s.cloud_density
        ),
        OptionId::CloudThreshold => format!(
            "{}: {}%",
            tr(lang, "Cloud density threshold", "Prog gestosci"),
            s.cloud_density_threshold
        ),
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
            let st = if s.shaders_enabled { "ON" } else { "OFF" };
            format!(
                "{}: {st}",
                tr(lang, "Built-in shader effects", "Wbudowane efekty")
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
            "All Items (Creative)",
            "Wszystkie Przedmioty (Creative)",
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

fn translate_stone_key(key: StoneTextKey, lang: UiLanguage) -> &'static str {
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
        StoneTextKey::CloudOptions => tr(lang, "Clouds", "Chmury"),
        StoneTextKey::ShaftOptions => tr(lang, "Sun / Moon Shafts", "Promienie"),
        StoneTextKey::WaterOptions => tr(lang, "Water", "Woda"),
        StoneTextKey::ShaderOptions => tr(lang, "Shader Settings", "Ustawienia shaderow"),
        StoneTextKey::ApplyChanges => tr(lang, "Apply Changes", "Zastosuj Zmiany"),
        StoneTextKey::BackToGame => tr(lang, "Back to Game", "Wroc do Gry"),
        StoneTextKey::SaveWorld => tr(lang, "Save World", "Zapisz Swiat"),
        StoneTextKey::SaveAndQuit => tr(lang, "Save & Main Menu", "Zapisz i Wyjdz"),
        StoneTextKey::ReloadMods => tr(lang, "Reload Mods", "Przeladuj Mody"),
        StoneTextKey::OpenModsFolder => tr(lang, "Open mods/", "Folder mods/"),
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
    for mut projection in &mut cameras {
        if let Projection::Perspective(ref mut persp) = *projection {
            persp.fov = settings.0.fov.clamp(50.0, 110.0).to_radians();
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
                let draft: &mut GameSettings = if live {
                    &mut settings.0
                } else {
                    menu.draft_settings
                        .get_or_insert_with(|| settings.0.clone())
                };
                match id {
                    OptionId::GraphicsApi => {
                        draft.step_graphics_api(forward);
                        menu.restart_notice = true;
                    }
                    OptionId::RenderEngine => {
                        draft.step_render_engine(forward);
                    }
                    OptionId::Fsr => draft.step_fsr_mode(forward),
                    OptionId::FsrVersion => draft.step_fsr_version(forward),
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
                        let next_prof = if forward {
                            crate::shader_pack::ShaderProfile::from_str(&draft.shader_profile)
                                .next()
                        } else {
                            let p =
                                crate::shader_pack::ShaderProfile::from_str(&draft.shader_profile);
                            p.next().next().next()
                        };
                        draft.shader_profile = next_prof.as_str().to_string();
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
                if let Err(err) = save_load::save_world_meta(&meta) {
                    session.status_message = format!("Could not create world: {err}");
                    continue;
                }
                session.selected_world_id = Some(meta.id.clone());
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
    windows: Query<&Window, With<PrimaryWindow>>,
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
    let scale = windows
        .single()
        .map(|w| (w.height() / 720.0).clamp(0.75, 1.85))
        .unwrap_or(1.0);
    let pulse = 1.0 + (time.elapsed_secs() * 6.0).sin().abs() * 0.08;

    for (mut tr, layout, splash) in &mut transforms {
        if layout.is_some() {
            tr.scale = Vec2::splat(scale);
        } else if splash.is_some() {
            tr.scale = Vec2::splat(pulse);
        }
    }
}

#[allow(deprecated)]
pub fn update_stone_buttons(
    session: Res<GameSession>,
    menu: Res<MenuState>,
    buttons: Query<&Interaction, With<StoneButton>>,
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
    for (part, bg, text_col) in &mut parts {
        let hovered = buttons
            .get(part.owner)
            .is_ok_and(|interaction| *interaction != Interaction::None);
        match part.role {
            StonePartRole::Body => {
                if let Some(mut bg) = bg {
                    let next = if hovered {
                        rgb_u8(112, 124, 160)
                    } else {
                        rgb_u8(111, 111, 111)
                    };
                    set_bg_if_changed(&mut bg, next);
                }
            }
            StonePartRole::Highlight => {
                if let Some(mut bg) = bg {
                    let next = if hovered {
                        rgb_u8(170, 180, 215)
                    } else {
                        rgb_u8(180, 180, 180)
                    };
                    set_bg_if_changed(&mut bg, next);
                }
            }
            StonePartRole::Shadow => {
                if let Some(mut bg) = bg {
                    let next = if hovered {
                        rgb_u8(52, 58, 86)
                    } else {
                        rgb_u8(50, 50, 50)
                    };
                    set_bg_if_changed(&mut bg, next);
                }
            }
            StonePartRole::TextShadow => {
                if let Some(mut col) = text_col {
                    let next = if hovered {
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
                    let next = if hovered {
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

/// Nakładka z opisem najechanej opcji (spawnowana na końcu `setup_mc_panels`,
/// żeby zawsze rysowała się nad panelami).
#[derive(Component)]
pub struct OptionTooltip;

/// Jednozdaniowy opis tego, co robi AKTUALNIE wybrana wartość opcji.
pub fn option_description(id: OptionId, s: &GameSettings) -> String {
    use crate::settings::{FsrMode, FsrVersion, RenderEngineMode};
    let lang = s.ui_language();
    let desc: &str = match id {
        OptionId::GraphicsApi => tr(
            lang,
            "Rendering backend: Vulkan is fastest; DX12/OpenGL need a restart.",
            "Backend renderingu: Vulkan najszybszy; DX12/OpenGL wymagają restartu.",
        ),
        OptionId::RenderEngine => match s.render_engine_mode() {
            RenderEngineMode::Raster => tr(
                lang,
                "Classic raster rendering — fastest, no ray-traced light.",
                "Klasyczne rysowanie — najszybsze, bez światła RT.",
            ),
            RenderEngineMode::UltraPerformance => tr(
                lang,
                "Toaster mode: shadows and shader effects off for maximum FPS.",
                "Tryb pod tostery: cienie i efekty wyłączone, maksymalny FPS.",
            ),
            RenderEngineMode::Raytracing => tr(
                lang,
                "Solari Raytracing — real-time GI and shadows (use FSR preset!).",
                "Solari Raytracing — GI i cienie w czasie rzeczywistym (włącz preset FSR!).",
            ),
            RenderEngineMode::Pathtracing => tr(
                lang,
                "Solari Pathtracing — best light quality, very GPU-heavy.",
                "Solari Pathtracing — najlepsze światło, bardzo obciąża GPU.",
            ),
        },
        OptionId::FsrVersion => match s.fsr_version_enum() {
            FsrVersion::V1 => tr(
                lang,
                "FSR 1.0: spatial 4-tap upscale — cheapest, no frame history.",
                "FSR 1.0: przestrzenne 4-tap — najtańsze, bez historii klatek.",
            ),
            FsrVersion::V2 => tr(
                lang,
                "FSR 2.3.4: temporal AMD upscaler; without SDK = EASU 12-tap spatial.",
                "FSR 2.3.4: temporalny AMD; bez SDK = przestrzenne EASU 12-tap.",
            ),
            FsrVersion::V3 => tr(
                lang,
                "FSR 3.1.6: newer temporal AMD; without SDK = EASU + sharpening pass.",
                "FSR 3.1.6: nowszy temporalny AMD; bez SDK = EASU + pass wyostrzający.",
            ),
            FsrVersion::V4 => tr(
                lang,
                "FSR 4.1.2: ML upscaling (FP8/INT8/Lite per GPU); without SDK = heaviest 2-pass.",
                "FSR 4.1.2: upscaling ML (FP8/INT8/Lite wg GPU); bez SDK = najcięższy 2-pass.",
            ),
        },
        OptionId::Fsr => match s.fsr_mode_enum() {
            FsrMode::Off => tr(
                lang,
                "Upscaling off — native resolution, heaviest for the GPU.",
                "Upscaling wyłączony — natywna rozdzielczość, najcięższa dla GPU.",
            ),
            FsrMode::UltraQuality => tr(
                lang,
                "Render at 77% resolution — almost native sharpness, small FPS gain.",
                "Render 77% rozdzielczości — prawie natywna ostrość, mały skok FPS.",
            ),
            FsrMode::Quality => tr(
                lang,
                "Render at 67% resolution — best quality/FPS balance (recommended for RT).",
                "Render 67% rozdzielczości — najlepszy balans jakości i FPS (zalecane do RT).",
            ),
            FsrMode::Balanced => tr(
                lang,
                "Render at 59% resolution — clearly more FPS, slight softness.",
                "Render 59% rozdzielczości — wyraźnie więcej FPS, lekka miękkość.",
            ),
            FsrMode::Performance => tr(
                lang,
                "Render at 50% resolution — a lot of FPS, visible blur in motion.",
                "Render 50% rozdzielczości — dużo FPS, widoczne rozmycie w ruchu.",
            ),
            FsrMode::UltraPerformance => tr(
                lang,
                "Render at 33% resolution — maximum FPS, heavy detail loss.",
                "Render 33% rozdzielczości — maksymalny FPS, duża utrata detali.",
            ),
        },
        OptionId::MotionBlur => tr(
            lang,
            "Camera motion blur — filmic smear when turning (Medium recommended).",
            "Rozmycie ruchu kamery — filmowy efekt przy obrocie (zalecane Medium).",
        ),
        OptionId::Resolution => tr(
            lang,
            "Game window / output resolution.",
            "Rozdzielczość okna / wyjścia gry.",
        ),
        OptionId::DisplayMode => tr(
            lang,
            "Windowed vs borderless fullscreen.",
            "Okno vs pełny ekran.",
        ),
        OptionId::FrameLimit => tr(
            lang,
            "FPS cap — 240 FPS recommended; VSync adds input lag.",
            "Limit klatek — zalecane 240 FPS; VSync dodaje opóźnienie wejścia.",
        ),
        OptionId::Shadows => tr(
            lang,
            "Sun shadows — OFF gives a large FPS boost.",
            "Cienie słoneczne — OFF daje duży zastrzyk FPS.",
        ),
        OptionId::Bloom => tr(
            lang,
            "Glow around bright light sources (torches, lava, sky).",
            "Poświata wokół jasnych źródeł (pochodnie, lava, niebo).",
        ),
        OptionId::AmbientLight => tr(
            lang,
            "Global ambient light level; 100% = default brightness.",
            "Globalne światło ambient; 100% = domyślna jasność.",
        ),
        OptionId::Gamma => tr(
            lang,
            "Image brightness gamma.",
            "Gamma jasności obrazu.",
        ),
        OptionId::ShaderProfile => tr(
            lang,
            "Shader quality tier — Ultra prettiest, Low fastest.",
            "Jakość shaderów — Ultra najładniejsze, Low najszybsze.",
        ),
        OptionId::PbrFormat => tr(
            lang,
            "PBR texture format for resource packs (Auto detects labPBR/seusPBR).",
            "Format PBR tekstur dla paczek zasobów (Auto wykrywa labPBR/seusPBR).",
        ),
        OptionId::RenderDistance => tr(
            lang,
            "Chunk render distance — more chunks = nicer view, slower FPS.",
            "Zasięg chunków — więcej = ładniejszy widok, wolniejsze FPS.",
        ),
        OptionId::Fov => tr(
            lang,
            "Camera field of view.",
            "Pole widzenia kamery.",
        ),
        OptionId::GameMode => tr(
            lang,
            "Survival or Creative for the current world.",
            "Survival albo Creative w bieżącym świecie.",
        ),
        OptionId::Language => tr(
            lang,
            "UI language.",
            "Język interfejsu.",
        ),
        OptionId::DaySpeed => tr(
            lang,
            "Day/night cycle speed.",
            "Prędkość cyklu dnia i nocy.",
        ),
        OptionId::ResourcePack => tr(
            lang,
            "Active resource pack (textures/models).",
            "Aktywna paczka zasobów (tekstury/modele).",
        ),
        OptionId::ShaderPack => tr(
            lang,
            "Master switch for built-in shader effects.",
            "Główny przełącznik wbudowanych efektów shaderowych.",
        ),
        OptionId::SunshaftsSamples => tr(
            lang,
            "Sun shafts quality — more samples = smoother, slower.",
            "Jakość promieni słońca — więcej próbek = ładniej, wolniej.",
        ),
        OptionId::SunshaftsBlur => tr(
            lang,
            "Softness of god rays.",
            "Miękkość promieni słońca.",
        ),
        OptionId::CloudVoronoi | OptionId::CloudPerlin => tr(
            lang,
            "Cloud detail level — higher = prettier, slower.",
            "Detal chmur — wyższy = ładniejsze, wolniejsze.",
        ),
        OptionId::CloudDensity | OptionId::CloudThreshold => tr(
            lang,
            "Cloud coverage/density shaping.",
            "Kształtowanie pokrycia/gęstości chmur.",
        ),
        OptionId::CausticsThreshold | OptionId::CausticsBrightness | OptionId::CausticsSpeed => {
            tr(
                lang,
                "Underwater caustics look (threshold/brightness/speed).",
                "Wygląd kaustyki pod wodą (próg/jasność/prędkość).",
            )
        }
        OptionId::Sound | OptionId::MasterVolume => tr(
            lang,
            "Master volume of all game audio.",
            "Głośność ogólna całego dźwięku gry.",
        ),
        OptionId::MusicEnabled => tr(
            lang,
            "Music on/off.",
            "Muzyka wł/wył.",
        ),
        OptionId::MusicVolume => tr(
            lang,
            "Music volume.",
            "Głośność muzyki.",
        ),
        OptionId::SfxVolume => tr(
            lang,
            "Sound effects volume (blocks, steps, mobs).",
            "Głośność efektów (bloki, kroki, moby).",
        ),
        OptionId::AmbientVolume => tr(
            lang,
            "Ambient sounds volume (wind, caves).",
            "Głośność dźwięków otoczenia (wiatr, jaskinie).",
        ),
        OptionId::MusicAlbum => tr(
            lang,
            "Soundtrack album selection.",
            "Wybór albumu ze ścieżką dźwiękową.",
        ),
        OptionId::NextTrack => tr(
            lang,
            "Skip to the next music track.",
            "Przeskakuje do następnego utworu.",
        ),
        OptionId::ChunkThreads => tr(
            lang,
            "Worker threads for world generation (0 = auto).",
            "Wątki generowania świata (0 = auto).",
        ),
        OptionId::DeferChunkUpdates => tr(
            lang,
            "Defer chunk rebuilds while chunks stream in — smoother FPS.",
            "Odkłada przebudowę chunków podczas wczytywania — płynniejsze FPS.",
        ),
        OptionId::ShaderEffect(effect) => {
            let (en, pl) = effect.labels();
            return format!(
                "{} {}",
                tr(lang, "Effect:", "Efekt:"),
                tr(lang, en, pl)
            );
        }
    };
    desc.to_string()
}

/// Wyświetla `option_description` pod kursorem dla najechanego przycisku opcji.
#[allow(deprecated)]
pub fn update_option_tooltip(
    settings: Res<RuntimeSettings>,
    windows: Query<&Window, With<PrimaryWindow>>,
    btns: Query<(&Interaction, &OptionAction)>,
    mut tip: Query<(&mut Text, &mut Visibility, &mut Node), With<OptionTooltip>>,
) {
    let Ok((mut text, mut vis, mut node)) = tip.single_mut() else {
        return;
    };
    let hovered_id = btns.iter().find_map(|(interaction, action)| {
        if !matches!(*interaction, Interaction::Hovered | Interaction::Pressed) {
            return None;
        }
        match action {
            OptionAction::Cycle(id) => Some(*id),
            _ => None,
        }
    });
    let Some(id) = hovered_id else {
        if *vis != Visibility::Hidden {
            *vis = Visibility::Hidden;
        }
        return;
    };
    let desc = option_description(id, &settings.0);
    if text.0 != desc {
        text.0 = desc;
    }
    let Ok(window) = windows.single() else {
        return;
    };
    if let Some(cursor) = window.cursor_position() {
        let mut x = cursor.x + 18.0;
        let mut y = cursor.y + 22.0;
        if x + 440.0 > window.width() {
            x = (cursor.x - 458.0).max(4.0);
        }
        if y + 96.0 > window.height() {
            y = (cursor.y - 100.0).max(4.0);
        }
        node.left = Val::Px(x);
        node.top = Val::Px(y);
    }
    if *vis != Visibility::Visible {
        *vis = Visibility::Visible;
    }
}

pub fn sync_menu_visibility(
    session: Res<GameSession>,
    menu: Res<MenuState>,
    photo_mode: Res<PhotoModeState>,
    mc_ui: Res<crate::ui_mc::McUiState>,
    inventory: Res<InventoryState>,
    settings: Res<RuntimeSettings>,
    mut photo_hud_nodes: Query<(&mut Node, &mut Visibility), With<PhotoModeHud>>,
    mut nodes: Query<
        (
            &mut Node,
            &mut Visibility,
            Option<&LoadingModal>,
            Option<&MainMenuModal>,
            Option<&MainMenuTitlePage>,
            Option<&MainMenuSingleplayerPage>,
            Option<&MainMenuCreatePage>,
            Option<&MainMenuNoticePage>,
            Option<&MainMenuModsPage>,
            Option<&GameplayHud>,
            Option<&SurvivalBarsRoot>,
            Option<&InventoryModal>,
            Option<&CreativeCatalogPanel>,
            Option<&PauseModal>,
            Option<&OptionsModal>,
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
        ),
    >,
) {
    let loading = session.screen == AppScreen::Loading;
    let main_menu = session.screen == AppScreen::MainMenu && mc_ui.panel.is_none();
    let playing = session.screen == AppScreen::Playing;

    for (
        mut node,
        mut visibility,
        load_m,
        main_m,
        title_p,
        sp_p,
        create_p,
        notice_p,
        mods_p,
        hud,
        surv_bars,
        inv_m,
        creative_p,
        pause_m,
        opts_m,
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
        } else if hud.is_some() {
            playing
        } else if surv_bars.is_some() {
            playing && !settings.0.creative
        } else if inv_m.is_some() {
            playing && inventory.open && !menu.open && !menu.options_open
        } else if creative_p.is_some() {
            playing && inventory.open && !menu.open && !menu.options_open && settings.0.creative
        } else if pause_m.is_some() {
            // MC-style settings panels replace the pause screen while open
            // (otherwise the pause buttons show through the panel's gaps).
            playing && menu.open && !menu.options_open && mc_ui.panel.is_none()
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
        handle_slot_left_click, handle_slot_right_click, next_scroll_position, parse_seed,
    };
    use crate::inventory_crafting::ItemStack;

    #[test]
    fn debug_seed_alias_and_hex_are_stable() {
        let seed = crate::world::DEBUG_SHOWCASE_SEED;
        assert_eq!(parse_seed("debug"), seed);
        assert_eq!(parse_seed(" PBC-DEBUG "), seed);
        assert_eq!(parse_seed(&format!("0x{seed:016X}")), seed);
        assert_eq!(parse_seed(&seed.to_string()), seed);
    }

    #[test]
    fn creative_catalog_scroll_moves_and_stays_within_content_bounds() {
        assert_eq!(next_scroll_position(100.0, 40.0, 200.0), 60.0);
        assert_eq!(next_scroll_position(10.0, 40.0, 200.0), 0.0);
        assert_eq!(next_scroll_position(190.0, -40.0, 200.0), 200.0);
        assert_eq!(next_scroll_position(40.0, -1.0, -1.0), 0.0);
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
