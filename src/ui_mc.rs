//! Minecraft-faithful UI redesign (see `TODO/aaa.txt`).
//!
//! Flat gray buttons with black borders, the exact screen layouts from the
//! design file — main menu, "Menu gry" pause menu, "Opcje" hub,
//! "Ustawienia grafiki" and "Sterowanie" — plus the logo video splash that
//! plays before the first loading screen in builds.
//!
//! Buttons that map onto existing behaviour carry the game's own action
//! components (`PauseBtn`, `MainMenuBtn`, `OptionAction`), so the established
//! click handlers keep working unchanged.

use bevy::asset::LoadState;
use bevy::prelude::*;
use bevy::text::FontSource;
use bevy::ui_widgets::Button;

use crate::ui_hud::{DynamicText, MainMenuBtn, OptionAction, OptionId, PauseBtn};
use crate::{AppScreen, GameSession, MenuState, RuntimeSettings};

// ── Style, 1:1 from TODO/aaa.txt ─────────────────────────────────────────
const BTN: Color = Color::srgb(0.435, 0.435, 0.435); // #6f6f6f
const BTN_HOVER: Color = Color::srgb(0.50, 0.51, 0.56); // #7f8190
const SLIDER_BG: Color = Color::srgb(0.12, 0.12, 0.12);
const HALF: f32 = 200.0;
const FULL: f32 = 408.0;

const LOGO_FRAMES: usize = 264;
const LOGO_FPS: f32 = 24.0;

// ── Resources & components ───────────────────────────────────────────────

#[derive(Resource)]
pub struct McFont(pub Handle<Font>);

/// Full-screen logo video splash (before the first loading screen).
#[derive(Resource)]
pub struct LogoSplash {
    pub frames: Vec<Handle<Image>>,
    pub audio: Handle<AudioSource>,
    pub time: f32,
    pub audio_started: bool,
    pub waited: f32,
}

#[derive(Component)]
pub struct LogoModal;

#[derive(Component)]
pub struct LogoFrameImage;

#[derive(Component)]
pub struct McOptionsPanel;

#[derive(Component)]
pub struct McVideoPanel;

#[derive(Component)]
pub struct McControlsPanel;

/// Flat #6f6f6f button that recolors on hover.
#[derive(Component)]
pub struct McButton;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum McPanel {
    Options,
    Video,
    Controls,
}

#[derive(Resource, Default)]
pub struct McUiState {
    pub panel: Option<McPanel>,
    /// Hub opened from the in-game pause (true) or from the title screen.
    pub from_pause: bool,
}

#[derive(Component, Clone, Copy)]
pub enum McNav {
    OpenOptions,
    OpenVideo,
    OpenControls,
    /// "Gotowe": leave the hub, returning to pause or title.
    CloseAll,
    /// Video / controls → back to the "Opcje" hub.
    Back,
    /// Open the game's legacy settings modal (audio, resource packs, …).
    OpenLegacy,
    /// Cycle Bevy's `UiScale`.
    CycleGuiScale,
    /// Design-spec placeholder button (as in the reference layouts).
    Nop,
}

// ── Font: VT323 on every piece of UI text ────────────────────────────────

pub fn setup_mc_font(mut commands: Commands, assets: Res<AssetServer>) {
    let handle = assets.load("fonts/VT323-Regular.ttf");
    commands.insert_resource(McFont(handle));
}

pub fn apply_mc_font(font: Res<McFont>, mut added: Query<&mut TextFont, Added<Text>>) {
    for mut text_font in &mut added {
        text_font.font = FontSource::Handle(font.0.clone());
    }
}

// ── Button hover ─────────────────────────────────────────────────────────

#[allow(deprecated)]
pub fn mc_button_hover(
    mut query: Query<(&Interaction, &mut BackgroundColor), With<McButton>>,
) {
    for (interaction, mut bg) in &mut query {
        let target = match interaction {
            Interaction::Hovered | Interaction::Pressed => BTN_HOVER,
            Interaction::None => BTN,
        };
        if bg.0 != target {
            bg.0 = target;
        }
    }
}

// ── Logo video splash ────────────────────────────────────────────────────

