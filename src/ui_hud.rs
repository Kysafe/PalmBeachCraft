use bevy::{
    app::AppExit,
    ecs::system::SystemParam,
    input::mouse::MouseWheel,
    prelude::*,
    window::{CursorGrabMode, CursorOptions, PrimaryWindow},
    ui_widgets::Button,
};
use std::{fs, process::Command};

use crate::{
    audio::AudioState,
    inventory_crafting::{display_name, match_grid, ItemStack},
    modding::{DiscoveredMod, ModManager},
    player::Player,
    resource_pack::ItemIconAssets,
    save_load,
    shader_pack::ShaderPackState,
    world::{ChunkMesh, ChunkWaterMesh},
    AppScreen, ChunkEntityMap, ChunkRenderAssets, ChunkStreamer, DayTime, GameSession,
    InventoryState, MenuState, RuntimeSettings, WorldState,
};

#[derive(Resource, Default)]
pub struct FpsTracker {
    pub elapsed: f32,
    pub frames: u32,
    pub displayed_fps: f32,
}

#[derive(Component)]
pub struct HudInfoText;

#[derive(Component)]
pub struct SurvivalBarsRoot;

#[derive(Component)]
pub struct HeartPip(pub usize);

#[derive(Component)]
pub struct HungerPip(pub usize);

#[derive(Component)]
pub struct HotbarItemLabel;

#[derive(Component)]
pub struct MiningBarFill;

#[derive(Component)]
pub struct MiningBarBg;

#[derive(Component)]
pub struct HotbarSlotUi(pub usize);

#[derive(Component)]
pub struct SlotIcon(pub SlotKind);

#[derive(Component)]
pub struct SlotCount(pub SlotKind);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    Hotbar(usize),
    Inventory(usize),
    CraftGrid(usize),
    CraftOutput,
}

#[derive(Component)]
pub struct InventoryModal;

#[derive(Component)]
pub struct HeldItemText;

#[derive(Component)]
pub struct InventorySlotBtn(pub usize);

#[derive(Component)]
pub struct CraftGridBtn(pub usize);

#[derive(Component)]
pub struct CraftOutputBtn;

#[derive(Component)]
pub struct QuickCraftBtn(pub usize);

#[derive(Component)]
pub struct QuickCraftLabel(pub usize);

#[derive(Component)]
pub struct SettingsModal;

#[derive(Component)]
pub struct ModsSection;

#[derive(Component)]
pub struct ModsListText;

#[derive(Component)]
pub struct GameplayHud;

#[derive(Component)]
pub struct MainMenuModal;

#[derive(Component, Clone, Copy)]
pub enum MainMenuField {
    PackInfo,
    NewWorldName,
    NewWorldSeed,
    NewWorldMode,
    WorldsList,
    SelectedWorldInfo,
    ShaderStatus,
    DisplayStatus,
    StatusMessage,
}

#[derive(Component, Clone, Copy)]
pub enum MainMenuBtn {
    EditName,
    EditSeed,
    RandomSeed,
    ToggleMode,
    CreateAndPlay,
    PrevWorld,
    NextWorld,
    PlaySelected,
    DeleteSelected,
    ToggleShaders,
    CycleShaderProfile,
    CycleResolution,
    ToggleFullscreen,
    CycleFrameLimit,
    CycleFsr,
    Quit,
}

#[derive(Component, Clone, Copy)]
pub enum SettingBtn {
    Resume,
    SaveWorld,
    MainMenu,
    ToggleCreative,
    RenderDist(i8),
    Fov(f32),
    DaySpeed(f32),
    ToggleFreezeTime,
    SetTime(f32),
    ToggleMute,
    ToggleShaders,
    CycleShaderProfile,
    Gamma(f32),
    Exposure(f32),
    ToggleShadows,
    ToggleBloom,
    Saturation(f32),
    Sharpness(f32),
    StepResolution(bool),
    ToggleFullscreen,
    StepFrameLimit(bool),
    StepFsr(bool),
    ToggleMods,
    ReloadMods,
    OpenMods,
    OpenPacks,
    Quit,
}

#[derive(Component, Clone, Copy)]
pub enum SettingValueText {
    Creative,
    RenderDist,
    Fov,
    DaySpeed,
    TimeOfDay,
    Mute,
    Shaders,
    Gamma,
    Exposure,
    Shadows,
    Bloom,
    Saturation,
    Sharpness,
    Resolution,
    DisplayMode,
    FrameLimit,
    Fsr,
}

