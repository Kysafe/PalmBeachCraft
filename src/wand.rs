//! Diamentowa motyka = WorldEdit `//wand` (tylko tryb Creative).
//!
//! LPM ustawia pozycję 1, PPM pozycję 2 na trafionym bloku; F1 zapisuje zaznaczenie
//! do `schematics/wand_<znacznik>.schem` (Sponge Schematic v2, gzip NBT — format
//! WorldEdit) oraz `schematics/wand_<znacznik>.json` (czytelny zrzut). Zaznaczenie
//! rysuje się jako jedna półprzezroczysta skrzynka (bounding box) z krawędziami i
//! jest widoczne wyłącznie z diamentową motyką w ręce w trybie Creative.

use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{world::Block, VoxelWorld};

/// Bezpiecznik: zbyt duży zaznaczenia nie trafią do pliku (8 mln bloków ≈ 32 MB schem).
const MAX_REGION_BLOCKS: i64 = 8_000_000;
/// Pola Short w schemacie ograniczają bok do 32767 bloków.
const MAX_SIDE: i32 = 32_767;
/// Sponge Schematic v2 — format `.schem` czytany przez WorldEdit.
const SCHEM_VERSION: i32 = 2;
/// DataVersion (era 1.21.4) — WorldEdit i tak konwertuje po nazwach w palecie.
const SCHEM_DATA_VERSION: i32 = 3953;
/// Jak długo toast po kliknięciu/F1 zostaje na ekranie.
const FLASH_SECS: f32 = 3.0;

#[derive(Resource, Default)]
pub struct WandState {
    pub pos1: Option<IVec3>,
    pub pos2: Option<IVec3>,
    /// Komunikat na ekranie: (tekst, pozostałe sekundy).
    pub flash: Option<(String, f32)>,
    /// Id świata, którego dotyczy zaznaczenie (czyszczone przy zmianie świata).
    pub last_world: Option<String>,
}

impl WandState {
    /// Znormalizowane narożniki (min, max) włącznie, albo nic przy niepełnym zaznaczeniu.
    pub fn region(&self) -> Option<(IVec3, IVec3)> {
        match (self.pos1, self.pos2) {
            (Some(a), Some(b)) => Some((a.min(b), a.max(b))),
            _ => None,
        }
    }

    pub fn flash(&mut self, msg: impl Into<String>) {
        self.flash = Some((msg.into(), FLASH_SECS));
    }
}

/// Niewidoczny (poza warunkami) półprzezroczysty blok-skrzynka zaznaczenia.
#[derive(Component)]
pub struct WandBox;

/// Toast z komunikatem narzędzia (dolny środek ekranu).
#[derive(Component)]
pub struct WandToast;

/// Czy gracz trzyma diamentową motykę w trybie Creative (wymagane do rysowania i F1).
pub fn wand_held(settings: &crate::RuntimeSettings, inv: &crate::InventoryState) -> bool {
    settings.0.creative
        && inv
            .inventory
            .selected_item()
            .and_then(|s| s.id.rsplit(':').next())
            == Some("diamond_hoe")
}

/// F1 = eksport, czyszczenie zaznaczenia przy zmianie świata, sterowanie toastem.
pub fn handle_wand_hotkeys(
    mut commands: Commands,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    settings: Res<crate::RuntimeSettings>,
    inv: Res<crate::InventoryState>,
    world_state: Res<crate::WorldState>,
    session: Res<crate::GameSession>,
    mut state: ResMut<WandState>,
    mut toast_q: Query<(&mut Text, &mut Visibility), With<WandToast>>,
) {
    // Zaznaczenie należy do jednego świata — po zmianie świata idzie w niepamięć.
    let world_id = session.active_world.as_ref().map(|w| w.id.clone());
    if state.last_world != world_id {
        state.last_world = world_id;
        state.pos1 = None;
        state.pos2 = None;
        state.flash = None;
    }

    if wand_held(&settings, &inv) && keys.just_pressed(KeyCode::F1) {
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        match export_selection(&state, &world_state.0, now_secs) {
            Ok((schem_path, json_path)) => {
                let schem_name = schem_path.file_name().unwrap_or_default().to_string_lossy();
                let json_name = json_path.file_name().unwrap_or_default().to_string_lossy();
                state.flash(format!("Zapisano: schematics/{schem_name} + {json_name}"));
            }
            Err(err) => state.flash(format!("Eksport nieudany: {err}")),
        }
    }

    if let Some((_, left)) = state.flash.as_mut() {
        *left -= time.delta_secs();
        if *left <= 0.0 {
            state.flash = None;
        }
    }

    let wanted = state.flash.as_ref().map(|(msg, _)| msg.clone());
    match (wanted, toast_q.single_mut()) {
        (Some(msg), Ok((mut text, mut vis))) => {
            if text.0 != msg {
                text.0 = msg;
            }
            *vis = Visibility::Visible;
        }
        (Some(msg), Err(_)) => {
            commands.spawn((
                WandToast,
                Text::new(msg),
                TextFont {
                    font_size: FontSize::Px(15.0),
                    ..default()
                },
                TextColor(Color::srgba(1.0, 1.0, 0.6, 0.95)),
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(50.0),
                    bottom: Val::Px(116.0),
                    padding: UiRect::all(Val::Px(6.0)),
                    ..default()
                },
                Visibility::Visible,
            ));
        }
        (None, Ok((_, mut vis))) => {
            if *vis != Visibility::Hidden {
                *vis = Visibility::Hidden;
            }
        }
        (None, Err(_)) => {}
    }
}

