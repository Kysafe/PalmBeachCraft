//! Minecraft-faithful UI redesign (see `TODO/aaa.txt`).
//!
//! Flat gray buttons with black borders, the exact screen layouts from the
//! design file — main menu, "Menu gry" pause menu, "Opcje" hub,
//! "Ustawienia grafiki" and "Sterowanie" — plus the logo video splash that
//! plays after the loading screen and before the title screen.
//!
//! Buttons that map onto existing behaviour carry the game's own action
//! components (`PauseBtn`, `MainMenuBtn`, `OptionAction`), so the established
//! click handlers keep working unchanged.

use bevy::asset::LoadState;
use bevy::prelude::*;
use bevy::text::FontSource;
use bevy::ui::RelativeCursorPosition;
use bevy::ui_widgets::Button;
use bevy::window::PrimaryWindow;

use crate::settings::ShaderEffect;
use crate::ui_hud::{DynamicText, MainMenuBtn, OptionAction, OptionId, PauseBtn};
use crate::{AppScreen, GameSession, MenuState, RuntimeSettings};

// ── Style, 1:1 from TODO/aaa.txt ─────────────────────────────────────────
const BTN: Color = Color::srgb(0.435, 0.435, 0.435); // #6f6f6f
const BTN_HOVER: Color = Color::srgb(0.50, 0.51, 0.56); // #7f8190
const SLIDER_BG: Color = Color::srgb(0.12, 0.12, 0.12);
const SLIDER_HOVER: Color = Color::srgb(0.22, 0.22, 0.30);
const HALF: f32 = 252.0;
const FULL: f32 = 512.0;

const LOGO_FRAMES: usize = 264;
const LOGO_FPS: f32 = 24.0;

// ── Resources & components ───────────────────────────────────────────────

#[derive(Resource)]
pub struct McFont(pub Handle<Font>);

/// Full-screen logo video splash (after loading, before the title screen).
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
pub(crate) struct LogoSplashAudio;

/// Marks a full-screen settings panel and tells `sync_mc_visibility` which
/// `McPanel` it belongs to.
#[derive(Component)]
pub struct McPanelTag(pub McPanel);

/// Flat #6f6f6f button that recolors on hover.
#[derive(Component)]
pub struct McButton;

/// Ciemny "slider-look" przycisk — też podświetla się pod kursorem.
#[derive(Component)]
pub struct McSliderLook;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum McPanel {
    Options,
    Credits,
    Video,
    Controls,
    /// "Muzyka i dźwięki" — legacy "Audio & Sound Settings" section.
    Audio,
    /// "Paczki i świat" — legacy "Packs & World Settings" section.
    Packs,
    /// "Ustawienia shaderów" — legacy "Shader Settings" tab.
    Shaders,
    /// "Chmury" — legacy "Clouds" tab.
    Clouds,
    /// "Smugi słońca i księżyca" — legacy "Sun / Moon Shafts" tab.
    Shafts,
    /// "Woda" — legacy "Water" tab.
    Water,
}

#[derive(Resource, Default)]
pub struct McUiState {
    pub panel: Option<McPanel>,
    /// Hub opened from the in-game pause (true) or from the title screen.
    pub from_pause: bool,
}

#[derive(Resource, Default)]
pub struct GuiScaleMode {
    manual_scale: Option<f32>,
}