pub fn setup_ui(mut commands: Commands, icons: Res<ItemIconAssets>, inv: Res<InventoryState>) {
    // 1. Top-left info / debug bar
    commands.spawn((
        GameplayHud,
        HudInfoText,
        Text::new("WASD move | LMB mine | RMB place | 1-9 hotbar | E inventory | Esc settings | F3 debug"),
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

    // 3. Mining progress bar (below crosshair)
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

    // 4. Bottom Hotbar + Selected Item Label
    commands
        .spawn((
            GameplayHud,
            Node {
                position_type: PositionType::Absolute,
                bottom: Val::Px(14.0),
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(6.0),
                ..default()
            },
        ))
        .with_children(|root| {
            root.spawn((
                HotbarItemLabel,
                Text::new(""),
                TextFont {
                    font_size: FontSize::Px(16.0),
                    ..default()
                },
                TextColor(Color::srgb(1.0, 0.97, 0.82)),
                Node {
                    padding: UiRect::axes(Val::Px(8.0), Val::Px(3.0)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.65)),
            ));

            // Hearts & Hunger row above hotbar
            root.spawn((
                SurvivalBarsRoot,
                Node {
                    width: Val::Px(490.0),
                    flex_direction: FlexDirection::Row,
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    ..default()
                },
            ))
            .with_children(|bars| {
                // 10 Hearts
                bars.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(3.0),
                    padding: UiRect::axes(Val::Px(6.0), Val::Px(3.0)),
                    ..default()
                })
                .with_children(|h| {
                    for i in 0..10 {
                        h.spawn((
                            HeartPip(i),
                            Node {
                                width: Val::Px(13.0),
                                height: Val::Px(13.0),
                                border: UiRect::all(Val::Px(1.5)),
                                ..default()
                            },
                            BackgroundColor(Color::srgb(0.88, 0.16, 0.2)),
                            BorderColor::all(Color::srgb(0.15, 0.04, 0.06)),
                        ));
                    }
                });

                // 10 Hunger pips
                bars.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(3.0),
                    padding: UiRect::axes(Val::Px(6.0), Val::Px(3.0)),
                    ..default()
                })
                .with_children(|f| {
                    for i in 0..10 {
                        f.spawn((
                            HungerPip(i),
                            Node {
                                width: Val::Px(13.0),
                                height: Val::Px(13.0),
                                border: UiRect::all(Val::Px(1.5)),
                                ..default()
                            },
                            BackgroundColor(Color::srgb(0.82, 0.52, 0.2)),
                            BorderColor::all(Color::srgb(0.18, 0.1, 0.04)),
                        ));
                    }
                });
            });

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
                    spawn_slot_visual(bar, SlotKind::Hotbar(i), Some(i + 1), false);
                }
            });
        });

    // 5. Inventory & Crafting Modal (E)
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
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
        ))
        .with_children(|overlay| {
            overlay
                .spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        padding: UiRect::all(Val::Px(18.0)),
                        row_gap: Val::Px(12.0),
                        border: UiRect::all(Val::Px(2.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(0.13, 0.15, 0.19)),
                    BorderColor::all(Color::srgb(0.45, 0.5, 0.6)),
                ))
                .with_children(|panel| {
                    // Header
                    panel
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            ..default()
                        })
                        .with_children(|hdr| {
                            hdr.spawn((
                                Text::new("INVENTORY & CRAFTING  [E / Esc]"),
                                TextFont {
                                    font_size: FontSize::Px(18.0),
                                    ..default()
                                },
                                TextColor(Color::WHITE),
                            ));
                            hdr.spawn((
                                HeldItemText,
                                Text::new("Click slot to move items"),
                                TextFont {
                                    font_size: FontSize::Px(14.0),
                                    ..default()
                                },
                                TextColor(Color::srgb(0.95, 0.88, 0.5)),
                            ));
                        });

                    // Top row: 3x3 Crafting Grid + Output + Quick Craft Recipes
                    panel
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            column_gap: Val::Px(18.0),
                            align_items: AlignItems::Center,
                            ..default()
                        })
                        .with_children(|craft_row| {
                            // 3x3 grid
                            craft_row
                                .spawn(Node {
                                    flex_direction: FlexDirection::Column,
                                    row_gap: Val::Px(4.0),
                                    ..default()
                                })
                                .with_children(|grid_col| {
                                    grid_col.spawn((
                                        Text::new("Crafting Grid (3x3)"),
                                        TextFont {
                                            font_size: FontSize::Px(13.0),
                                            ..default()
                                        },
                                        TextColor(Color::srgb(0.75, 0.8, 0.88)),
                                    ));
                                    for r in 0..3 {
                                        grid_col
                                            .spawn(Node {
                                                flex_direction: FlexDirection::Row,
                                                column_gap: Val::Px(4.0),
                                                ..default()
                                            })
                                            .with_children(|row_node| {
                                                for c in 0..3 {
                                                    let idx = r * 3 + c;
                                                    spawn_slot_visual(
                                                        row_node,
                                                        SlotKind::CraftGrid(idx),
                                                        None,
                                                        true,
                                                    );
                                                }
                                            });
                                    }
                                });

                            // Arrow + Output
                            craft_row.spawn((
                                Text::new("=>"),
                                TextFont {
                                    font_size: FontSize::Px(22.0),
                                    ..default()
                                },
                                TextColor(Color::WHITE),
                            ));
                            spawn_slot_visual(craft_row, SlotKind::CraftOutput, None, true);

                            // Quick Craft list
                            craft_row
                                .spawn((
                                    Node {
                                        width: Val::Px(460.0),
                                        flex_shrink: 0.0,
                                        flex_direction: FlexDirection::Column,
                                        row_gap: Val::Px(6.0),
                                        padding: UiRect::all(Val::Px(8.0)),
                                        border: UiRect::all(Val::Px(1.0)),
                                        ..default()
                                    },
                                    BackgroundColor(Color::srgb(0.1, 0.12, 0.15)),
                                    BorderColor::all(Color::srgb(0.3, 0.34, 0.4)),
                                ))
                                .with_children(|qc| {
                                    qc.spawn((
                                        Text::new("Quick Craft (click to craft)"),
                                        TextFont {
                                            font_size: FontSize::Px(13.0),
                                            ..default()
                                        },
                                        TextColor(Color::srgb(0.75, 0.8, 0.88)),
                                    ));
                                    qc.spawn(Node {
                                        width: Val::Percent(100.0),
                                        flex_direction: FlexDirection::Column,
                                        row_gap: Val::Px(4.0),
                                        ..default()
                                    })
                                    .with_children(|list| {
                                        for chunk_recipes in inv.recipes.iter().enumerate().collect::<Vec<_>>().chunks(3) {
                                            list.spawn(Node {
                                                flex_direction: FlexDirection::Row,
                                                column_gap: Val::Px(4.0),
                                                ..default()
                                            })
                                            .with_children(|row_box| {
                                                for &(i, recipe) in chunk_recipes {
                                                    let label = if recipe.output.id == "oak_planks" {
                                                        match recipe.pattern.first().and_then(|r| r.first()).and_then(Option::as_deref) {
                                                            Some("spruce_log") => "Planks (Spruce) x4".to_string(),
                                                            Some("birch_log") => "Planks (Birch) x4".to_string(),
                                                            Some("acacia_log") => "Planks (Acacia) x4".to_string(),
                                                            Some("jungle_log") => "Planks (Jungle) x4".to_string(),
                                                            Some("cherry_log") => "Planks (Cherry) x4".to_string(),
                                                            Some("dark_oak_log") => "Planks (Dark Oak) x4".to_string(),
                                                            _ => "Planks (Oak) x4".to_string(),
                                                        }
                                                    } else {
                                                        format!(
                                                            "{} x{}",
                                                            display_name(&recipe.output.id),
                                                            recipe.output.count
                                                        )
                                                    };
                                                    row_box
                                                        .spawn((
                                                            interactive_button(),
                                                            QuickCraftBtn(i),
                                                            Node {
                                                                width: Val::Px(144.0),
                                                                flex_direction: FlexDirection::Row,
                                                                align_items: AlignItems::Center,
                                                                column_gap: Val::Px(4.0),
                                                                padding: UiRect::axes(
                                                                    Val::Px(5.0),
                                                                    Val::Px(3.0),
                                                                ),
                                                                border: UiRect::all(Val::Px(1.0)),
                                                                ..default()
                                                            },
                                                            BackgroundColor(Color::srgb(0.18, 0.21, 0.26)),
                                                            BorderColor::all(Color::srgb(0.35, 0.4, 0.48)),
                                                        ))
                                                        .with_children(|btn| {
                                                            if let Some(handle) =
                                                                icons.icons.get(&recipe.output.id)
                                                            {
                                                                btn.spawn((
                                                                    ImageNode::new(handle.clone()),
                                                                    Node {
                                                                        width: Val::Px(18.0),
                                                                        height: Val::Px(18.0),
                                                                        ..default()
                                                                    },
                                                                ));
                                                            }
                                                            btn.spawn((
                                                                QuickCraftLabel(i),
                                                                Text::new(label),
                                                                TextFont {
                                                                    font_size: FontSize::Px(11.0),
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

                    // Main Inventory (slots 9..36)
                    panel.spawn((
                        Text::new("Backpack"),
                        TextFont {
                            font_size: FontSize::Px(13.0),
                            ..default()
                        },
                        TextColor(Color::srgb(0.75, 0.8, 0.88)),
                    ));
                    for row in 1..4 {
                        panel
                            .spawn(Node {
                                flex_direction: FlexDirection::Row,
                                column_gap: Val::Px(4.0),
                                ..default()
                            })
                            .with_children(|rnode| {
                                for col in 0..9 {
                                    spawn_slot_visual(
                                        rnode,
                                        SlotKind::Inventory(row * 9 + col),
                                        None,
                                        true,
                                    );
                                }
                            });
                    }

                    // Hotbar row (slots 0..9)
                    panel.spawn((
                        Text::new("Hotbar"),
                        TextFont {
                            font_size: FontSize::Px(13.0),
                            ..default()
                        },
                        TextColor(Color::srgb(0.75, 0.8, 0.88)),
                    ));
                    panel
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            column_gap: Val::Px(4.0),
                            ..default()
                        })
                        .with_children(|rnode| {
                            for col in 0..9 {
                                spawn_slot_visual(
                                    rnode,
                                    SlotKind::Inventory(col),
                                    Some(col + 1),
                                    true,
                                );
                            }
                        });
                });
        });

    // 6. Pause / Settings Modal (Esc)
    commands
        .spawn((
            SettingsModal,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.6)),
        ))
        .with_children(|overlay| {
            overlay
                .spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        width: Val::Px(920.0),
                        padding: UiRect::all(Val::Px(20.0)),
                        row_gap: Val::Px(10.0),
                        border: UiRect::all(Val::Px(2.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(0.11, 0.13, 0.17)),
                    BorderColor::all(Color::srgb(0.45, 0.5, 0.6)),
                ))
                .with_children(|panel| {
                    panel.spawn((
                        Text::new("PAUSED / SETTINGS"),
                        TextFont {
                            font_size: FontSize::Px(22.0),
                            ..default()
                        },
                        TextColor(Color::WHITE),
                    ));

                    // Top action bar
                    panel
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            column_gap: Val::Px(8.0),
                            width: Val::Percent(100.0),
                            ..default()
                        })
                        .with_children(|row| {
                            spawn_small_btn(row, "Resume [Esc]", SettingBtn::Resume);
                            spawn_small_btn(row, "Save World [F5]", SettingBtn::SaveWorld);
                            spawn_small_btn(row, "Save & Main Menu", SettingBtn::MainMenu);
                            spawn_small_btn(row, "Quit Desktop", SettingBtn::Quit);
                        });

                    // Two-column layout: Gameplay & World (left) + Graphics & Display (right)
                    panel
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            column_gap: Val::Px(16.0),
                            width: Val::Percent(100.0),
                            ..default()
                        })
                        .with_children(|cols| {
                            cols.spawn((
                                Node {
                                    flex_direction: FlexDirection::Column,
                                    width: Val::Percent(50.0),
                                    padding: UiRect::all(Val::Px(12.0)),
                                    row_gap: Val::Px(8.0),
                                    border: UiRect::all(Val::Px(1.0)),
                                    ..default()
                                },
                                BackgroundColor(Color::srgb(0.14, 0.16, 0.21)),
                                BorderColor::all(Color::srgb(0.3, 0.35, 0.44)),
                            ))
                            .with_children(|col| {
                                col.spawn((
                                    Text::new("GAMEPLAY & WORLD"),
                                    TextFont {
                                        font_size: FontSize::Px(15.0),
                                        ..default()
                                    },
                                    TextColor(Color::srgb(0.76, 0.86, 0.98)),
                                ));
                                spawn_setting_row(
                                    col,
                                    "Game Mode",
                                    SettingValueText::Creative,
                                    vec![("Toggle [C]", SettingBtn::ToggleCreative)],
                                );
                                spawn_setting_row(
                                    col,
                                    "Render Distance",
                                    SettingValueText::RenderDist,
                                    vec![
                                        ("-", SettingBtn::RenderDist(-1)),
                                        ("+", SettingBtn::RenderDist(1)),
                                    ],
                                );
                                spawn_setting_row(
                                    col,
                                    "Field of View",
                                    SettingValueText::Fov,
                                    vec![
                                        ("-", SettingBtn::Fov(-5.0)),
                                        ("+", SettingBtn::Fov(5.0)),
                                    ],
                                );
                                spawn_setting_row(
                                    col,
                                    "Cycle Speed",
                                    SettingValueText::DaySpeed,
                                    vec![
                                        ("-", SettingBtn::DaySpeed(-0.25)),
                                        ("+", SettingBtn::DaySpeed(0.25)),
                                        ("Freeze", SettingBtn::ToggleFreezeTime),
                                    ],
                                );
                                spawn_setting_row(
                                    col,
                                    "Time",
                                    SettingValueText::TimeOfDay,
                                    vec![
                                        ("Dawn", SettingBtn::SetTime(36.0)),
                                        ("Noon", SettingBtn::SetTime(360.0)),
                                        ("Dusk", SettingBtn::SetTime(696.0)),
                                        ("Night", SettingBtn::SetTime(1080.0)),
                                    ],
                                );
                                spawn_setting_row(
                                    col,
                                    "Audio",
                                    SettingValueText::Mute,
                                    vec![("Toggle [T]", SettingBtn::ToggleMute)],
                                );
                            });

                            cols.spawn((
                                Node {
                                    flex_direction: FlexDirection::Column,
                                    width: Val::Percent(50.0),
                                    padding: UiRect::all(Val::Px(12.0)),
                                    row_gap: Val::Px(8.0),
                                    border: UiRect::all(Val::Px(1.0)),
                                    ..default()
                                },
                                BackgroundColor(Color::srgb(0.14, 0.16, 0.21)),
                                BorderColor::all(Color::srgb(0.3, 0.35, 0.44)),
                            ))
                            .with_children(|col| {
                                col.spawn((
                                    Text::new("GRAPHICS & DISPLAY"),
                                    TextFont {
                                        font_size: FontSize::Px(15.0),
                                        ..default()
                                    },
                                    TextColor(Color::srgb(0.98, 0.86, 0.62)),
                                ));
                                spawn_setting_row(
                                    col,
                                    "Gamma",
                                    SettingValueText::Gamma,
                                    vec![
                                        ("-", SettingBtn::Gamma(-0.05)),
                                        ("+", SettingBtn::Gamma(0.05)),
                                    ],
                                );
                                spawn_setting_row(
                                    col,
                                    "Exposure",
                                    SettingValueText::Exposure,
                                    vec![
                                        ("-", SettingBtn::Exposure(-0.15)),
                                        ("+", SettingBtn::Exposure(0.15)),
                                    ],
                                );
                                spawn_setting_row(
                                    col,
                                    "Shaders",
                                    SettingValueText::Shaders,
                                    vec![
                                        ("On/Off", SettingBtn::ToggleShaders),
                                        ("Profile", SettingBtn::CycleShaderProfile),
                                    ],
                                );
                                spawn_setting_row(
                                    col,
                                    "Sun Shadows",
                                    SettingValueText::Shadows,
                                    vec![("Toggle", SettingBtn::ToggleShadows)],
                                );
                                spawn_setting_row(
                                    col,
                                    "Bloom Glow",
                                    SettingValueText::Bloom,
                                    vec![("Toggle", SettingBtn::ToggleBloom)],
                                );
                                spawn_setting_row(
                                    col,
                                    "Saturation",
                                    SettingValueText::Saturation,
                                    vec![
                                        ("-", SettingBtn::Saturation(-0.05)),
                                        ("+", SettingBtn::Saturation(0.05)),
                                    ],
                                );
                                spawn_setting_row(
                                    col,
                                    "Sharpness",
                                    SettingValueText::Sharpness,
                                    vec![
                                        ("-", SettingBtn::Sharpness(-0.1)),
                                        ("+", SettingBtn::Sharpness(0.1)),
                                    ],
                                );
                                spawn_setting_row(
                                    col,
                                    "Resolution",
                                    SettingValueText::Resolution,
                                    vec![
                                        ("<", SettingBtn::StepResolution(false)),
                                        (">", SettingBtn::StepResolution(true)),
                                    ],
                                );
                                spawn_setting_row(
                                    col,
                                    "Display Mode",
                                    SettingValueText::DisplayMode,
                                    vec![("Toggle", SettingBtn::ToggleFullscreen)],
                                );
                                spawn_setting_row(
                                    col,
                                    "Frame Limit",
                                    SettingValueText::FrameLimit,
                                    vec![
                                        ("<", SettingBtn::StepFrameLimit(false)),
                                        (">", SettingBtn::StepFrameLimit(true)),
                                    ],
                                );
                                spawn_setting_row(
                                    col,
                                    "FSR Upscaling",
                                    SettingValueText::Fsr,
                                    vec![
                                        ("<", SettingBtn::StepFsr(false)),
                                        (">", SettingBtn::StepFsr(true)),
                                    ],
                                );
                            });
                        });

                    // Folder & Mods buttons
                    panel
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            column_gap: Val::Px(8.0),
                            ..default()
                        })
                        .with_children(|row| {
                            spawn_small_btn(row, "Mods [M]", SettingBtn::ToggleMods);
                            spawn_small_btn(row, "Open mods/", SettingBtn::OpenMods);
                            spawn_small_btn(row, "Open packs/", SettingBtn::OpenPacks);
                        });

                    // Mods expandable section
                    panel
                        .spawn((
                            ModsSection,
                            Node {
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(6.0),
                                padding: UiRect::all(Val::Px(8.0)),
                                border: UiRect::all(Val::Px(1.0)),
                                display: Display::None,
                                ..default()
                            },
                            BackgroundColor(Color::srgb(0.09, 0.11, 0.14)),
                            BorderColor::all(Color::srgb(0.3, 0.34, 0.4)),
                        ))
                        .with_children(|mods_box| {
                            mods_box.spawn((
                                ModsListText,
                                Text::new(""),
                                TextFont {
                                    font_size: FontSize::Px(13.0),
                                    ..default()
                                },
                                TextColor(Color::srgb(0.85, 0.9, 0.95)),
                            ));
                            spawn_small_btn(mods_box, "Reload Mods [L]", SettingBtn::ReloadMods);
                        });
                });
        });

    // 7. Main Menu Modal
    commands
        .spawn((
            MainMenuModal,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                display: Display::Flex,
                ..default()
            },
            BackgroundColor(Color::srgba(0.03, 0.05, 0.09, 0.72)),
        ))
        .with_children(|overlay| {
            overlay
                .spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        width: Val::Px(780.0),
                        padding: UiRect::all(Val::Px(24.0)),
                        row_gap: Val::Px(14.0),
                        border: UiRect::all(Val::Px(2.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.1, 0.12, 0.16, 0.96)),
                    BorderColor::all(Color::srgb(0.42, 0.48, 0.58)),
                ))
                .with_children(|root| {
                    root.spawn((
                        Text::new("VOXEL FOUNDRY"),
                        TextFont {
                            font_size: FontSize::Px(32.0),
                            ..default()
                        },
                        TextColor(Color::srgb(0.95, 0.97, 1.0)),
                    ));
                    root.spawn((
                        MainMenuField::PackInfo,
                        Text::new("Textures & Shaders"),
                        TextFont {
                            font_size: FontSize::Px(13.0),
                            ..default()
                        },
                        TextColor(Color::srgb(0.72, 0.82, 0.94)),
                    ));

                    // Two columns: New World (left) + Saved Worlds (right)
                    root.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        column_gap: Val::Px(16.0),
                        width: Val::Percent(100.0),
                        ..default()
                    })
                    .with_children(|cols| {
                        // Left: Create New World
                        cols.spawn((
                            Node {
                                flex_direction: FlexDirection::Column,
                                width: Val::Percent(50.0),
                                padding: UiRect::all(Val::Px(14.0)),
                                row_gap: Val::Px(9.0),
                                border: UiRect::all(Val::Px(1.5)),
                                ..default()
                            },
                            BackgroundColor(Color::srgb(0.13, 0.15, 0.2)),
                            BorderColor::all(Color::srgb(0.32, 0.38, 0.48)),
                        ))
                        .with_children(|col| {
                            col.spawn((
                                Text::new("CREATE NEW WORLD"),
                                TextFont {
                                    font_size: FontSize::Px(17.0),
                                    ..default()
                                },
                                TextColor(Color::WHITE),
                            ));
                            spawn_menu_field_row(
                                col,
                                "Name",
                                MainMenuField::NewWorldName,
                                vec![("Edit", MainMenuBtn::EditName)],
                            );
                            spawn_menu_field_row(
                                col,
                                "Seed",
                                MainMenuField::NewWorldSeed,
                                vec![
                                    ("Edit", MainMenuBtn::EditSeed),
                                    ("Random", MainMenuBtn::RandomSeed),
                                ],
                            );
                            spawn_menu_field_row(
                                col,
                                "Game Mode",
                                MainMenuField::NewWorldMode,
                                vec![("Switch", MainMenuBtn::ToggleMode)],
                            );
                            spawn_menu_btn(
                                col,
                                "Create & Play World",
                                MainMenuBtn::CreateAndPlay,
                                Color::srgb(0.18, 0.42, 0.24),
                            );
                        });

                        // Right: Saved Worlds
                        cols.spawn((
                            Node {
                                flex_direction: FlexDirection::Column,
                                width: Val::Percent(50.0),
                                padding: UiRect::all(Val::Px(14.0)),
                                row_gap: Val::Px(9.0),
                                border: UiRect::all(Val::Px(1.5)),
                                ..default()
                            },
                            BackgroundColor(Color::srgb(0.13, 0.15, 0.2)),
                            BorderColor::all(Color::srgb(0.32, 0.38, 0.48)),
                        ))
                        .with_children(|col| {
                            col.spawn((
                                Text::new("SAVED WORLDS (saves/)"),
                                TextFont {
                                    font_size: FontSize::Px(17.0),
                                    ..default()
                                },
                                TextColor(Color::WHITE),
                            ));
                            col.spawn((
                                MainMenuField::WorldsList,
                                Text::new("No saved worlds yet."),
                                TextFont {
                                    font_size: FontSize::Px(13.0),
                                    ..default()
                                },
                                TextColor(Color::srgb(0.84, 0.88, 0.94)),
                                Node {
                                    min_height: Val::Px(96.0),
                                    ..default()
                                },
                            ));
                            col.spawn((
                                MainMenuField::SelectedWorldInfo,
                                Text::new(""),
                                TextFont {
                                    font_size: FontSize::Px(12.0),
                                    ..default()
                                },
                                TextColor(Color::srgb(0.7, 0.85, 0.72)),
                            ));
                            col.spawn(Node {
                                flex_direction: FlexDirection::Row,
                                column_gap: Val::Px(6.0),
                                ..default()
                            })
                            .with_children(|row| {
                                spawn_menu_small_btn(row, "< Prev", MainMenuBtn::PrevWorld);
                                spawn_menu_small_btn(row, "Next >", MainMenuBtn::NextWorld);
                                spawn_menu_small_btn(row, "Delete", MainMenuBtn::DeleteSelected);
                            });
                            spawn_menu_btn(
                                col,
                                "Play Selected World",
                                MainMenuBtn::PlaySelected,
                                Color::srgb(0.2, 0.36, 0.56),
                            );
                        });
                    });

                    // Shaders, Display & Footer row
                    spawn_menu_field_row(
                        root,
                        "Shaders (Shader.zip)",
                        MainMenuField::ShaderStatus,
                        vec![
                            ("On / Off", MainMenuBtn::ToggleShaders),
                            ("Profile", MainMenuBtn::CycleShaderProfile),
                        ],
                    );
                    spawn_menu_field_row(
                        root,
                        "Display & Upscaling",
                        MainMenuField::DisplayStatus,
                        vec![
                            ("Res", MainMenuBtn::CycleResolution),
                            ("Fullscr", MainMenuBtn::ToggleFullscreen),
                            ("FPS Cap", MainMenuBtn::CycleFrameLimit),
                            ("FSR", MainMenuBtn::CycleFsr),
                        ],
                    );

                    root.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::Center,
                        ..default()
                    })
                    .with_children(|footer| {
                        footer.spawn((
                            MainMenuField::StatusMessage,
                            Text::new(""),
                            TextFont {
                                font_size: FontSize::Px(13.0),
                                ..default()
                            },
                            TextColor(Color::srgb(0.95, 0.85, 0.45)),
                        ));
                        spawn_menu_small_btn(footer, "Quit to Desktop", MainMenuBtn::Quit);
                    });
                });
        });
}