/// Synchronizuje skrzynkę zaznaczenia: geometria przy zmianie regionu, widoczność co klatkę.
#[allow(clippy::too_many_arguments)]
pub fn sync_wand_box(
    mut commands: Commands,
    state: Res<WandState>,
    settings: Res<crate::RuntimeSettings>,
    inv: Res<crate::InventoryState>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut box_q: Query<(Entity, &mut Visibility, &mut Transform), With<WandBox>>,
    mut built_region: Local<Option<(IVec3, IVec3)>>,
) {
    let visible = wand_held(&settings, &inv) && state.region().is_some();
    let Some((min, max)) = state.region() else {
        if let Ok((_, mut vis, _)) = box_q.single_mut() {
            if *vis != Visibility::Hidden {
                *vis = Visibility::Hidden;
            }
        }
        return;
    };

    if *built_region != Some((min, max)) {
        *built_region = Some((min, max));
        // +0.008: skrzynka lekko nadaje bloki, żeby nie walczyła głębokością z ich ścianami.
        let size = (max - min + IVec3::ONE).as_vec3() + Vec3::splat(0.008);
        let center = (min + max + IVec3::ONE).as_vec3() * 0.5;
        let mesh = meshes.add(Cuboid::new(size.x, size.y, size.z));
        let material = materials.add(StandardMaterial {
            base_color: Color::srgba(0.28, 0.72, 1.0, 0.12),
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            cull_mode: None,
            ..default()
        });
        let vis = if visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if let Ok((entity, mut box_vis, mut transform)) = box_q.single_mut() {
            commands
                .entity(entity)
                .insert((Mesh3d(mesh), MeshMaterial3d(material)));
            *box_vis = vis;
            transform.translation = center;
        } else {
            commands.spawn((
                WandBox,
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::from_translation(center),
                vis,
                NotShadowCaster,
                NotShadowReceiver,
            ));
        }
    } else if let Ok((_, mut vis, _)) = box_q.single_mut() {
        let want = if visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if *vis != want {
            *vis = want;
        }
    }
}

/// Krawędzie skrzynki zaznaczenia (cienkie linie gizmo, tylko z motyką w ręce).
pub fn draw_wand_box(
    mut gizmos: Gizmos,
    state: Res<WandState>,
    settings: Res<crate::RuntimeSettings>,
    inv: Res<crate::InventoryState>,
) {
    if !wand_held(&settings, &inv) {
        return;
    }
    let Some((min, max)) = state.region() else {
        return;
    };
    let lo = min.as_vec3() - Vec3::splat(0.004);
    let hi = (max + IVec3::ONE).as_vec3() + Vec3::splat(0.004);
    let corners = [
        Vec3::new(lo.x, lo.y, lo.z),
        Vec3::new(hi.x, lo.y, lo.z),
        Vec3::new(hi.x, hi.y, lo.z),
        Vec3::new(lo.x, hi.y, lo.z),
        Vec3::new(lo.x, lo.y, hi.z),
        Vec3::new(hi.x, lo.y, hi.z),
        Vec3::new(hi.x, hi.y, hi.z),
        Vec3::new(lo.x, hi.y, hi.z),
    ];
    let edges = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    for (a, b) in edges {
        gizmos.line(corners[a], corners[b], Color::srgba(0.45, 0.9, 1.0, 0.9));
    }
}

