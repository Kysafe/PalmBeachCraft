//! Item debug report tool.
//!
//! In a creative-mode world with seed `debug`, right-clicking any block while
//! holding a stone hoe opens a text dialog. Typing a description and pressing
//! Enter saves a UTF-8 report to `debug_reports/` naming the targeted
//! item/block plus the typed notes, so issues ("płotek jest krzywy") can be
//! filed and fixed.

use bevy::{
    input::{keyboard::Key, keyboard::KeyboardInput, ButtonState},
    log::info,
    prelude::*,
    window::{CursorOptions, PrimaryWindow},
};
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    inventory_crafting::display_name,
    settings::{GameSettings, UiLanguage},
    world::{Block, DEBUG_SHOWCASE_SEED, PLACEABLE_BLOCK_ITEMS},
    GameSession, RuntimeSettings,
};

/// Directory (relative to the game working directory) reports are written to.
pub const REPORT_DIR: &str = "debug_reports";
/// The hotbar item that acts as the debug tool.
pub const TOOL_ITEM_ID: &str = "stone_hoe";

const MAX_DESCRIPTION_LEN: usize = 600;

/// True when the current world is a creative `debug`-seed world.
pub fn is_debug_tool_world(settings: &GameSettings, session: &GameSession) -> bool {
    settings.creative
        && session
            .active_world
            .as_ref()
            .is_some_and(|world| world.seed == DEBUG_SHOWCASE_SEED)
}

/// True while the item-debug dialog is open (pauses gameplay input).
pub fn is_open(state: &ItemDebugState) -> bool {
    state.active.is_some()
}

/// One open report dialog: the targeted item plus the typed description.
pub struct ActiveReport {
    pub item_id: String,
    pub block_id: u16,
    pub block_pos: (i32, i32, i32),
    pub player_pos: (f32, f32, f32),
    pub description: String,
    pub saved: bool,
    pub note: Option<String>,
}

#[derive(Resource, Default)]
pub struct ItemDebugState {
    pub active: Option<ActiveReport>,
}

impl ItemDebugState {
    pub fn open(
        &mut self,
        item_id: String,
        block_id: u16,
        block_pos: (i32, i32, i32),
        player_pos: Vec3,
    ) {
        self.active = Some(ActiveReport {
            item_id,
            block_id,
            block_pos,
            player_pos: (player_pos.x, player_pos.y, player_pos.z),
            description: String::new(),
            saved: false,
            note: None,
        });
    }
}

#[derive(Component)]
pub struct ReportRoot;

#[derive(Component, Clone, Copy)]
pub enum ReportText {
    Detail,
    Input,
    Hint,
}

/// Best-effort item id for a block: the placeable item first, then its drop,
/// then a raw block id.
pub fn block_item_id(block: Block) -> String {
    if let Some(&(item, _)) = PLACEABLE_BLOCK_ITEMS.iter().find(|&&(_, b)| b == block) {
        return item.to_string();
    }
    if let Some(info) = block.generated_info() {
        if block.is_open_variant() {
            return format!("{}_open", info.item_id);
        }
        return info.item_id.to_string();
    }
    if let Some(drop) = block.drop_item() {
        return drop.to_string();
    }
    format!("block#{}", block.0)
}

fn tr(lang: UiLanguage, en: &'static str, pl: &'static str) -> &'static str {
    match lang {
        UiLanguage::En => en,
        UiLanguage::Pl => pl,
    }
}

/// Handles typing inside the report dialog: Enter saves, Escape cancels.
pub fn handle_report_input(
    mut state: ResMut<ItemDebugState>,
    mut keys: MessageReader<KeyboardInput>,
    settings: Res<RuntimeSettings>,
    session: Res<GameSession>,
    mut windows: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    if state.active.is_none() {
        return;
    }
    let lang = settings.0.ui_language();
    let mut close = false;
    for event in keys.read() {
        if event.state != ButtonState::Pressed {
            continue;
        }
        let Some(active) = state.active.as_mut() else {
            break;
        };
        match &event.logical_key {
            Key::Escape => {
                close = true;
                break;
            }
            Key::Enter => {
                if active.saved {
                    close = true;
                    break;
                }
                if active.description.trim().is_empty() {
                    active.note = Some(
                        tr(
                            lang,
                            "Type a description first (it is the point of the report).",
                            "Najpierw wpisz opis (to jest sedno raportu).",
                        )
                        .to_string(),
                    );
                } else {
                    match save_report(active, &settings.0, &session) {
                        Ok(path) => {
                            active.saved = true;
                            active.note = Some(path);
                            info!(
                                "Item debug report saved to {}",
                                active.note.as_deref().unwrap_or("")
                            );
                        }
                        Err(err) => {
                            active.note =
                                Some(format!("{} {err}", tr(lang, "Save error:", "Błąd zapisu:")));
                        }
                    }
                }
            }
            Key::Backspace => {
                if !active.saved {
                    active.description.pop();
                    active.note = None;
                }
            }
            _ => {
                if active.saved {
                    continue;
                }
                if let Some(text) = &event.text {
                    let mut added = false;
                    for ch in text.chars() {
                        if !ch.is_control() && active.description.len() < MAX_DESCRIPTION_LEN {
                            active.description.push(ch);
                            added = true;
                        }
                    }
                    if added {
                        active.note = None;
                    }
                }
            }
        }
    }
    if close {
        state.active = None;
        crate::ui_hud::sync_cursor(&mut windows, false);
    }
}