fn spawn_menu_btn(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: MainMenuBtn,
    bg: Color,
) {
    parent
        .spawn((
            interactive_button(),
            action,
            Node {
                width: Val::Percent(100.0),
                padding: UiRect::axes(Val::Px(12.0), Val::Px(9.0)),
                border: UiRect::all(Val::Px(1.5)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(bg),
            BorderColor::all(Color::srgb(0.45, 0.52, 0.62)),
        ))
        .with_children(|btn| {
            btn.spawn((
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(15.0),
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
                padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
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
    field: MainMenuField,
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
                    Text::new("-"),
                    TextFont {
                        font_size: FontSize::Px(14.0),
                        ..default()
                    },
                    TextColor(Color::srgb(0.98, 0.92, 0.58)),
                ));
                for (btn_label, btn_action) in buttons {
                    spawn_menu_small_btn(right, btn_label, btn_action);
                }
            });
        });
}

fn spawn_slot_visual(
    parent: &mut ChildSpawnerCommands,
    kind: SlotKind,
    shortcut: Option<usize>,
    clickable: bool,
) {
    let mut entity = parent.spawn((
        Node {
            width: Val::Px(50.0),
            height: Val::Px(50.0),
            border: UiRect::all(Val::Px(2.0)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..default()
        },
        BackgroundColor(Color::srgb(0.18, 0.2, 0.25)),
        BorderColor::all(Color::srgb(0.35, 0.39, 0.46)),
    ));

    match kind {
        SlotKind::Hotbar(i) => {
            entity.insert(HotbarSlotUi(i));
        }
        SlotKind::Inventory(i) if clickable => {
            entity.insert((interactive_button(), InventorySlotBtn(i)));
        }
        SlotKind::CraftGrid(i) if clickable => {
            entity.insert((interactive_button(), CraftGridBtn(i)));
        }
        SlotKind::CraftOutput if clickable => {
            entity.insert((interactive_button(), CraftOutputBtn));
        }
        _ => {}
    }

    entity.with_children(|slot| {
        slot.spawn((
            SlotIcon(kind),
            ImageNode::default(),
            Node {
                width: Val::Px(36.0),
                height: Val::Px(36.0),
                display: Display::None,
                ..default()
            },
        ));
        if let Some(num) = shortcut {
            slot.spawn((
                Text::new(num.to_string()),
                TextFont {
                    font_size: FontSize::Px(10.0),
                    ..default()
                },
                TextColor(Color::srgba(0.8, 0.85, 0.92, 0.55)),
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(3.0),
                    top: Val::Px(1.0),
                    ..default()
                },
            ));
        }
        slot.spawn((
            SlotCount(kind),
            Text::new(""),
            TextFont {
                font_size: FontSize::Px(13.0),
                ..default()
            },
            TextColor(Color::WHITE),
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(3.0),
                bottom: Val::Px(1.0),
                ..default()
            },
        ));
    });
}