pub fn setup_logo_splash(mut commands: Commands, assets: Res<AssetServer>) {
    let mut frames = Vec::with_capacity(LOGO_FRAMES);
    for i in 1..=LOGO_FRAMES {
        frames.push(assets.load(format!("video/frames/frame_{i:04}.jpg")));
    }
    let audio: Handle<AudioSource> = assets.load("video/logo_audio.ogg");
    let first = frames[0].clone();
    commands.insert_resource(LogoSplash {
        frames,
        audio,
        time: 0.0,
        audio_started: false,
        waited: 0.0,
    });

    commands
        .spawn((
            LogoModal,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::BLACK),
        ))
        .with_children(|root| {
            root.spawn((
                LogoFrameImage,
                ImageNode::new(first),
                Node {
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
            ));
        });
}

/// Plays `logowideo.mp4` (pre-extracted frames + ogg audio) before the first
/// loading screen. Any key/click skips to the loading screen.
pub fn play_logo_splash(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    assets: Res<AssetServer>,
    mut splash: ResMut<LogoSplash>,
    mut session: ResMut<GameSession>,
    mut commands: Commands,
    mut images: Query<&mut ImageNode, With<LogoFrameImage>>,
) {
    if session.screen != AppScreen::Logo {
        return;
    }

    // Builds must show the video, not a black flash: hold until the first
    // frame is decoded (with a short timeout so a bad asset cannot soft-lock).
    splash.waited += time.delta_secs();
    if !matches!(assets.load_state(&splash.frames[0]), LoadState::Loaded) && splash.waited < 20.0 {
        return;
    }

    if !splash.audio_started {
        splash.audio_started = true;
        commands.spawn((
            AudioPlayer::new(splash.audio.clone()),
            PlaybackSettings::ONCE,
        ));
    }

    let skip = keys.just_pressed(KeyCode::Space)
        || keys.just_pressed(KeyCode::Enter)
        || keys.just_pressed(KeyCode::Escape)
        || mouse.as_ref().is_some_and(|m| m.just_pressed(MouseButton::Left));
    if skip {
        session.screen = AppScreen::Loading;
        return;
    }

    splash.time += time.delta_secs().min(0.05);
    let idx = (splash.time * LOGO_FPS) as usize;
    if idx >= splash.frames.len() {
        session.screen = AppScreen::Loading;
        return;
    }
    if let Ok(mut node) = images.single_mut() {
        let handle = splash.frames[idx].clone();
        if node.image != handle {
            node.image = handle;
        }
    }
}

// ── Shared widgets (1:1 from TODO/aaa.txt) ───────────────────────────────

fn mc_label(text: &str, size: f32) -> impl Bundle {
    (
        Text::new(text),
        TextFont {
            font_size: FontSize::Px(size),
            ..default()
        },
        TextColor(Color::WHITE),
        Pickable::IGNORE,
    )
}