/// Dane zaznaczenia gotowe do serializacji (kolejność bloków: x najszybciej, potem z, potem y).
pub struct SelectionData {
    pub origin: IVec3,
    pub dims: IVec3,
    pub palette: Vec<String>,
    pub blocks: Vec<u16>,
}

/// Nazwa bloku w palecie schematu (stan bloku dla otwartych drzwi/klap).
fn schematic_name(block: Block) -> String {
    if matches!(block, Block::AIR) {
        return "minecraft:air".to_string();
    }
    if block.is_water() {
        return "minecraft:water".to_string();
    }
    if block.is_lava() {
        return "minecraft:lava".to_string();
    }
    let id = crate::item_debug::block_item_id(block);
    if let Some(base) = id.strip_suffix("_open") {
        return format!("minecraft:{base}[open=true]");
    }
    match id.as_str() {
        "snow" => "minecraft:snow_block".to_string(),
        "tall_grass" => "minecraft:short_grass".to_string(),
        "flower_red" => "minecraft:poppy".to_string(),
        "flower_yellow" => "minecraft:dandelion".to_string(),
        // Własne bloki spoza Javy — uczciwa przestrzeń nazw zamiast fałszywego `minecraft:`.
        "pebbles" | "small_rock" => format!("palmbeachcraft:{id}"),
        other => format!("minecraft:{other}"),
    }
}

fn collect_selection(world: &VoxelWorld, min: IVec3, max: IVec3) -> Result<SelectionData, String> {
    let dims = max - min + IVec3::ONE;
    if dims.x <= 0 || dims.y <= 0 || dims.z <= 0 {
        return Err("pusty obszar".to_string());
    }
    if dims.x > MAX_SIDE || dims.y > MAX_SIDE || dims.z > MAX_SIDE {
        return Err("zbyt długi bok obszaru (max 32767)".to_string());
    }
    let count = dims.x as i64 * dims.y as i64 * dims.z as i64;
    if count > MAX_REGION_BLOCKS {
        return Err(format!(
            "za duży obszar ({count} bloków, max {MAX_REGION_BLOCKS})"
        ));
    }
    let mut palette: Vec<String> = Vec::new();
    let mut lookup: HashMap<String, u16> = HashMap::new();
    let mut blocks = Vec::with_capacity(count as usize);
    for y in 0..dims.y {
        for z in 0..dims.z {
            for x in 0..dims.x {
                let block = world.block_at_world(min.x + x, min.y + y, min.z + z);
                let name = schematic_name(block);
                let idx = *lookup.entry(name.clone()).or_insert_with(|| {
                    palette.push(name);
                    (palette.len() - 1) as u16
                });
                blocks.push(idx);
            }
        }
    }
    Ok(SelectionData {
        origin: min,
        dims,
        palette,
        blocks,
    })
}

// --- Minimalny writer NBT (root = Compound z pustą nazwą) ---

enum Nbt {
    Short(i16),
    Int(i32),
    Long(i64),
    ByteArray(Vec<u8>),
    Str(String),
    Compound(Vec<(String, Nbt)>),
    IntArray(Vec<i32>),
}

impl Nbt {
    fn tag_id(&self) -> u8 {
        match self {
            Nbt::Short(_) => 2,
            Nbt::Int(_) => 3,
            Nbt::Long(_) => 4,
            Nbt::ByteArray(_) => 7,
            Nbt::Str(_) => 8,
            Nbt::Compound(_) => 10,
            Nbt::IntArray(_) => 11,
        }
    }

    fn write_payload(&self, out: &mut Vec<u8>) {
        match self {
            Nbt::Short(v) => out.extend_from_slice(&v.to_be_bytes()),
            Nbt::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
            Nbt::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
            Nbt::ByteArray(v) => {
                out.extend_from_slice(&(v.len() as i32).to_be_bytes());
                out.extend_from_slice(v);
            }
            Nbt::Str(v) => {
                out.extend_from_slice(&(v.len() as u16).to_be_bytes());
                out.extend_from_slice(v.as_bytes());
            }
            Nbt::IntArray(v) => {
                out.extend_from_slice(&(v.len() as i32).to_be_bytes());
                for item in v {
                    out.extend_from_slice(&item.to_be_bytes());
                }
            }
            Nbt::Compound(entries) => {
                for (name, value) in entries {
                    out.push(value.tag_id());
                    out.extend_from_slice(&(name.len() as u16).to_be_bytes());
                    out.extend_from_slice(name.as_bytes());
                    value.write_payload(out);
                }
                out.push(0);
            }
        }
    }
}