fn spawn_small_btn(parent: &mut ChildSpawnerCommands, label: &str, action: SettingBtn) {
    parent
        .spawn((
            interactive_button(),
            action,
            Node {
                padding: UiRect::axes(Val::Px(9.0), Val::Px(5.0)),
                justify_content: JustifyContent::Center,
                border: UiRect::all(Val::Px(1.0)),
                ..default()
            },
            BackgroundColor(Color::srgb(0.22, 0.27, 0.35)),
            BorderColor::all(Color::srgb(0.45, 0.52, 0.64)),
        ))
        .with_children(|btn| {
            btn.spawn((
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(12.5),
                    ..default()
                },
                TextColor(Color::WHITE),
            ));
        });
}

fn spawn_setting_row(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    val_kind: SettingValueText,
    buttons: Vec<(&str, SettingBtn)>,
) {
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            column_gap: Val::Px(6.0),
            ..default()
        })
        .with_children(|row| {
            row.spawn((
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(13.5),
                    ..default()
                },
                TextColor(Color::srgb(0.88, 0.9, 0.94)),
            ));
            row.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(4.0),
                ..default()
            })
            .with_children(|right| {
                right.spawn((
                    val_kind,
                    Text::new(""),
                    TextFont {
                        font_size: FontSize::Px(13.5),
                        ..default()
                    },
                    TextColor(Color::srgb(0.95, 0.88, 0.5)),
                    Node {
                        min_width: Val::Px(64.0),
                        ..default()
                    },
                ));
                for (btn_label, action) in buttons {
                    spawn_small_btn(right, btn_label, action);
                }
            });
        });
}