#[allow(deprecated)]
fn mc_action_btn(parent: &mut ChildSpawnerCommands, text: &str, w: f32, action: impl Component) {
    parent
        .spawn((
            McButton,
            Button,
            Interaction::None,
            action,
            Node {
                width: Val::Px(w),
                height: Val::Px(40.0),
                border: UiRect::all(Val::Px(2.0)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(BTN),
            BorderColor::all(Color::BLACK),
        ))
        .with_child(mc_label(text, 22.0));
}

fn mc_btn(parent: &mut ChildSpawnerCommands, text: &str, action: impl Component) {
    mc_action_btn(parent, text, HALF, action);
}

fn mc_wide(parent: &mut ChildSpawnerCommands, text: &str, action: impl Component) {
    mc_action_btn(parent, text, FULL, action);
}

/// Dark slider look (design file); clicking cycles the bound setting when an
/// action component is present.
#[allow(deprecated)]
fn mc_slider_like(parent: &mut ChildSpawnerCommands, text: &str, v: f32, action: impl Component) {
    parent
        .spawn((
            Button,
            Interaction::None,
            action,
            Node {
                width: Val::Px(HALF),
                height: Val::Px(40.0),
                border: UiRect::all(Val::Px(2.0)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(SLIDER_BG),
            BorderColor::all(Color::BLACK),
        ))
        .with_children(|s| {
            s.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(v * 96.0),
                    width: Val::Px(8.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                BackgroundColor(BTN),
                Pickable::IGNORE,
            ));
            s.spawn(mc_label(text, 22.0));
        });
}

/// Setting button whose label self-updates via `DynamicText::OptionValue`.
#[allow(deprecated)]
fn mc_setting_btn(
    parent: &mut ChildSpawnerCommands,
    id: OptionId,
    w: f32,
    slider_look: bool,
    handle_at: f32,
) {
    let mut ec = parent.spawn((
        Button,
        Interaction::None,
        OptionAction::Cycle(id),
        Node {
            width: Val::Px(w),
            height: Val::Px(40.0),
            border: UiRect::all(Val::Px(2.0)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..default()
        },
        BackgroundColor(if slider_look { SLIDER_BG } else { BTN }),
        BorderColor::all(Color::BLACK),
    ));
    if !slider_look {
        ec.insert(McButton);
    }
    ec.with_children(|s| {
        if slider_look {
            s.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(handle_at * 96.0),
                    width: Val::Px(8.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                BackgroundColor(BTN),
                Pickable::IGNORE,
            ));
        }
        s.spawn((
            DynamicText::OptionValue(id),
            Text::new("..."),
            TextFont {
                font_size: FontSize::Px(19.0),
                ..default()
            },
            TextColor(Color::WHITE),
            Pickable::IGNORE,
        ));
    });
}

fn header(parent: &mut ChildSpawnerCommands, text: &str) {
    parent.spawn(mc_label(text, 22.0));
}

fn gap(parent: &mut ChildSpawnerCommands) {
    parent.spawn(Node {
        height: Val::Px(24.0),
        ..default()
    });
}



// ── "Menu gry" — pause screen, layout 1:1 from TODO/aaa.txt ─────────────

pub fn spawn_pause_menu(root: &mut ChildSpawnerCommands) {
    root.spawn(mc_label("Menu gry", 26.0));
    root.spawn(Node {
        column_gap: Val::Px(8.0),
        ..default()
    })
    .with_children(|r| {
        mc_wide(r, "Wróć do gry", PauseBtn::BackToGame);
    });
    root.spawn(Node {
        column_gap: Val::Px(8.0),
        ..default()
    })
    .with_children(|r| {
        mc_btn(r, "Osiągnięcia", McNav::Nop);
        mc_btn(r, "Statystyki", McNav::Nop);
    });
    root.spawn(Node {
        column_gap: Val::Px(8.0),
        ..default()
    })
    .with_children(|r| {
        mc_btn(r, "Opcje…", McNav::OpenOptions);
        mc_btn(r, "Otwórz dla LAN", McNav::Nop);
    });
    root.spawn(Node {
        column_gap: Val::Px(8.0),
        ..default()
    })
    .with_children(|r| {
        mc_wide(r, "Zapisz i wyjdź do menu", PauseBtn::SaveAndQuitToTitle);
    });
}

// ── Main menu buttons, layout 1:1 from TODO/aaa.txt ─────────────────────

pub fn spawn_title_buttons(stack: &mut ChildSpawnerCommands) {
    stack
        .spawn(Node {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            row_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|col| {
            col.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_wide(r, "Jeden gracz", MainMenuBtn::OpenSingleplayer);
            });
            col.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_wide(r, "Wielu graczy", MainMenuBtn::OpenMultiplayer);
            });
            col.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Opcje…", McNav::OpenOptions);
                mc_btn(r, "Wyjdź z gry", MainMenuBtn::Quit);
            });
        });
}

// ── "Opcje" hub, layout 1:1 from TODO/aaa.txt ───────────────────────────