fn write_nbt_root(root: &Nbt) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(root.tag_id());
    out.extend_from_slice(&0u16.to_be_bytes()); // pusta nazwa roota
    root.write_payload(&mut out);
    out
}

/// VarInt protokołu Minecraft (LEB128) — strumień `BlockData` w schem v2.
fn write_varint(out: &mut Vec<u8>, mut value: u32) {
    loop {
        let byte = (value & 0x7F) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// Surowy NBT schematu (przed gzip).
fn build_schematic_nbt(name: &str, data: &SelectionData, date_ms: i64) -> Vec<u8> {
    let mut block_data = Vec::with_capacity(data.blocks.len());
    for &idx in &data.blocks {
        write_varint(&mut block_data, idx as u32);
    }
    let palette = Nbt::Compound(
        data.palette
            .iter()
            .enumerate()
            .map(|(i, entry)| (entry.clone(), Nbt::Int(i as i32)))
            .collect(),
    );
    let root = Nbt::Compound(vec![
        ("Version".to_string(), Nbt::Int(SCHEM_VERSION)),
        ("DataVersion".to_string(), Nbt::Int(SCHEM_DATA_VERSION)),
        ("Width".to_string(), Nbt::Short(data.dims.x as i16)),
        ("Height".to_string(), Nbt::Short(data.dims.y as i16)),
        ("Length".to_string(), Nbt::Short(data.dims.z as i16)),
        (
            "PaletteMax".to_string(),
            Nbt::Int(data.palette.len() as i32),
        ),
        ("Palette".to_string(), palette),
        ("BlockData".to_string(), Nbt::ByteArray(block_data)),
        (
            "Offset".to_string(),
            Nbt::IntArray(vec![data.origin.x, data.origin.y, data.origin.z]),
        ),
        (
            "Metadata".to_string(),
            Nbt::Compound(vec![
                ("Name".to_string(), Nbt::Str(name.to_string())),
                ("Author".to_string(), Nbt::Str("PalmBeachCraft".to_string())),
                ("Date".to_string(), Nbt::Long(date_ms)),
            ]),
        ),
    ]);
    write_nbt_root(&root)
}

fn gzip_bytes(data: &[u8]) -> std::io::Result<Vec<u8>> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data)?;
    encoder.finish()
}

/// Czytelny zrzut JSON tego samego zaznaczenia.
fn build_json(name: &str, data: &SelectionData) -> serde_json::Value {
    serde_json::json!({
        "format": "PalmBeachCraftSelection/1",
        "name": name,
        "origin": [data.origin.x, data.origin.y, data.origin.z],
        "dimensions": [data.dims.x, data.dims.y, data.dims.z],
        "palette": data.palette,
        "blocks": data.blocks,
    })
}

/// Znacznik czasu `RRRRMMDD_GGMMSS` (UTC) do nazw plików.
fn stamp(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let secs_of_day = unix_secs % 86_400;
    // Howard Hinnant: civil_from_days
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
    let (hh, mm, ss) = (
        secs_of_day / 3600,
        (secs_of_day / 60) % 60,
        secs_of_day % 60,
    );
    format!("{y:04}{m:02}{d:02}_{hh:02}{mm:02}{ss:02}")
}