pub fn toggle_pause(
    keys: Res<ButtonInput<KeyCode>>,
    session: Res<GameSession>,
    mut menu: ResMut<MenuState>,
    mut inventory: ResMut<InventoryState>,
    mut windows: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    if session.screen != AppScreen::Playing {
        return;
    }
    if keys.just_pressed(KeyCode::Escape) {
        if inventory.open {
            close_inventory(&mut inventory);
        } else {
            menu.open = !menu.open;
        }
        sync_cursor(&mut windows, menu.open || inventory.open);
    }
    if keys.just_pressed(KeyCode::KeyE) && !menu.open {
        if inventory.open {
            close_inventory(&mut inventory);
        } else {
            inventory.open = true;
        }
        sync_cursor(&mut windows, menu.open || inventory.open);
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
    mut inventory: ResMut<InventoryState>,
    mut player_query: Query<&mut Player>,
) {
    if session.screen != AppScreen::Playing || menu.open || inventory.open {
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

pub fn inventory_interactions(
    mouse: Res<ButtonInput<MouseButton>>,
    mut inv_state: ResMut<InventoryState>,
    inv_btns: Query<(&Interaction, &InventorySlotBtn)>,
    craft_btns: Query<(&Interaction, &CraftGridBtn)>,
    output_btn: Query<&Interaction, With<CraftOutputBtn>>,
    quick_btns: Query<(&Interaction, &QuickCraftBtn)>,
) {
    if !inv_state.open {
        return;
    }
    let right_click = mouse.just_pressed(MouseButton::Right);

    // 1. Inventory slots
    for (interaction, btn) in &inv_btns {
        let left_click = *interaction == Interaction::Pressed && mouse.just_pressed(MouseButton::Left);
        let r_click = *interaction == Interaction::Hovered && right_click;
        if left_click || r_click {
            let mut held = inv_state.held.take();
            if let Some(slot) = inv_state.inventory.slots.get_mut(btn.0) {
                if left_click {
                    handle_slot_left_click(slot, &mut held);
                } else {
                    handle_slot_right_click(slot, &mut held);
                }
            }
            inv_state.held = held;
        }
    }

    // 2. Crafting grid slots
    for (interaction, btn) in &craft_btns {
        let left_click = *interaction == Interaction::Pressed && mouse.just_pressed(MouseButton::Left);
        let r_click = *interaction == Interaction::Hovered && right_click;
        if left_click || r_click {
            let mut held = inv_state.held.take();
            if let Some(slot) = inv_state.crafting_grid.get_mut(btn.0) {
                if left_click {
                    handle_slot_left_click(slot, &mut held);
                } else {
                    handle_slot_right_click(slot, &mut held);
                }
            }
            inv_state.held = held;
        }
    }

    // 3. Crafting output slot
    if let Ok(interaction) = output_btn.single() {
        if *interaction == Interaction::Pressed && mouse.just_pressed(MouseButton::Left) {
            if let Some(recipe_idx) =
                match_grid(&inv_state.crafting_grid, 3, &inv_state.recipes)
            {
                let recipe = inv_state.recipes[recipe_idx].clone();
                let mut grid = std::mem::take(&mut inv_state.crafting_grid);
                inv_state.inventory.craft_grid(&mut grid, 3, &recipe);
                inv_state.crafting_grid = grid;
            }
        }
    }

    // 4. Quick-craft recipe buttons
    for (interaction, btn) in &quick_btns {
        if *interaction == Interaction::Pressed && mouse.just_pressed(MouseButton::Left) {
            if let Some(recipe) = inv_state.recipes.get(btn.0).cloned() {
                inv_state.inventory.craft_from_inventory(&recipe);
            }
        }
    }
}

fn handle_slot_left_click(slot: &mut Option<ItemStack>, held: &mut Option<ItemStack>) {
    match (slot.take(), held.take()) {
        (None, None) => {}
        (Some(s), None) => *held = Some(s),
        (None, Some(h)) => *slot = Some(h),
        (Some(mut s), Some(mut h)) => {
            if s.id == h.id && s.count < 64 {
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
            let take = (s.count + 1) / 2;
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
        (Some(s), Some(h)) if s.id == h.id && s.count < 64 => {
            s.count += 1;
            h.count -= 1;
            if h.count == 0 {
                *held = None;
            }
        }
        _ => {}
    }
}

#[derive(SystemParam)]
pub struct HudTexts<'w, 's> {
    hud: Query<'w, 's, &'static mut Text, (With<HudInfoText>, Without<HotbarItemLabel>, Without<HeldItemText>, Without<ModsListText>, Without<SlotCount>, Without<QuickCraftLabel>, Without<SettingValueText>, Without<MainMenuField>)>,
    hotbar_label: Query<'w, 's, &'static mut Text, (With<HotbarItemLabel>, Without<HudInfoText>, Without<HeldItemText>, Without<ModsListText>, Without<SlotCount>, Without<QuickCraftLabel>, Without<SettingValueText>, Without<MainMenuField>)>,
    held: Query<'w, 's, &'static mut Text, (With<HeldItemText>, Without<HudInfoText>, Without<HotbarItemLabel>, Without<ModsListText>, Without<SlotCount>, Without<QuickCraftLabel>, Without<SettingValueText>, Without<MainMenuField>)>,
    mods: Query<'w, 's, &'static mut Text, (With<ModsListText>, Without<HudInfoText>, Without<HotbarItemLabel>, Without<HeldItemText>, Without<SlotCount>, Without<QuickCraftLabel>, Without<SettingValueText>, Without<MainMenuField>)>,
    setting_vals: Query<'w, 's, (&'static SettingValueText, &'static mut Text), (Without<HudInfoText>, Without<HotbarItemLabel>, Without<HeldItemText>, Without<ModsListText>, Without<SlotCount>, Without<QuickCraftLabel>, Without<MainMenuField>)>,
    main_menu_fields: Query<'w, 's, (&'static MainMenuField, &'static mut Text), (Without<HudInfoText>, Without<HotbarItemLabel>, Without<HeldItemText>, Without<ModsListText>, Without<SlotCount>, Without<QuickCraftLabel>, Without<SettingValueText>)>,
}

#[derive(SystemParam)]
pub struct HudModals<'w, 's> {
    mining_bg: Query<'w, 's, &'static mut Node, (With<MiningBarBg>, Without<InventoryModal>, Without<SettingsModal>, Without<ModsSection>, Without<MiningBarFill>, Without<SurvivalBarsRoot>, Without<MainMenuModal>, Without<GameplayHud>)>,
    mining_fill: Query<'w, 's, &'static mut Node, (With<MiningBarFill>, Without<InventoryModal>, Without<SettingsModal>, Without<ModsSection>, Without<MiningBarBg>, Without<SurvivalBarsRoot>, Without<MainMenuModal>, Without<GameplayHud>)>,
    survival_bars: Query<'w, 's, &'static mut Node, (With<SurvivalBarsRoot>, Without<InventoryModal>, Without<SettingsModal>, Without<ModsSection>, Without<MiningBarBg>, Without<MiningBarFill>, Without<MainMenuModal>, Without<GameplayHud>)>,
    hearts: Query<'w, 's, (&'static HeartPip, &'static mut BackgroundColor), (Without<HotbarSlotUi>, Without<QuickCraftBtn>, Without<HungerPip>)>,
    hungers: Query<'w, 's, (&'static HungerPip, &'static mut BackgroundColor), (Without<HotbarSlotUi>, Without<QuickCraftBtn>, Without<HeartPip>)>,
}

#[derive(SystemParam)]
pub struct HudSlots<'w, 's> {
    hotbar_boxes: Query<'w, 's, (&'static HotbarSlotUi, &'static mut BorderColor, &'static mut BackgroundColor)>,
    slot_icons: Query<'w, 's, (&'static SlotIcon, &'static mut ImageNode, &'static mut Node), (Without<InventoryModal>, Without<SettingsModal>, Without<ModsSection>, Without<MiningBarBg>, Without<MiningBarFill>, Without<SurvivalBarsRoot>, Without<MainMenuModal>, Without<GameplayHud>)>,
    slot_counts: Query<'w, 's, (&'static SlotCount, &'static mut Text), (Without<HudInfoText>, Without<HotbarItemLabel>, Without<HeldItemText>, Without<ModsListText>, Without<QuickCraftLabel>, Without<SettingValueText>, Without<MainMenuField>)>,
    quick_btns: Query<'w, 's, (&'static QuickCraftBtn, &'static mut BackgroundColor), (Without<HotbarSlotUi>, Without<HeartPip>, Without<HungerPip>)>,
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
    let target = BorderColor::all(next);
    if *border != target {
        *border = target;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn refresh_hud(
    time: Res<Time>,
    mut fps_tracker: ResMut<FpsTracker>,
    keys: Res<ButtonInput<KeyCode>>,
    session: Res<GameSession>,
    shader_state: Res<ShaderPackState>,
    menu: Res<MenuState>,
    inv_state: Res<InventoryState>,
    settings: Res<RuntimeSettings>,
    world: Res<WorldState>,
    mods: Res<ModManager>,
    icons: Res<ItemIconAssets>,
    day_time: Res<DayTime>,
    player_query: Query<(&Transform, &Player)>,
    mut texts: HudTexts,
    mut modals: HudModals,
    mut slots: HudSlots,
) {
    let Ok((transform, player)) = player_query.single() else {
        return;
    };
    fps_tracker.elapsed += time.delta_secs();
    fps_tracker.frames += 1;
    if fps_tracker.elapsed >= 0.45 {
        fps_tracker.displayed_fps = fps_tracker.frames as f32 / fps_tracker.elapsed.max(0.001);
        fps_tracker.elapsed = 0.0;
        fps_tracker.frames = 0;
    }
    let fps = fps_tracker.displayed_fps;

    if let Ok(mut bars) = modals.survival_bars.single_mut() {
        set_display_if_changed(
            &mut bars,
            if settings.0.creative {
                Display::None
            } else {
                Display::Flex
            },
        );
    }
    if !settings.0.creative {
        for (pip, mut bg) in &mut modals.hearts {
            let threshold = (pip.0 as f32 + 1.0) * 2.0;
            let col = if player.health >= threshold {
                Color::srgb(0.88, 0.16, 0.2)
            } else if player.health >= threshold - 1.0 {
                Color::srgb(0.55, 0.14, 0.18)
            } else {
                Color::srgb(0.18, 0.18, 0.22)
            };
            set_bg_if_changed(&mut bg, col);
        }
        for (pip, mut bg) in &mut modals.hungers {
            let threshold = (pip.0 as f32 + 1.0) * 2.0;
            let col = if player.hunger >= threshold {
                Color::srgb(0.82, 0.52, 0.2)
            } else if player.hunger >= threshold - 1.0 {
                Color::srgb(0.52, 0.34, 0.16)
            } else {
                Color::srgb(0.18, 0.18, 0.22)
            };
            set_bg_if_changed(&mut bg, col);
        }
    }

    // Update Main Menu fields only while Main Menu is visible
    if session.screen == AppScreen::MainMenu {
        for (field, mut text) in &mut texts.main_menu_fields {
            let next = match field {
                MainMenuField::PackInfo => {
                    let tex = settings
                        .0
                        .selected_pack
                        .as_deref()
                        .unwrap_or("Built-in Fallback");
                    format!("Textures: {tex}  |  Shaders: {}", shader_state.pack_title)
                }
                MainMenuField::NewWorldName => {
                    if session.editing_name {
                        format!("{}_", session.new_world_name)
                    } else {
                        session.new_world_name.clone()
                    }
                }
                MainMenuField::NewWorldSeed => {
                    if session.editing_seed {
                        format!("{}_", session.new_world_seed)
                    } else {
                        session.new_world_seed.clone()
                    }
                }
                MainMenuField::NewWorldMode => {
                    if session.new_world_creative {
                        "Creative".into()
                    } else {
                        "Survival".into()
                    }
                }
                MainMenuField::WorldsList => {
                    let total = session.worlds_cache.len();
                    if total == 0 {
                        "No saved worlds in ./saves yet.\nCreate a world on the left!".into()
                    } else {
                        const WINDOW: usize = 8;
                        let sel_idx = session
                            .selected_world_id
                            .as_ref()
                            .and_then(|id| session.worlds_cache.iter().position(|w| &w.id == id))
                            .unwrap_or(0);
                        let start = if total <= WINDOW {
                            0
                        } else {
                            sel_idx.saturating_sub(WINDOW / 2).min(total - WINDOW)
                        };
                        let end = (start + WINDOW).min(total);
                        let mut list = String::new();
                        if start > 0 {
                            list.push_str(&format!("  ... ({start} more above)\n"));
                        }
                        for (idx, w) in session.worlds_cache[start..end].iter().enumerate() {
                            let real_idx = start + idx + 1;
                            let marker = if session.selected_world_id.as_deref() == Some(&w.id) {
                                ">"
                            } else {
                                " "
                            };
                            let mode = if w.creative { "Creative" } else { "Survival" };
                            list.push_str(&format!(
                                "{marker} {real_idx}. {} ({mode}, seed {})\n",
                                w.name, w.seed
                            ));
                        }
                        if end < total {
                            list.push_str(&format!("  ... ({} more below)\n", total - end));
                        }
                        list
                    }
                }
                MainMenuField::SelectedWorldInfo => {
                    if let Some(sel_id) = &session.selected_world_id {
                        if let Some(w) = session.worlds_cache.iter().find(|w| &w.id == sel_id) {
                            format!("Selected: {}  [folder: saves/{}]", w.name, w.id)
                        } else {
                            String::new()
                        }
                    } else {
                        String::new()
                    }
                }
                MainMenuField::ShaderStatus => {
                    let state = if shader_state.enabled { "ON" } else { "OFF" };
                    format!("{state} ({})", shader_state.profile.as_str())
                }
                MainMenuField::DisplayStatus => {
                    let mode = if settings.0.fullscreen {
                        "Fullscreen"
                    } else {
                        "Windowed"
                    };
                    format!(
                        "{} ({mode}) | {} | FSR: {}",
                        settings.0.resolution_label(),
                        settings.0.frame_limit_label(),
                        settings.0.fsr_mode_enum().label()
                    )
                }
                MainMenuField::StatusMessage => session.status_message.clone(),
            };
            set_text_if_changed(&mut text, &next);
        }
        return;
    }

    // Mining bar
    let mining_active = player.mining > 0.01 && !menu.open && !inv_state.open;
    if let Ok(mut bg) = modals.mining_bg.single_mut() {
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
        if let Ok(mut fill) = modals.mining_fill.single_mut() {
            fill.width = Val::Percent((player.mining.clamp(0.0, 1.0)) * 100.0);
        }
    }

    // Top-left HUD text
    if let Ok(mut text) = texts.hud.single_mut() {
        if keys.pressed(KeyCode::F3) {
            let wx = transform.translation.x.floor() as i32;
            let wz = transform.translation.z.floor() as i32;
            let biome = world.0.biome_at(wx, wz);
            let dbg = format!(
                "FPS {:.0} ({}) | FSR: {} | XYZ {:.1} {:.1} {:.1} | Chunk {},{} | Biome: {} | Mode: {} | HP {:.0}/20 Food {:.0}/20",
                fps,
                settings.0.frame_limit_label(),
                settings.0.fsr_mode_enum().as_str(),
                transform.translation.x,
                transform.translation.y,
                transform.translation.z,
                wx.div_euclid(16),
                wz.div_euclid(16),
                biome.name(),
                if settings.0.creative { "Creative" } else { "Survival" },
                player.health,
                player.hunger,
            );
            set_text_if_changed(&mut text, &dbg);
        } else {
            set_text_if_changed(
                &mut text,
                "WASD move | LMB mine | RMB place | 1-9 hotbar | E inventory & craft | Esc settings | F3 debug",
            );
        }
    }

    // Selected hotbar item name
    if let Ok(mut label) = texts.hotbar_label.single_mut() {
        let next = match inv_state.inventory.selected_item() {
            Some(stack) => display_name(&stack.id),
            None => "Empty Hand",
        };
        set_text_if_changed(&mut label, next);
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

    // Craft output preview (only needed when inventory modal is open)
    let craft_output: Option<ItemStack> = if inv_state.open {
        match_grid(&inv_state.crafting_grid, 3, &inv_state.recipes)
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

    // Update visible slot icons & counts (skip hidden inventory/craft slots when inventory is closed)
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

    for (slot_count, mut text) in &mut slots.slot_counts {
        if !inv_state.open && !matches!(slot_count.0, SlotKind::Hotbar(_)) {
            continue;
        }
        if let Some(stack) = lookup_slot(slot_count.0) {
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

    if inv_state.open {
        if let Ok(mut held) = texts.held.single_mut() {
            let next = match &inv_state.held {
                Some(s) => format!("Holding: {} x{}", display_name(&s.id), s.count),
                None => "Click slot to move items".to_string(),
            };
            set_text_if_changed(&mut held, &next);
        }

        for (qc_btn, mut bg) in &mut slots.quick_btns {
            let can = inv_state
                .recipes
                .get(qc_btn.0)
                .is_some_and(|r| inv_state.inventory.can_craft_from_inventory(r));
            let col = if can {
                Color::srgb(0.16, 0.36, 0.22)
            } else {
                Color::srgb(0.16, 0.18, 0.22)
            };
            set_bg_if_changed(&mut bg, col);
        }
    }

    // Update settings value labels & mods list only while Settings modal is open
    if menu.open {
        let len = crate::lighting::DAY_LENGTH_SECS;
        for (val_kind, mut text) in &mut texts.setting_vals {
            let next = match val_kind {
                SettingValueText::Creative => {
                    if settings.0.creative {
                        "Creative".into()
                    } else {
                        "Survival".into()
                    }
                }
                SettingValueText::RenderDist => format!("{} ch", settings.0.render_distance),
                SettingValueText::Fov => format!("{:.0} deg", settings.0.fov),
                SettingValueText::DaySpeed => format!("{:.2}x", settings.0.day_speed),
                SettingValueText::TimeOfDay => {
                    let phase = day_time.0.rem_euclid(len);
                    let total_mins = ((phase / len) * 1440.0 + 360.0).rem_euclid(1440.0) as u32;
                    let hour = total_mins / 60;
                    let minute = total_mins % 60;
                    let label = if phase < len * 0.12 {
                        "Dawn"
                    } else if phase < len * 0.44 {
                        "Day"
                    } else if phase < len * 0.56 {
                        "Dusk"
                    } else {
                        "Night"
                    };
                    format!("{label} ({hour:02}:{minute:02})")
                }
                SettingValueText::Mute => {
                    if settings.0.muted {
                        "MUTED".into()
                    } else {
                        "ON".into()
                    }
                }
                SettingValueText::Shaders => {
                    let st = if shader_state.enabled { "ON" } else { "OFF" };
                    format!("{st} ({})", shader_state.profile.as_str())
                }
                SettingValueText::Gamma => format!("{:.2}", settings.0.gamma),
                SettingValueText::Exposure => format!("{:+.2} EV", settings.0.bsl_exposure),
                SettingValueText::Shadows => {
                    if settings.0.shadows_enabled {
                        "ON".into()
                    } else {
                        "OFF".into()
                    }
                }
                SettingValueText::Bloom => {
                    if settings.0.bloom_enabled {
                        "ON".into()
                    } else {
                        "OFF".into()
                    }
                }
                SettingValueText::Saturation => format!("{:.2}", settings.0.saturation),
                SettingValueText::Sharpness => format!("{:.2}", settings.0.cas_strength),
                SettingValueText::Resolution => settings.0.resolution_label(),
                SettingValueText::DisplayMode => {
                    if settings.0.fullscreen {
                        "Fullscreen".into()
                    } else {
                        "Windowed".into()
                    }
                }
                SettingValueText::FrameLimit => settings.0.frame_limit_label(),
                SettingValueText::Fsr => settings.0.fsr_mode_enum().label().into(),
            };
            set_text_if_changed(&mut text, &next);
        }

        if menu.mods_page {
            if let Ok(mut text) = texts.mods.single_mut() {
                let next = if mods.mods.is_empty() {
                    "No mod folders discovered under ./mods".into()
                } else {
                    let mut out = String::from("Discovered Mods (1-9 toggle):\n");
                    for (i, d) in mods.mods.iter().take(9).enumerate() {
                        out.push_str(&format!(
                            "{}. {} v{} [{}]\n",
                            i + 1,
                            d.manifest.name,
                            d.manifest.version,
                            if d.manifest.enabled { "ON" } else { "OFF" }
                        ));
                    }
                    out
                };
                set_text_if_changed(&mut text, &next);
            }
        }
    }
}

pub fn apply_fov(
    settings: Res<RuntimeSettings>,
    mut cameras: Query<&mut Projection, With<Camera3d>>,
) {
    let Ok(mut projection) = cameras.single_mut() else {
        return;
    };
    if let Projection::Perspective(perspective) = &mut *projection {
        perspective.fov = settings.0.fov.to_radians();
    }
}

#[derive(SystemParam)]
pub struct WorldMenuParams<'w, 's> {
    commands: Commands<'w, 's>,
    meshes: ResMut<'w, Assets<Mesh>>,
    world: ResMut<'w, WorldState>,
    streamer: ResMut<'w, ChunkStreamer>,
    entity_map: ResMut<'w, ChunkEntityMap>,
    render_assets: Res<'w, ChunkRenderAssets>,
    day_time: ResMut<'w, DayTime>,
    inventory: ResMut<'w, InventoryState>,
    player_query: Query<'w, 's, (&'static mut Transform, &'static mut Player)>,
    chunk_entities: Query<'w, 's, Entity, With<ChunkMesh>>,
    water_entities: Query<'w, 's, Entity, With<ChunkWaterMesh>>,
    windows: Query<'w, 's, &'static mut CursorOptions, With<PrimaryWindow>>,
}

#[derive(SystemParam)]
pub struct PauseSaveParams<'w, 's> {
    commands: Commands<'w, 's>,
    world: ResMut<'w, WorldState>,
    streamer: ResMut<'w, ChunkStreamer>,
    entity_map: ResMut<'w, ChunkEntityMap>,
    day_time: ResMut<'w, DayTime>,
    inventory: ResMut<'w, InventoryState>,
    player_query: Query<'w, 's, (&'static Transform, &'static Player)>,
    chunk_entities: Query<'w, 's, Entity, With<ChunkMesh>>,
    water_entities: Query<'w, 's, Entity, With<ChunkWaterMesh>>,
    windows: Query<'w, 's, &'static mut CursorOptions, With<PrimaryWindow>>,
}

pub fn pause_menu_actions(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut menu: ResMut<MenuState>,
    mut settings: ResMut<RuntimeSettings>,
    mut shader_state: ResMut<ShaderPackState>,
    mut mods: ResMut<ModManager>,
    mut session: ResMut<GameSession>,
    mut audio: ResMut<AudioState>,
    mut exit: MessageWriter<AppExit>,
    mut p: PauseSaveParams,
    btns: Query<(&Interaction, &SettingBtn)>,
) {
    if session.screen != AppScreen::Playing || !menu.open {
        return;
    }

    // Mouse button clicks on Settings UI
    if mouse.just_pressed(MouseButton::Left) {
        for (interaction, action) in &btns {
            if *interaction != Interaction::Pressed {
                continue;
            }
            match *action {
                SettingBtn::Resume => {
                    menu.open = false;
                    sync_cursor(&mut p.windows, false);
                }
                SettingBtn::SaveWorld => {
                    match crate::save_current_world(
                        &mut p.world,
                        &mut session,
                        &settings,
                        &p.day_time,
                        &p.inventory,
                        &p.player_query,
                    ) {
                        Ok(()) => session.status_message = "World saved!".to_string(),
                        Err(err) => session.status_message = format!("Save error: {err}"),
                    }
                }
                SettingBtn::MainMenu => {
                    let _ = crate::save_current_world(
                        &mut p.world,
                        &mut session,
                        &settings,
                        &p.day_time,
                        &p.inventory,
                        &p.player_query,
                    );
                    for e in &p.chunk_entities {
                        p.commands.entity(e).despawn();
                    }
                    for e in &p.water_entities {
                        p.commands.entity(e).despawn();
                    }
                    p.world.0.loaded.clear();
                    p.world.0.dirty_chunks.clear();
                    p.streamer.reset();
                    p.entity_map.clear();
                    session.screen = AppScreen::MainMenu;
                    session.worlds_cache = save_load::list_worlds();
                    if session.selected_world_id.is_none() {
                        session.selected_world_id = session.worlds_cache.first().map(|w| w.id.clone());
                    }
                    menu.open = false;
                    menu.mods_page = false;
                    sync_cursor(&mut p.windows, true);
                }
                SettingBtn::ToggleCreative => {
                    settings.0.creative = !settings.0.creative;
                    save_settings(&settings.0);
                }
                SettingBtn::RenderDist(delta) => {
                    let next = (settings.0.render_distance as i8 + delta).clamp(2, 32) as u8;
                    settings.0.render_distance = next;
                    save_settings(&settings.0);
                }
                SettingBtn::Fov(delta) => {
                    settings.0.fov = (settings.0.fov + delta).clamp(50.0, 110.0);
                    save_settings(&settings.0);
                }
                SettingBtn::DaySpeed(delta) => {
                    settings.0.day_speed = (settings.0.day_speed + delta).clamp(0.0, 5.0);
                    save_settings(&settings.0);
                }
                SettingBtn::ToggleFreezeTime => {
                    settings.0.day_speed = if settings.0.day_speed > 0.01 { 0.0 } else { 1.0 };
                    save_settings(&settings.0);
                }
                SettingBtn::SetTime(t) => {
                    p.day_time.0 = t;
                }
                SettingBtn::ToggleMute => {
                    settings.0.muted = !settings.0.muted;
                    audio.muted = settings.0.muted;
                    save_settings(&settings.0);
                }
                SettingBtn::ToggleShaders => {
                    shader_state.enabled = !shader_state.enabled;
                    settings.0.shaders_enabled = shader_state.enabled;
                    save_settings(&settings.0);
                }
                SettingBtn::CycleShaderProfile => {
                    shader_state.profile = shader_state.profile.next();
                    settings.0.shader_profile = shader_state.profile.as_str().to_string();
                    save_settings(&settings.0);
                }
                SettingBtn::Gamma(delta) => {
                    settings.0.gamma = ((settings.0.gamma + delta) * 100.0).round() / 100.0;
                    settings.0.gamma = settings.0.gamma.clamp(0.4, 2.5);
                    save_settings(&settings.0);
                }
                SettingBtn::Exposure(delta) => {
                    settings.0.bsl_exposure =
                        ((settings.0.bsl_exposure + delta) * 100.0).round() / 100.0;
                    settings.0.bsl_exposure = settings.0.bsl_exposure.clamp(-3.0, 2.5);
                    save_settings(&settings.0);
                }
                SettingBtn::ToggleShadows => {
                    settings.0.shadows_enabled = !settings.0.shadows_enabled;
                    save_settings(&settings.0);
                }
                SettingBtn::ToggleBloom => {
                    settings.0.bloom_enabled = !settings.0.bloom_enabled;
                    save_settings(&settings.0);
                }
                SettingBtn::Saturation(delta) => {
                    settings.0.saturation =
                        ((settings.0.saturation + delta) * 100.0).round() / 100.0;
                    settings.0.saturation = settings.0.saturation.clamp(0.3, 1.8);
                    save_settings(&settings.0);
                }
                SettingBtn::Sharpness(delta) => {
                    settings.0.cas_strength =
                        ((settings.0.cas_strength + delta) * 100.0).round() / 100.0;
                    settings.0.cas_strength = settings.0.cas_strength.clamp(0.0, 1.0);
                    save_settings(&settings.0);
                }
                SettingBtn::StepResolution(forward) => {
                    settings.0.step_resolution(forward);
                    save_settings(&settings.0);
                }
                SettingBtn::ToggleFullscreen => {
                    settings.0.fullscreen = !settings.0.fullscreen;
                    save_settings(&settings.0);
                }
                SettingBtn::StepFrameLimit(forward) => {
                    settings.0.step_frame_limit(forward);
                    save_settings(&settings.0);
                }
                SettingBtn::StepFsr(forward) => {
                    settings.0.step_fsr_mode(forward);
                    save_settings(&settings.0);
                }
                SettingBtn::ToggleMods => {
                    menu.mods_page = !menu.mods_page;
                }
                SettingBtn::ReloadMods => {
                    *mods = ModManager::discover("mods");
                    p.world.0.custom_blocks = mods.blocks.clone();
                }
                SettingBtn::OpenMods => open_folder("mods"),
                SettingBtn::OpenPacks => open_folder("resourcepacks"),
                SettingBtn::Quit => {
                    exit.write(AppExit::Success);
                }
            }
        }
    }

    // Keyboard shortcuts still work too
    if keys.just_pressed(KeyCode::KeyM) {
        menu.mods_page = !menu.mods_page;
    }
    if keys.just_pressed(KeyCode::KeyC) {
        settings.0.creative = !settings.0.creative;
        save_settings(&settings.0);
    }
    if keys.just_pressed(KeyCode::KeyR) {
        settings.0.render_distance = if settings.0.render_distance >= 32 {
            2
        } else {
            settings.0.render_distance + 1
        };
        save_settings(&settings.0);
    }
    if keys.just_pressed(KeyCode::Equal) {
        settings.0.fov = (settings.0.fov + 5.0).min(110.0);
        save_settings(&settings.0);
    }
    if keys.just_pressed(KeyCode::Minus) {
        settings.0.fov = (settings.0.fov - 5.0).max(50.0);
        save_settings(&settings.0);
    }
    if keys.just_pressed(KeyCode::KeyT) {
        settings.0.muted = !settings.0.muted;
        audio.muted = settings.0.muted;
        save_settings(&settings.0);
    }
    if keys.just_pressed(KeyCode::KeyO) {
        open_folder("mods");
    }
    if keys.just_pressed(KeyCode::KeyP) {
        open_folder("resourcepacks");
    }

    if menu.mods_page {
        if keys.just_pressed(KeyCode::KeyL) {
            *mods = ModManager::discover("mods");
            p.world.0.custom_blocks = mods.blocks.clone();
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
                let toggled = if let Some(discovered) = mods.mods.get_mut(index) {
                    discovered.manifest.enabled = !discovered.manifest.enabled;
                    persist_manifest(discovered);
                    true
                } else {
                    false
                };
                if toggled {
                    *mods = ModManager::discover("mods");
                    p.world.0.custom_blocks = mods.blocks.clone();
                }
            }
        }
    }
}

fn save_settings(settings: &crate::settings::GameSettings) {
    if let Err(error) = settings.save("settings.json") {
        eprintln!("Could not save settings.json: {error}");
    }
}

fn persist_manifest(discovered: &DiscoveredMod) {
    match toml::to_string(&discovered.manifest) {
        Ok(contents) => {
            if let Err(error) = fs::write(discovered.root.join("mod.toml"), contents) {
                eprintln!(
                    "Could not persist mod {}: {error}",
                    discovered.manifest.id
                );
            }
        }
        Err(error) => eprintln!(
            "Could not serialize mod {}: {error}",
            discovered.manifest.id
        ),
    }
}

fn open_folder(path: &str) {
    #[cfg(target_os = "windows")]
    let result = Command::new("explorer").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let result = Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = Command::new("xdg-open").arg(path).spawn();
    if let Err(error) = result {
        eprintln!("Could not open {path}: {error}");
    }
}

pub fn main_menu_actions(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut session: ResMut<GameSession>,
    mut settings: ResMut<RuntimeSettings>,
    mut shader_state: ResMut<ShaderPackState>,
    mut menu: ResMut<MenuState>,
    mut p: WorldMenuParams,
    mut exit: MessageWriter<AppExit>,
    btns: Query<(&Interaction, &MainMenuBtn)>,
) {
    if session.screen != AppScreen::MainMenu {
        return;
    }

    if session.editing_name || session.editing_seed {
        handle_text_input(&keys, &mut session);
    }

    if !mouse.just_pressed(MouseButton::Left) {
        return;
    }

    for (interaction, action) in &btns {
        if *interaction != Interaction::Pressed {
            continue;
        }
        match *action {
            MainMenuBtn::EditName => {
                session.editing_name = !session.editing_name;
                session.editing_seed = false;
            }
            MainMenuBtn::EditSeed => {
                session.editing_seed = !session.editing_seed;
                session.editing_name = false;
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
            MainMenuBtn::ToggleShaders => {
                shader_state.enabled = !shader_state.enabled;
                settings.0.shaders_enabled = shader_state.enabled;
                save_settings(&settings.0);
            }
            MainMenuBtn::CycleShaderProfile => {
                shader_state.profile = shader_state.profile.next();
                settings.0.shader_profile = shader_state.profile.as_str().to_string();
                save_settings(&settings.0);
            }
            MainMenuBtn::CycleResolution => {
                settings.0.step_resolution(true);
                save_settings(&settings.0);
            }
            MainMenuBtn::ToggleFullscreen => {
                settings.0.fullscreen = !settings.0.fullscreen;
                save_settings(&settings.0);
            }
            MainMenuBtn::CycleFrameLimit => {
                settings.0.step_frame_limit(true);
                save_settings(&settings.0);
            }
            MainMenuBtn::CycleFsr => {
                settings.0.step_fsr_mode(true);
                save_settings(&settings.0);
            }
            MainMenuBtn::Quit => {
                exit.write(AppExit::Success);
            }
        }
    }
}

fn parse_seed(raw: &str) -> u64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0xC0FFEE;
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
        return;
    }

    let target = if session.editing_name {
        &mut session.new_world_name
    } else {
        &mut session.new_world_seed
    };

    if keys.just_pressed(KeyCode::Backspace) {
        target.pop();
        return;
    }

    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let max_len = 22;
    if target.len() >= max_len {
        return;
    }

    let mappings: [(KeyCode, char, char); 38] = [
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
    ];

    for (code, lower, upper) in mappings {
        if keys.just_pressed(code) {
            target.push(if shift { upper } else { lower });
        }
    }
}

// Bevy 0.20's headless Button does not require the legacy Interaction
// component. Existing mouse handlers below intentionally still use it.
fn interactive_button() -> impl Bundle {
    (Button, Interaction::None, bevy::ui::FocusPolicy::Block)
}

/// UI screen state must not depend on the player query used by refresh_hud.
pub fn sync_menu_visibility(
    session: Res<GameSession>,
    menu: Res<MenuState>,
    inventory: Res<InventoryState>,
    mut nodes: Query<(
        &mut Node, &mut Visibility,
        Option<&MainMenuModal>, Option<&GameplayHud>,
        Option<&InventoryModal>, Option<&SettingsModal>, Option<&ModsSection>,
    ), Or<(With<MainMenuModal>, With<GameplayHud>, With<InventoryModal>,
        With<SettingsModal>, With<ModsSection>)>>,
) {
    let playing = session.screen == AppScreen::Playing;
    for (mut node, mut visibility, main, hud, inv, settings, mods) in &mut nodes {
        let show = if main.is_some() { !playing }
            else if hud.is_some() { playing }
            else if inv.is_some() { playing && inventory.open && !menu.open }
            else if settings.is_some() { playing && menu.open }
            else { mods.is_some() && playing && menu.open && menu.mods_page };
        let display = if show { Display::Flex } else { Display::None };
        let visible = if show { Visibility::Inherited } else { Visibility::Hidden };
        if node.display != display { node.display = display; }
        if *visibility != visible { *visibility = visible; }
    }
}