pub fn spawn_options_panel(commands: &mut Commands) {
    commands
        .spawn((
            McOptionsPanel,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(8.0),
                padding: UiRect::top(Val::Px(16.0)),
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
        ))
        .with_children(|root| {
            root.spawn(mc_label("Opcje", 26.0));
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_setting_btn(r, OptionId::Fov, HALF, true, 0.5);
                mc_btn(r, "Online…", McNav::Nop);
            });
            gap(root);
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Dostosuj skórkę…", McNav::Nop);
                mc_btn(r, "Muzyka i dźwięki…", McNav::OpenLegacy);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Grafika…", McNav::OpenVideo);
                mc_btn(r, "Sterowanie…", McNav::OpenControls);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_setting_btn(r, OptionId::Language, HALF, false, 0.0);
                mc_btn(r, "Ustawienia czatu…", McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Paczki zasobów…", McNav::OpenLegacy);
                mc_btn(r, "Ułatwienia dostępu…", McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Dane telemetryczne…", McNav::Nop);
                mc_btn(r, "Autorzy i atrybucje…", McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_wide(r, "Gotowe", McNav::CloseAll);
            });
        });
}

// ── "Ustawienia grafiki", layout 1:1 from TODO/aaa.txt ──────────────────

pub fn spawn_video_panel(commands: &mut Commands) {
    commands
        .spawn((
            McVideoPanel,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(8.0),
                padding: UiRect::top(Val::Px(16.0)),
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
        ))
        .with_children(|root| {
            root.spawn(mc_label("Ustawienia grafiki", 26.0));
            header(root, "Wyświetlanie");
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_slider_like(r, "Tryb pełnoekranowy wyłączny: Bieżący", 0.0, McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_setting_btn(r, OptionId::FrameLimit, HALF, true, 0.6);
                mc_btn(r, "VSync: ON", McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Oszczędzaj FPS przy AFK: ON", McNav::Nop);
                mc_btn(r, "Skala GUI: 1.0x", McNav::CycleGuiScale);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_setting_btn(r, OptionId::DisplayMode, HALF, false, 0.0);
                mc_btn(r, "Wyłączny pełny ekran: OFF", McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_setting_btn(r, OptionId::Gamma, HALF, true, 0.5);
                mc_setting_btn(r, OptionId::GraphicsApi, HALF, false, 0.0);
            });
            header(root, "Jakość i wydajność");
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_setting_btn(r, OptionId::ShaderProfile, HALF, true, 1.0);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_slider_like(r, "Mieszanie biomów: 5x5", 0.5, McNav::Nop);
                mc_setting_btn(r, OptionId::RenderDistance, HALF, true, 1.0);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Budowanie chunków: Półblok.", McNav::Nop);
                mc_slider_like(r, "Zasięg symulacji: 12", 0.4, McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_setting_btn(r, OptionId::AmbientLight, HALF, false, 0.0);
                mc_setting_btn(r, OptionId::CloudVoronoi, HALF, false, 0.0);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Cząsteczki: Wszystkie", McNav::Nop);
                mc_slider_like(r, "Poziomy mipmap: 4", 1.0, McNav::Nop);
            });
            header(root, "Preferencje");
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Wskaźnik autozapisu: ON", McNav::Nop);
                mc_btn(r, "Winieta: ON", McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Wskaźnik ataku: Celownik", McNav::Nop);
                mc_slider_like(r, "Zanikanie chunków: 0,75 s", 0.4, McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_wide(r, "Gotowe", McNav::Back);
            });
        });
}

// ── "Sterowanie", layout 1:1 from TODO/aaa.txt ──────────────────────────