/// Zapisuje zaznaczenie jako `.schem` (gzip NBT) i `.json`. Zwraca ścieżki obu plików.
fn export_selection(
    state: &WandState,
    world: &VoxelWorld,
    now_secs: u64,
) -> Result<(PathBuf, PathBuf), String> {
    let Some((min, max)) = state.region() else {
        return Err("zaznacz oba narożniki (LPM = poz. 1, PPM = poz. 2)".to_string());
    };
    let data = collect_selection(world, min, max)?;
    let date_ms = (now_secs as i64).saturating_mul(1000);
    let name = format!("wand_{}", stamp(now_secs));
    let dir = Path::new("schematics");
    std::fs::create_dir_all(dir).map_err(|e| format!("folder schematics/: {e}"))?;
    let schem_path = dir.join(format!("{name}.schem"));
    let json_path = dir.join(format!("{name}.json"));

    let nbt = build_schematic_nbt(&name, &data, date_ms);
    let gz = gzip_bytes(&nbt).map_err(|e| format!("{name}.schem: {e}"))?;
    std::fs::write(&schem_path, gz).map_err(|e| format!("{name}.schem: {e}"))?;

    let json = serde_json::to_string_pretty(&build_json(&name, &data))
        .map_err(|e| format!("{name}.json: {e}"))?;
    std::fs::write(&json_path, json).map_err(|e| format!("{name}.json: {e}"))?;

    Ok((schem_path, json_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_2x2x2() -> SelectionData {
        SelectionData {
            origin: IVec3::new(4, 5, 6),
            dims: IVec3::new(2, 2, 2),
            palette: vec!["minecraft:stone".to_string(), "minecraft:dirt".to_string()],
            blocks: vec![0, 1, 0, 1, 1, 0, 1, 0],
        }
    }

    #[test]
    fn varint_matches_minecraft_encoding() {
        let mut out = Vec::new();
        write_varint(&mut out, 0);
        write_varint(&mut out, 127);
        write_varint(&mut out, 128);
        write_varint(&mut out, 300);
        assert_eq!(out, vec![0x00, 0x7F, 0x80, 0x01, 0xAC, 0x02]);
    }

    #[test]
    fn nbt_root_layout() {
        // Root compound {"a": Int(1)}: tag 10, pusta nazwa, wpis (int 1), tag końca.
        let root = Nbt::Compound(vec![("a".to_string(), Nbt::Int(1))]);
        assert_eq!(
            write_nbt_root(&root),
            vec![10, 0, 0, 3, 0, 1, b'a', 0, 0, 0, 1, 0]
        );
    }

    #[test]
    fn schematic_bytes_hold_palette_and_block_data() {
        let raw = build_schematic_nbt("wand_test", &data_2x2x2(), 1_700_000_000_000);
        // Paleta trafia do NBT jako klucze.
        assert!(raw
            .windows("minecraft:stone".len())
            .any(|w| w == b"minecraft:stone"));
        assert!(raw
            .windows("minecraft:dirt".len())
            .any(|w| w == b"minecraft:dirt"));
        // BlockData = VarInt indeksów 0,1,0,1,1,0,1,0 (każdy < 128 → jeden bajt).
        assert!(raw.windows(8).any(|w| w == [0u8, 1, 0, 1, 1, 0, 1, 0]));
        // Width = Short(2) tuż po nazwie pola.
        let width_at = raw
            .windows(5)
            .position(|w| w == b"Width")
            .expect("pole Width");
        assert_eq!(&raw[width_at + 5..width_at + 7], &[0, 2]);
        // Offset = IntArray [4, 5, 6].
        assert!(raw.windows(12).any(|w| {
            w == [
                4, 0, 0, 0, // 4
                5, 0, 0, 0, // 5
                6, 0, 0, 0, // 6
            ]
        }));
        // Eksport to gzip.
        let gz = gzip_bytes(&raw).expect("gzip");
        assert_eq!(&gz[..2], &[0x1f, 0x8b]);
    }

    #[test]
    fn region_normalizes_min_max() {
        let mut state = WandState::default();
        state.pos1 = Some(IVec3::new(5, 4, -2));
        state.pos2 = Some(IVec3::new(1, 7, 3));
        assert_eq!(
            state.region(),
            Some((IVec3::new(1, 4, -2), IVec3::new(5, 7, 3)))
        );
        state.pos2 = None;
        assert_eq!(state.region(), None);
    }

    #[test]
    fn json_export_shape() {
        let value = build_json("wand_test", &data_2x2x2());
        let text = serde_json::to_string(&value).unwrap();
        assert!(text.contains("\"PalmBeachCraftSelection/1\""));
        assert_eq!(value["dimensions"], serde_json::json!([2, 2, 2]));
        assert_eq!(value["origin"], serde_json::json!([4, 5, 6]));
        assert_eq!(value["palette"].as_array().unwrap().len(), 2);
        assert_eq!(value["blocks"].as_array().unwrap().len(), 8);
    }

    #[test]
    fn schematic_names_map_vanilla_and_custom() {
        assert_eq!(schematic_name(Block::AIR), "minecraft:air");
        assert_eq!(schematic_name(Block::GRASS), "minecraft:grass_block");
        assert_eq!(schematic_name(Block::SNOW), "minecraft:snow_block");
        assert_eq!(schematic_name(Block::TALL_GRASS), "minecraft:short_grass");
        assert_eq!(schematic_name(Block::FLOWER_RED), "minecraft:poppy");
        assert_eq!(schematic_name(Block::PEBBLES), "palmbeachcraft:pebbles");
    }

    #[test]
    fn stamp_formats_utc() {
        // 2026-12-01 00:00:00 UTC = 1796083200.
        assert_eq!(stamp(1_796_083_200), "20261201_000000");
    }
}