/// Spawns / refreshes / despawns the report dialog overlay.
pub fn sync_dialog_ui(
    mut commands: Commands,
    state: Res<ItemDebugState>,
    settings: Res<RuntimeSettings>,
    existing: Query<Entity, With<ReportRoot>>,
    mut texts: Query<(&ReportText, &mut Text)>,
) {
    let Some(active) = state.active.as_ref() else {
        for entity in &existing {
            commands.entity(entity).despawn();
        }
        return;
    };
    if existing.is_empty() {
        spawn_dialog(&mut commands, active, settings.0.ui_language());
        return;
    }
    for (kind, mut text) in &mut texts {
        let next = match kind {
            ReportText::Detail => format!(
                "{}  |  {}  |  @ {}, {}, {}",
                display_name(&active.item_id),
                active.item_id,
                active.block_pos.0,
                active.block_pos.1,
                active.block_pos.2,
            ),
            ReportText::Input => format!("> {}_", active.description),
            ReportText::Hint => active.note.clone().unwrap_or_else(|| {
                if active.saved {
                    tr(
                        settings.0.ui_language(),
                        "Enter / Esc = close",
                        "Enter / Esc = zamknij",
                    )
                    .to_string()
                } else {
                    tr(
                        settings.0.ui_language(),
                        "Enter = save report   |   Esc = cancel",
                        "Enter = zapisz raport   |   Esc = anuluj",
                    )
                    .to_string()
                }
            }),
        };
        if text.0 != next {
            text.0.clear();
            text.0.push_str(&next);
        }
    }
}

fn spawn_dialog(commands: &mut Commands, active: &ActiveReport, lang: UiLanguage) {
    let panel = Color::srgb(0.157, 0.165, 0.19);
    commands
        .spawn((
            ReportRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
        ))
        .with_children(|overlay| {
            overlay
                .spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        padding: UiRect::all(Val::Px(16.0)),
                        row_gap: Val::Px(10.0),
                        border: UiRect::all(Val::Px(3.0)),
                        width: Val::Px(580.0),
                        ..default()
                    },
                    BackgroundColor(panel),
                    BorderColor {
                        top: Color::srgb(0.35, 0.36, 0.42),
                        left: Color::srgb(0.35, 0.36, 0.42),
                        right: Color::srgb(0.09, 0.09, 0.11),
                        bottom: Color::srgb(0.09, 0.09, 0.11),
                    },
                ))
                .with_children(|col| {
                    col.spawn((
                        Text::new(tr(
                            lang,
                            "Item debug report",
                            "Raport debugowania przedmiotu",
                        )),
                        TextFont {
                            font_size: FontSize::Px(18.0),
                            ..default()
                        },
                        TextColor(Color::srgb(1.0, 0.85, 0.4)),
                    ));
                    col.spawn((
                        ReportText::Detail,
                        Text::new(String::new()),
                        TextFont {
                            font_size: FontSize::Px(14.0),
                            ..default()
                        },
                        TextColor(Color::srgb(0.75, 0.78, 0.85)),
                    ));
                    col.spawn((
                        ReportText::Input,
                        Text::new(format!("> {}_", active.description)),
                        TextFont {
                            font_size: FontSize::Px(16.0),
                            ..default()
                        },
                        TextColor(Color::WHITE),
                    ));
                    col.spawn((
                        ReportText::Hint,
                        Text::new(String::new()),
                        TextFont {
                            font_size: FontSize::Px(13.0),
                            ..default()
                        },
                        TextColor(Color::srgb(0.62, 0.66, 0.72)),
                    ));
                });
        });
}

/// Writes one UTF-8 report file; returns its display path.
fn save_report(
    active: &ActiveReport,
    settings: &GameSettings,
    session: &GameSession,
) -> Result<String, String> {
    let dir = PathBuf::from(REPORT_DIR);
    fs::create_dir_all(&dir).map_err(|e| format!("create {REPORT_DIR}/: {e}"))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let (date, clock, date_human) = format_utc(now);
    let item_slug: String = active
        .item_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let path = dir.join(format!("report_{date}_{clock}_{item_slug}.txt"));
    let world = session.active_world.as_ref();
    let body = format!(
        "PalmBeachCraft item debug report\n\
         =================================\n\
         date_utc: {date_human}\n\
         world: {}\n\
         seed: debug (0x{DEBUG_SHOWCASE_SEED:016X})\n\
         game_mode: creative\n\
         engine_mode: {:?}\n\
         raytracing: {}\n\
         fsr: {:?}\n\
         held_item: {TOOL_ITEM_ID}\n\
         item_id: {}\n\
         display_name: {}\n\
         block_id: {}\n\
         block_pos: {}, {}, {}\n\
         chunk: {}, {}\n\
         player_pos: {:.2}, {:.2}, {:.2}\n\
         \n\
         description:\n\
         {}\n",
        world.map(|w| w.name.as_str()).unwrap_or("<none>"),
        crate::render_engine::active_mode(),
        crate::render_engine::rt_active(),
        settings.fsr_mode_enum(),
        active.item_id,
        display_name(&active.item_id),
        active.block_id,
        active.block_pos.0,
        active.block_pos.1,
        active.block_pos.2,
        active.block_pos.0.div_euclid(crate::world::W as i32),
        active.block_pos.2.div_euclid(crate::world::D as i32),
        active.player_pos.0,
        active.player_pos.1,
        active.player_pos.2,
        active.description,
    );
    fs::write(&path, body).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

/// Splits a UNIX timestamp into (YYYYMMDD, HHMMSS, "YYYY-MM-DD HH:MM:SS UTC").
fn format_utc(unix_secs: u64) -> (String, String, String) {
    let days = (unix_secs / 86_400) as i64;
    let secs = unix_secs % 86_400;
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let (hh, mm, ss) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    (
        format!("{:04}{:02}{:02}", y, m, d),
        format!("{:02}{:02}{:02}", hh, mm, ss),
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
            y, m, d, hh, mm, ss
        ),
    )
}