pub fn spawn_controls_panel(commands: &mut Commands) {
    commands
        .spawn((
            McControlsPanel,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(8.0),
                padding: UiRect::top(Val::Px(16.0)),
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
        ))
        .with_children(|root| {
            root.spawn(mc_label("Sterowanie", 26.0));
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Ustawienia myszy…", McNav::Nop);
                mc_btn(r, "Klawisze…", McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Skradanie: Przytrzymaj", McNav::Nop);
                mc_btn(r, "Sprint: Przytrzymaj", McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Atak/Niszczenie: Przytrzymaj", McNav::Nop);
                mc_btn(r, "Użyj/Postaw: Przytrzymaj", McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Auto-skok: OFF", McNav::Nop);
                mc_slider_like(r, "Okno sprintu: 7", 0.5, McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Skróty klawiszowe: ON", McNav::Nop);
                mc_btn(r, "Karta operatora: OFF", McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_wide(r, "Gotowe", McNav::Back);
            });
        });
}

// ── Panel spawning & visibility ─────────────────────────────────────────

pub fn setup_mc_panels(mut commands: Commands) {
    spawn_options_panel(&mut commands);
    spawn_video_panel(&mut commands);
    spawn_controls_panel(&mut commands);
}

/// Esc on a sub-panel steps back to the "Opcje" hub; Esc on the hub closes it.
pub fn esc_back(state: &mut McUiState) {
    state.panel = match state.panel {
        Some(McPanel::Video) | Some(McPanel::Controls) => Some(McPanel::Options),
        _ => None,
    };
}

pub fn sync_mc_visibility(
    session: Res<GameSession>,
    menu: Res<MenuState>,
    mut state: ResMut<McUiState>,
    mut logos: Query<(&mut Node, &mut Visibility), With<LogoModal>>,
    mut panels: Query<
        (
            &mut Node,
            &mut Visibility,
            Option<&McOptionsPanel>,
            Option<&McVideoPanel>,
            Option<&McControlsPanel>,
        ),
        (
            Or<(
                With<McOptionsPanel>,
                With<McVideoPanel>,
                With<McControlsPanel>,
            )>,
            Without<LogoModal>,
        ),
    >,
) {
    // Safety: panels must never linger after their origin screen is gone.
    if state.from_pause && !(session.screen == AppScreen::Playing && menu.open) {
        if state.panel.is_some() {
            state.panel = None;
        }
    } else if !state.from_pause && session.screen != AppScreen::MainMenu {
        if state.panel.is_some() {
            state.panel = None;
        }
    }

    let logo_show = session.screen == AppScreen::Logo;
    for (mut node, mut visibility) in &mut logos {
        apply_show(&mut node, &mut visibility, logo_show);
    }

    let panels_allowed = matches!(session.screen, AppScreen::Playing | AppScreen::MainMenu);
    for (mut node, mut visibility, opt, vid, ctrl) in &mut panels {
        let show = panels_allowed
            && match state.panel {
                Some(McPanel::Options) => opt.is_some(),
                Some(McPanel::Video) => vid.is_some(),
                Some(McPanel::Controls) => ctrl.is_some(),
                None => false,
            };
        apply_show(&mut node, &mut visibility, show);
    }
}

fn apply_show(node: &mut Node, visibility: &mut Visibility, show: bool) {
    let display = if show {
        Display::Flex
    } else {
        Display::None
    };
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

// ── Navigation clicks (hub → video/controls/legacy settings) ────────────

#[allow(deprecated)]
pub fn mc_nav_actions(
    mouse: Res<ButtonInput<MouseButton>>,
    mut state: ResMut<McUiState>,
    mut menu: ResMut<MenuState>,
    settings: Res<RuntimeSettings>,
    mut ui_scale: ResMut<UiScale>,
    mut texts: Query<&mut Text>,
    btns: Query<(&Interaction, &McNav, &Children)>,
) {
    if !mouse.just_pressed(MouseButton::Left) {
        return;
    }
    for (interaction, nav, children) in &btns {
        if *interaction != Interaction::Pressed {
            continue;
        }
        match *nav {
            McNav::OpenOptions => {
                state.from_pause = menu.open;
                state.panel = Some(McPanel::Options);
            }
            McNav::OpenVideo => state.panel = Some(McPanel::Video),
            McNav::OpenControls => state.panel = Some(McPanel::Controls),
            McNav::Back => state.panel = Some(McPanel::Options),
            McNav::CloseAll => state.panel = None,
            McNav::OpenLegacy => {
                menu.draft_settings = Some(settings.0.clone());
                menu.options_open = true;
            }
            McNav::CycleGuiScale => {
                let next = if (ui_scale.0 - 1.0).abs() < 0.05 {
                    1.25
                } else if (ui_scale.0 - 1.25).abs() < 0.05 {
                    1.5
                } else if (ui_scale.0 - 1.5).abs() < 0.05 {
                    0.85
                } else {
                    1.0
                };
                ui_scale.0 = next;
                for child in children.iter() {
                    if let Ok(mut t) = texts.get_mut(child) {
                        t.0 = format!("Skala GUI: {next:.2}x");
                    }
                }
            }
            McNav::Nop => {}
        }
    }
}