#[derive(Component, Clone, Copy)]
pub enum McNav {
    OpenOptions,
    OpenCredits,
    OpenVideo,
    OpenControls,
    /// "Muzyka i dźwięki…" → audio & soundtrack panel.
    OpenAudio,
    /// "Paczki zasobów…" → packs & world panel.
    OpenPacks,
    /// "Shadery…" → shader settings panel.
    OpenShaders,
    /// "Chmury…" → cloud settings panel.
    OpenClouds,
    /// "Smugi słońca…" → sun / moon shafts panel.
    OpenShafts,
    /// "Woda…" → water settings panel.
    OpenWater,
    /// "Gotowe": leave the hub, returning to pause or title.
    CloseAll,
    /// Sub-panel "Gotowe" → back to the "Opcje" hub.
    Back,
    /// Shader-effect sub-panel "Gotowe" → back to "Ustawienia grafiki".
    BackToVideo,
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
    mut query: Query<
        (&Interaction, &mut BackgroundColor, Has<McSliderLook>),
        Or<(With<McButton>, With<McSliderLook>)>,
    >,
) {
    for (interaction, mut bg, slider) in &mut query {
        let target = match (interaction, slider) {
            (Interaction::Hovered | Interaction::Pressed, true) => SLIDER_HOVER,
            (Interaction::Hovered | Interaction::Pressed, false) => BTN_HOVER,
            (Interaction::None, true) => SLIDER_BG,
            (Interaction::None, false) => BTN,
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

/// Plays `logowideo.mp4` (pre-extracted frames + ogg audio) after loading.
/// Any key/click skips to the title screen.
pub(crate) fn play_logo_splash(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    assets: Res<AssetServer>,
    mut splash: ResMut<LogoSplash>,
    mut session: ResMut<GameSession>,
    mut commands: Commands,
    mut images: Query<&mut ImageNode, With<LogoFrameImage>>,
    splash_audio: Query<Entity, With<LogoSplashAudio>>,
) {
    if session.screen != AppScreen::Logo {
        stop_logo_splash_audio(&mut commands, &splash_audio);
        return;
    }

    // Builds must show the video, not a black flash: hold until the first
    // frame is decoded (with a short timeout so a bad asset cannot soft-lock).
    splash.waited += time.delta_secs();
    if !matches!(assets.load_state(&splash.frames[0]), LoadState::Loaded) && splash.waited < 20.0 {
        return;
    }

    let skip = keys.just_pressed(KeyCode::Space)
        || keys.just_pressed(KeyCode::Enter)
        || keys.just_pressed(KeyCode::Escape)
        || mouse
            .as_ref()
            .is_some_and(|m| m.just_pressed(MouseButton::Left));
    if skip {
        session.screen = AppScreen::MainMenu;
        session.menu_page = crate::MainMenuPage::Title;
        stop_logo_splash_audio(&mut commands, &splash_audio);
        return;
    }

    if !splash.audio_started {
        splash.audio_started = true;
        commands.spawn((
            LogoSplashAudio,
            AudioPlayer::new(splash.audio.clone()),
            PlaybackSettings::ONCE,
        ));
    }

    splash.time += time.delta_secs().min(0.05);
    let idx = (splash.time * LOGO_FPS) as usize;
    if idx >= splash.frames.len() {
        session.screen = AppScreen::MainMenu;
        session.menu_page = crate::MainMenuPage::Title;
        stop_logo_splash_audio(&mut commands, &splash_audio);
        return;
    }
    if let Ok(mut node) = images.single_mut() {
        let handle = splash.frames[idx].clone();
        if node.image != handle {
            node.image = handle;
        }
    }
}

fn stop_logo_splash_audio(
    commands: &mut Commands,
    splash_audio: &Query<Entity, With<LogoSplashAudio>>,
) {
    for entity in splash_audio.iter() {
        commands.entity(entity).despawn();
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
        // Keep the text at its natural width: without this the flex container
        // shrinks the label node below the button width and the text wraps
        // left-aligned, which looks like the label "jumping" to the left.
        Node {
            flex_shrink: 0.0,
            ..default()
        },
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

fn mc_gui_scale_btn(parent: &mut ChildSpawnerCommands) {
    mc_btn(parent, "Skala GUI: Auto", McNav::CycleGuiScale);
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
            McSliderLook,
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
    if slider_look {
        ec.insert(McSliderLook);
    } else {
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
                font_size: FontSize::Px(16.0),
                ..default()
            },
            TextColor(Color::WHITE),
            // Natural width + centered overflow keeps long labels visually
            // centered instead of shrinking left (see `mc_label`).
            Node {
                flex_shrink: 0.0,
                ..default()
            },
            Pickable::IGNORE,
        ));
    });
}

#[derive(Component, Clone, Copy)]
pub(crate) enum ChunkDistanceSlider {
    Render,
    FullDetail,
}

#[derive(Component)]
pub(crate) struct ChunkSliderPart;

impl ChunkDistanceSlider {
    // Step 1 is Off on the detail slider; 2..=32 are actual radii.
    fn min(self) -> u8 {
        match self {
            Self::Render => 2,
            Self::FullDetail => 1,
        }
    }

    fn value_at(self, relative_x: f32) -> u8 {
        const THUMB_WIDTH: f32 = 0.04;
        let progress = ((relative_x + 0.5 - THUMB_WIDTH / 2.0) / (1.0 - THUMB_WIDTH))
            .clamp(0.0, 1.0);
        let min = f32::from(self.min());
        (min + progress * (32.0 - min)).round() as u8
    }

    fn value(self, settings: &crate::settings::GameSettings) -> u8 {
        match self {
            Self::Render => settings.render_distance.clamp(2, 32),
            Self::FullDetail => settings.terrain_detail_distance.clamp(1, 32),
        }
    }
}

fn chunk_distance_slider(parent: &mut ChildSpawnerCommands, kind: ChunkDistanceSlider) {
    parent
        .spawn((
            kind,
            RelativeCursorPosition::default(),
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
        .with_children(|children| {
            children.spawn((
                ChunkSliderPart,
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(4.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                BackgroundColor(BTN),
                Pickable::IGNORE,
            ));
            children.spawn((mc_label("…", 16.0), ChunkSliderPart));
        });
}

#[derive(Clone, Copy)]
pub(crate) struct ChunkSliderDrag {
    entity: Entity,
    kind: ChunkDistanceSlider,
    value: u8,
}

pub(crate) fn sync_chunk_distance_sliders(
    ui: Res<McUiState>,
    mut settings: ResMut<RuntimeSettings>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut drag: Local<Option<ChunkSliderDrag>>,
    sliders: Query<(Entity, &ChunkDistanceSlider, &RelativeCursorPosition, &Children)>,
    mut parts: Query<(&mut Node, Option<&mut Text>), With<ChunkSliderPart>>,
) {
    if ui.panel != Some(McPanel::Video) {
        *drag = None;
        return;
    }

    // Use Bevy's UI-relative mouse position directly. These controls should not
    // depend on widget picking/ValueChange events to begin or finish a drag.
    if mouse.just_pressed(MouseButton::Left) {
        *drag = sliders.iter().find_map(|(entity, &kind, cursor, _)| {
            let position = cursor.normalized.filter(|position| position.x.is_finite())?;
            cursor.cursor_over().then(|| ChunkSliderDrag {
                entity,
                kind,
                value: kind.value_at(position.x),
            })
        });
    }
    if let Some(active) = drag.as_mut() {
        if mouse.pressed(MouseButton::Left) {
            if let Ok((_, _, cursor, _)) = sliders.get(active.entity) {
                if let Some(position) = cursor.normalized.filter(|position| position.x.is_finite()) {
                    active.value = active.kind.value_at(position.x);
                }
            }
        }
    }
    // Apply and save once after release, rather than rebuilding terrain while
    // the user drags through intermediate values.
    if !mouse.pressed(MouseButton::Left) {
        if let Some(finished) = drag.take() {
            if finished.value != finished.kind.value(&settings.0) {
                match finished.kind {
                    ChunkDistanceSlider::Render => settings.0.render_distance = finished.value,
                    ChunkDistanceSlider::FullDetail => {
                        settings.0.terrain_detail_distance = if finished.value == 1 { 0 } else { finished.value };
                    }
                }
                if let Err(error) = settings.0.save("settings.json") {
                    bevy::log::warn!("Could not save chunk distances: {error}");
                }
            }
        }
    }

    for (entity, &kind, _, parts_ids) in &sliders {
        let value = drag
            .as_ref()
            .filter(|active| active.entity == entity)
            .map_or_else(|| kind.value(&settings.0), |active| active.value);
        let detail = if value == 1 { 0 } else { value };
        let label = match kind {
            ChunkDistanceSlider::Render => format!("Zasięg renderowania: {value}"),
            ChunkDistanceSlider::FullDetail if detail == 0 => "Pełny detal: cały zasięg".into(),
            ChunkDistanceSlider::FullDetail => format!("Pełny detal: {detail} chunków"),
        };
        let progress = f32::from(value - kind.min()) / f32::from(32 - kind.min());
        for child in parts_ids.iter() {
            if let Ok((mut node, text)) = parts.get_mut(child) {
                if let Some(mut text) = text {
                    if text.0 != label {
                        text.0.clone_from(&label);
                    }
                } else {
                    let left = Val::Percent(progress * 96.0);
                    if node.left != left {
                        node.left = left;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn chunk_sliders_map_center_and_clamp_drag_to_endpoints() {
    let render = ChunkDistanceSlider::Render;
    assert_eq!(render.value_at(-1.0), 2);
    assert_eq!(render.value_at(0.0), 17);
    assert_eq!(render.value_at(1.0), 32);
    let detail = ChunkDistanceSlider::FullDetail;
    assert_eq!(detail.value_at(-0.5), 1);
    assert_eq!(detail.value_at(0.5), 32);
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
        mc_btn(r, "PhotoMode", PauseBtn::PhotoMode);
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
                mc_wide(r, "Benchmark", MainMenuBtn::OpenBenchmark);
            });
            gap(col);
            col.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_wide(r, "Mody", MainMenuBtn::OpenMods);
            });
            gap(col);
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
            McPanelTag(McPanel::Options),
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
                mc_btn(r, "Muzyka i dźwięki…", McNav::OpenAudio);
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
                mc_btn(r, "Paczki zasobów…", McNav::OpenPacks);
                mc_btn(r, "Ułatwienia dostępu…", McNav::Nop);
            });
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Dane telemetryczne…", McNav::Nop);
                mc_btn(r, "Autorzy i atrybucje…", McNav::OpenCredits);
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

const AI_CONTRIBUTORS: [&str; 40] = [
    "Andrzej Claude",
    "Ania Copilot",
    "Bartek Gemini",
    "Basia ChatGPT",
    "Celina Llama",
    "Darek DeepSeek",
    "Ela Mistral",
    "Filip Qwen",
    "Gosia Grok",
    "Hubert Perplexity",
    "Iga Command",
    "Janek Phi",
    "Kaja Nova",
    "Kuba Codestral",
    "Lena Aya",
    "Marek Falcon",
    "Nina Granite",
    "Olek Jamba",
    "Pola Wizard",
    "Rafał StarCoder",
    "Sara Yi",
    "Tomek Replit",
    "Ula Firefly",
    "Witek Hunyuan",
    "Zosia Intern",
    "Arek Orca",
    "Beata Dolphin",
    "Cezary OpenChat",
    "Daria Solar",
    "Emil Zephyr",
    "Franek Pythia",
    "Grażyna Bloom",
    "Igor Stable",
    "Jula Kimi",
    "Kacper Granite",
    "Lila Reka",
    "Michał Smol",
    "Natalia DeepCoder",
    "Oskar Starling",
    "Patrycja Tulu",
];

pub fn spawn_credits_panel(commands: &mut Commands) {
    spawn_mc_settings_panel(commands, McPanel::Credits, "Autorzy i atrybucje", |root| {
        root.spawn((
            Text::new("PalmBeachCraft"),
            TextFont {
                font_size: FontSize::Px(17.0),
                ..default()
            },
            TextColor(Color::srgb(0.68, 0.72, 0.77)),
            Pickable::IGNORE,
        ));

        root.spawn(Node {
            width: Val::Px(FULL),
            column_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|founders| {
            for (name, role) in [("Kysafe", "CEO"), ("Deckoromer", "CO-FOUNDER")] {
                founders
                    .spawn((
                        Node {
                            width: Val::Percent(50.0),
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            row_gap: Val::Px(2.0),
                            padding: UiRect::axes(Val::Px(8.0), Val::Px(6.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.23, 0.25, 0.29, 0.48)),
                        BorderColor::all(Color::srgba(0.55, 0.58, 0.64, 0.42)),
                    ))
                    .with_children(|card| {
                        card.spawn((
                            Text::new(name),
                            TextFont {
                                font_size: FontSize::Px(22.0),
                                ..default()
                            },
                            TextColor(Color::srgb(0.91, 0.91, 0.89)),
                            Pickable::IGNORE,
                        ));
                        card.spawn((
                            Text::new(role),
                            TextFont {
                                font_size: FontSize::Px(14.0),
                                ..default()
                            },
                            TextColor(Color::srgb(0.67, 0.70, 0.75)),
                            Pickable::IGNORE,
                        ));
                    });
            }
        });

        root.spawn((
            Text::new("Pracownicy poniżej płacy minimalnej"),
            TextFont {
                font_size: FontSize::Px(15.0),
                ..default()
            },
            TextColor(Color::srgb(0.68, 0.72, 0.77)),
            Node {
                margin: UiRect::top(Val::Px(4.0)),
                ..default()
            },
            Pickable::IGNORE,
        ));

        root.spawn(Node {
            width: Val::Px(FULL),
            column_gap: Val::Px(6.0),
            padding: UiRect::all(Val::Px(8.0)),
            border: UiRect::all(Val::Px(1.0)),
            ..default()
        })
        .insert(BackgroundColor(Color::srgba(0.10, 0.11, 0.13, 0.42)))
        .insert(BorderColor::all(Color::srgba(0.55, 0.58, 0.64, 0.24)))
        .with_children(|grid| {
            for names in AI_CONTRIBUTORS.chunks(10) {
                grid.spawn(Node {
                    width: Val::Percent(25.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(2.0),
                    ..default()
                })
                .with_children(|column| {
                    for name in names {
                        column.spawn((
                            Text::new(*name),
                            TextFont {
                                font_size: FontSize::Px(15.0),
                                ..default()
                            },
                            TextColor(Color::srgb(0.72, 0.74, 0.77)),
                            Pickable::IGNORE,
                        ));
                    }
                });
            }
        });

        root.spawn(Node {
            column_gap: Val::Px(8.0),
            margin: UiRect::top(Val::Px(2.0)),
            ..default()
        })
        .with_children(|row| mc_wide(row, "Gotowe", McNav::Back));
    });
}

// ── "Ustawienia grafiki", layout 1:1 from TODO/aaa.txt ──────────────────

pub fn spawn_video_panel(commands: &mut Commands) {
    commands
        .spawn((
            McPanelTag(McPanel::Video),
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(8.0),
                padding: UiRect::top(Val::Px(16.0)),
                overflow: Overflow::scroll_y(),
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
        ))
        .with_children(|root| {
            root.spawn(mc_label("Ustawienia grafiki", 26.0));
            header(root, "Wyświetlanie");
            mc_setting_grid_row(
                root,
                &[
                    OptionId::DisplayMode,
                    OptionId::Resolution,
                    OptionId::FrameLimit,
                ],
            );
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_setting_btn(r, OptionId::Gamma, HALF, true, 0.5);
                mc_setting_btn(r, OptionId::GraphicsApi, HALF, false, 0.0);
                mc_gui_scale_btn(r);
            });
            header(root, "Jakość i wydajność");
            root.spawn(Node { column_gap: Val::Px(8.0), ..default() })
                .with_children(|row| {
                    chunk_distance_slider(row, ChunkDistanceSlider::Render);
                    chunk_distance_slider(row, ChunkDistanceSlider::FullDetail);
                });
            mc_setting_grid_row(
                root,
                &[
                    OptionId::RenderEngine,
                    OptionId::FsrVersion,
                    OptionId::Fsr,
                    OptionId::ShaderProfile,
                ],
            );
            mc_setting_grid_row(
                root,
                &[
                    OptionId::Shadows,
                    OptionId::Bloom,
                    OptionId::MotionBlur,
                ],
            );
            mc_setting_grid_row(
                root,
                &[
                    OptionId::PbrFormat,
                    OptionId::AmbientLight,
                    OptionId::CloudVoronoi,
                    OptionId::ChunkThreads,
                ],
            );
            mc_setting_grid_row(
                root,
                &[
                    OptionId::TerrainLighting,
                    OptionId::PostProcessPreset,
                    OptionId::ShadowBudget,
                ],
            );
            mc_setting_grid_row(root, &[OptionId::DeferChunkUpdates]);
            header(root, "Efekty zaawansowane");
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_btn(r, "Shadery…", McNav::OpenShaders);
                mc_btn(r, "Chmury…", McNav::OpenClouds);
                mc_btn(r, "Smugi…", McNav::OpenShafts);
                mc_btn(r, "Woda…", McNav::OpenWater);
            });
            root.spawn((
                DynamicText::OptionsRestartNotice,
                Text::new(""),
                TextFont {
                    font_size: FontSize::Px(15.0),
                    ..default()
                },
                TextColor(Color::srgb(1.0, 0.878, 0.47)),
                Pickable::IGNORE,
            ));
            root.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|r| {
                mc_wide(r, "Gotowe", McNav::Back);
            });
        });
}

// ── New settings panels migrated from the legacy options modal ──────────
// ("Audio & Sound", "Packs & World" and the Shaders / Clouds / Shafts / Water
// tabs of the old panel — see `OptionId` + `DynamicText::OptionValue`.)

/// Full-screen settings panel shell: dark overlay, centered column, title.
fn spawn_mc_settings_panel(
    commands: &mut Commands,
    panel: McPanel,
    title: &str,
    build: impl FnOnce(&mut ChildSpawnerCommands),
) {
    commands
        .spawn((
            McPanelTag(panel),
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
            root.spawn(mc_label(title, 26.0));
            build(root);
        });
}

/// Two setting buttons side by side (1:1 the old modal's two-column grid).
fn mc_row(parent: &mut ChildSpawnerCommands, left: OptionId, right: OptionId) {
    parent
        .spawn(Node {
            column_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|r| {
            mc_setting_btn(r, left, HALF, false, 0.0);
            mc_setting_btn(r, right, HALF, false, 0.0);
        });
}

fn mc_setting_grid_row(parent: &mut ChildSpawnerCommands, settings: &[OptionId]) {
    parent
        .spawn(Node {
            column_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|row| {
            for setting in settings {
                mc_setting_btn(row, *setting, HALF, false, 0.0);
            }
        });
}

fn mc_done(parent: &mut ChildSpawnerCommands, back: McNav) {
    gap(parent);
    parent
        .spawn(Node {
            column_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|r| {
            mc_wide(r, "Gotowe", back);
        });
}

// ── "Muzyka i dźwięki" — old "Audio & Sound Settings" section ────────────

pub fn spawn_audio_panel(commands: &mut Commands) {
    spawn_mc_settings_panel(commands, McPanel::Audio, "Muzyka i dźwięki", |root| {
        mc_row(root, OptionId::Sound, OptionId::MasterVolume);
        mc_row(root, OptionId::MusicEnabled, OptionId::MusicVolume);
        mc_row(root, OptionId::SfxVolume, OptionId::AmbientVolume);
        mc_row(root, OptionId::MusicAlbum, OptionId::NextTrack);
        mc_done(root, McNav::Back);
    });
}

// ── "Paczki i świat" — old "Packs & World Settings" section ──────────────

pub fn spawn_packs_panel(commands: &mut Commands) {
    spawn_mc_settings_panel(commands, McPanel::Packs, "Paczki i świat", |root| {
        mc_row(root, OptionId::ResourcePack, OptionId::ShaderPack);
        mc_row(root, OptionId::RenderDistance, OptionId::Fov);
        mc_row(root, OptionId::GameMode, OptionId::Language);
        mc_row(root, OptionId::DaySpeed, OptionId::Gamma);
        mc_done(root, McNav::Back);
    });
}

// ── "Ustawienia shaderów" — old "Shader Settings" tab ────────────────────

pub fn spawn_shaders_panel(commands: &mut Commands) {
    spawn_mc_settings_panel(commands, McPanel::Shaders, "Ustawienia shaderów", |root| {
        mc_row(root, OptionId::ShaderPack, OptionId::ShaderProfile);
        mc_row(root, OptionId::Shadows, OptionId::Bloom);
        mc_row(
            root,
            OptionId::ShaderEffect(ShaderEffect::Stars),
            OptionId::ShaderEffect(ShaderEffect::SkyLights),
        );
        mc_row(
            root,
            OptionId::ShaderEffect(ShaderEffect::Pbr),
            OptionId::ShaderEffect(ShaderEffect::NormalMaps),
        );
        mc_row(
            root,
            OptionId::ShaderEffect(ShaderEffect::AmbientOcclusion),
            OptionId::ShaderEffect(ShaderEffect::Environment),
        );
        mc_row(
            root,
            OptionId::ShaderEffect(ShaderEffect::Wind),
            OptionId::ShaderEffect(ShaderEffect::ColorGrade),
        );
        mc_row(
            root,
            OptionId::ShaderEffect(ShaderEffect::TorchGlow),
            OptionId::ShaderEffect(ShaderEffect::DistanceFog),
        );
        mc_row(
            root,
            OptionId::ShaderEffect(ShaderEffect::DepthOfField),
            OptionId::ShaderEffect(ShaderEffect::LensFlare),
        );
        mc_row(
            root,
            OptionId::ShaderEffect(ShaderEffect::Vignette),
            OptionId::ShaderEffect(ShaderEffect::TerrainVariation),
        );
        mc_done(root, McNav::BackToVideo);
    });
}

// ── "Chmury" — old "Clouds" tab ──────────────────────────────────────────

pub fn spawn_clouds_panel(commands: &mut Commands) {
    spawn_mc_settings_panel(commands, McPanel::Clouds, "Chmury", |root| {
        mc_row(
            root,
            OptionId::ShaderEffect(ShaderEffect::Clouds),
            OptionId::ShaderEffect(ShaderEffect::CloudHaze),
        );
        mc_row(root, OptionId::CloudVoronoi, OptionId::CloudPerlin);
        mc_row(root, OptionId::CloudDensity, OptionId::CloudThreshold);
        mc_done(root, McNav::BackToVideo);
    });
}

// ── "Smugi słońca i księżyca" — old "Sun / Moon Shafts" tab ──────────────

pub fn spawn_shafts_panel(commands: &mut Commands) {
    spawn_mc_settings_panel(
        commands,
        McPanel::Shafts,
        "Smugi słońca i księżyca",
        |root| {
            mc_row(
                root,
                OptionId::ShaderEffect(ShaderEffect::SunShafts),
                OptionId::ShaderEffect(ShaderEffect::VolumetricFog),
            );
            mc_row(root, OptionId::SunshaftsSamples, OptionId::SunshaftsBlur);
            mc_done(root, McNav::BackToVideo);
        },
    );
}

// ── "Woda" — old "Water" tab ─────────────────────────────────────────────

pub fn spawn_water_panel(commands: &mut Commands) {
    spawn_mc_settings_panel(commands, McPanel::Water, "Woda", |root| {
        mc_row(
            root,
            OptionId::ShaderEffect(ShaderEffect::WaterWaves),
            OptionId::ShaderEffect(ShaderEffect::WaterDisplacement),
        );
        mc_row(
            root,
            OptionId::ShaderEffect(ShaderEffect::WaterSsr),
            OptionId::ShaderEffect(ShaderEffect::Underwater),
        );
        mc_row(
            root,
            OptionId::ShaderEffect(ShaderEffect::WaterDepth),
            OptionId::ShaderEffect(ShaderEffect::Caustics),
        );
        mc_row(
            root,
            OptionId::CausticsThreshold,
            OptionId::CausticsBrightness,
        );
        root.spawn(Node {
            column_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|r| {
            mc_setting_btn(r, OptionId::CausticsSpeed, HALF, false, 0.0);
            r.spawn(Node {
                width: Val::Px(HALF),
                height: Val::Px(40.0),
                ..default()
            });
        });
        mc_done(root, McNav::BackToVideo);
    });
}

// ── "Sterowanie", layout 1:1 from TODO/aaa.txt ──────────────────────────

pub fn spawn_controls_panel(commands: &mut Commands) {
    commands
        .spawn((
            McPanelTag(McPanel::Controls),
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
    commands.init_resource::<GuiScaleMode>();
    spawn_options_panel(&mut commands);
    spawn_credits_panel(&mut commands);
    spawn_video_panel(&mut commands);
    spawn_controls_panel(&mut commands);
    spawn_audio_panel(&mut commands);
    spawn_packs_panel(&mut commands);
    spawn_shaders_panel(&mut commands);
    spawn_clouds_panel(&mut commands);
    spawn_shafts_panel(&mut commands);
    spawn_water_panel(&mut commands);

    // Standalone, click-through overlay: settings scroll containers cannot clip it.
    commands
        .spawn((
            crate::ui_hud::OptionTooltip,
            GlobalZIndex(20),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Px(440.0),
                padding: UiRect::all(Val::Px(8.0)),
                border: UiRect::all(Val::Px(1.5)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.05, 0.06, 0.10, 0.94)),
            BorderColor::all(Color::srgba(0.55, 0.60, 0.72, 0.9)),
            Visibility::Hidden,
            Pickable::IGNORE,
        ))
        .with_children(|tip| {
            tip.spawn((
                crate::ui_hud::OptionTooltipText,
                Text::new(""),
                TextFont {
                    font_size: FontSize::Px(15.0),
                    ..default()
                },
                TextColor(Color::srgb(0.92, 0.93, 0.98)),
                Pickable::IGNORE,
            ));
        });
}

pub fn update_auto_gui_scale(
    mode: Res<GuiScaleMode>,
    session: Res<GameSession>,
    mc_ui: Res<McUiState>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut ui_scale: ResMut<UiScale>,
) {
    if mode.manual_scale.is_some() {
        return;
    }

    let Ok(window) = windows.single() else {
        return;
    };
    let is_title_menu = session.screen == AppScreen::MainMenu
        && session.menu_page == crate::MainMenuPage::Title
        && mc_ui.panel.is_none();
    let max_scale = if is_title_menu { 1.0 } else { 3.0 };
    let next = auto_gui_scale_for(window.width(), window.height(), max_scale);
    if (ui_scale.0 - next).abs() > 0.01 {
        ui_scale.0 = next;
    }
}

fn auto_gui_scale_for(width: f32, height: f32, max_scale: f32) -> f32 {
    const SCALES: [f32; 11] = [0.75, 0.85, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0];
    let fit_scale = (width / 1060.0).min(height / 700.0);
    SCALES
        .into_iter()
        .filter(|scale| *scale <= fit_scale && *scale <= max_scale)
        .last()
        .unwrap_or(SCALES[0])
}

/// Esc on a sub-panel steps back one level; Esc on the hub closes it.
pub fn esc_back(state: &mut McUiState) {
    state.panel = match state.panel {
        Some(McPanel::Video)
        | Some(McPanel::Controls)
        | Some(McPanel::Audio)
        | Some(McPanel::Packs)
        | Some(McPanel::Credits) => Some(McPanel::Options),
        Some(McPanel::Shaders)
        | Some(McPanel::Clouds)
        | Some(McPanel::Shafts)
        | Some(McPanel::Water) => Some(McPanel::Video),
        _ => None,
    };
}

pub fn sync_mc_visibility(
    session: Res<GameSession>,
    menu: Res<MenuState>,
    mut state: ResMut<McUiState>,
    mut logos: Query<(&mut Node, &mut Visibility), With<LogoModal>>,
    mut panels: Query<(&mut Node, &mut Visibility, &McPanelTag), Without<LogoModal>>,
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
    for (mut node, mut visibility, tag) in &mut panels {
        let show = panels_allowed && state.panel == Some(tag.0);
        apply_show(&mut node, &mut visibility, show);
    }
}

fn apply_show(node: &mut Node, visibility: &mut Visibility, show: bool) {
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

// ── Navigation clicks (hub → settings sub-panels) ───────────────────────

#[allow(deprecated)]
pub fn mc_nav_actions(
    mouse: Res<ButtonInput<MouseButton>>,
    mut state: ResMut<McUiState>,
    menu: Res<MenuState>,
    mut gui_scale_mode: ResMut<GuiScaleMode>,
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
            McNav::OpenCredits => state.panel = Some(McPanel::Credits),
            McNav::OpenVideo => state.panel = Some(McPanel::Video),
            McNav::OpenControls => state.panel = Some(McPanel::Controls),
            McNav::OpenAudio => state.panel = Some(McPanel::Audio),
            McNav::OpenPacks => state.panel = Some(McPanel::Packs),
            McNav::OpenShaders => state.panel = Some(McPanel::Shaders),
            McNav::OpenClouds => state.panel = Some(McPanel::Clouds),
            McNav::OpenShafts => state.panel = Some(McPanel::Shafts),
            McNav::OpenWater => state.panel = Some(McPanel::Water),
            McNav::Back => state.panel = Some(McPanel::Options),
            McNav::BackToVideo => state.panel = Some(McPanel::Video),
            McNav::CloseAll => state.panel = None,
            McNav::CycleGuiScale => {
                const MANUAL_SCALES: [f32; 5] = [1.0, 1.25, 1.5, 1.75, 2.0];
                let next = match gui_scale_mode.manual_scale {
                    None => Some(MANUAL_SCALES[0]),
                    Some(current) => MANUAL_SCALES
                        .iter()
                        .position(|scale| (*scale - current).abs() < 0.05)
                        .and_then(|index| MANUAL_SCALES.get(index + 1).copied()),
                };
                gui_scale_mode.manual_scale = next;
                if let Some(scale) = next {
                    ui_scale.0 = scale;
                }
                let label = next.map_or_else(
                    || "Skala GUI: Auto".to_string(),
                    |scale| format!("Skala GUI: {scale:.2}x"),
                );
                for child in children.iter() {
                    if let Ok(mut t) = texts.get_mut(child) {
                        t.0 = label.clone();
                    }
                }
            }
            McNav::Nop => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_gui_scale_chooses_largest_fit_for_common_displays() {
        assert_eq!(auto_gui_scale_for(1280.0, 720.0, 3.0), 1.0);
        assert_eq!(auto_gui_scale_for(1920.0, 1080.0, 3.0), 1.5);
        assert_eq!(auto_gui_scale_for(3440.0, 1440.0, 3.0), 2.0);
        assert_eq!(auto_gui_scale_for(3440.0, 1440.0, 1.0), 1.0);
    }

    #[test]
    fn credits_panel_has_forty_fictional_ai_personas() {
        assert_eq!(AI_CONTRIBUTORS.len(), 40);
    }

    #[test]
    fn credits_panel_returns_to_options_with_escape() {
        let mut state = McUiState {
            panel: Some(McPanel::Credits),
            ..default()
        };

        esc_back(&mut state);

        assert_eq!(state.panel, Some(McPanel::Options));
    }
}
