use crate::inventory_crafting::ItemStack;
use crate::world::{Block, ChunkData, VoxelWorld};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const SAVES_DIR: &str = "saves";

#[derive(Serialize, Deserialize)]
struct Delta {
    cx: i32,
    cz: i32,
    changed: Vec<(u32, u16)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedItemStack {
    pub id: String,
    pub count: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorldMetadata {
    pub id: String,
    pub name: String,
    pub seed: u64,
    pub creative: bool,
    pub day_time: f32,
    pub player_pos: [f32; 3],
    pub player_yaw: f32,
    pub player_pitch: f32,
    pub health: f32,
    pub hunger: f32,
    #[serde(default)]
    pub created_epoch: u64,
    #[serde(default)]
    pub xp_level: u32,
    #[serde(default)]
    pub xp_progress: f32,
    pub inventory: Vec<Option<SavedItemStack>>,
    #[serde(default)]
    pub equipment: Vec<Option<SavedItemStack>>,
    pub last_played_epoch: u64,
    /// Stan struktur świata (własność wiosek: wieśniacy / gracz-Pan).
    /// Klucz to `StructureInstance::id`; brak wpisu = właściciel domyślny.
    #[serde(default)]
    pub structures: std::collections::HashMap<String, crate::world::StructureOwnership>,
}

impl WorldMetadata {
    pub fn new(name: String, seed: u64, creative: bool) -> Self {
        let id = sanitize_world_id(&name);
        Self {
            id,
            name,
            seed,
            creative,
            day_time: 240.0,
            player_pos: [8.5, 70.0, 24.5],
            player_yaw: 0.0,
            player_pitch: 0.0,
            health: 20.0,
            hunger: 20.0,
            created_epoch: current_epoch(),
            xp_level: 0,
            xp_progress: 0.0,
            inventory: Vec::new(),
            equipment: Vec::new(),
            last_played_epoch: current_epoch(),
            structures: Default::default(),
        }
    }
}

pub fn current_epoch() -> u64 {
    system_time_epoch(SystemTime::now())
}

fn system_time_epoch(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn sanitize_world_id(name: &str) -> String {
    let base: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = base.trim_matches('_');
    let slug = if trimmed.is_empty() { "world" } else { trimmed };
    let mut candidate = slug.to_string();
    let mut suffix = 1u32;
    while world_dir(&candidate).exists() {
        candidate = format!("{slug}_{suffix}");
        suffix += 1;
    }
    candidate
}

pub fn world_dir(world_id: &str) -> PathBuf {
    PathBuf::from(SAVES_DIR).join(world_id)
}

pub fn chunk_delta_path(world_id: &str, cx: i32, cz: i32) -> PathBuf {
    world_dir(world_id)
        .join("chunks")
        .join(format!("c_{cx}_{cz}.bin"))
}

pub fn screenshot_to_rgb(image: image::DynamicImage) -> image::DynamicImage {
    image::DynamicImage::ImageRgb8(image.into_rgb8())
}

fn ensure_world_thumbnail(world_id: &str, seed: u64) -> Result<(), String> {
    let path = world_dir(world_id).join("thumbnail.png");
    if let Ok(existing) = image::open(&path) {
        if thumbnail_has_scene(&existing) {
            return Ok(());
        }
    }

    fs::create_dir_all(world_dir(world_id)).map_err(|err| err.to_string())?;
    let width = 480;
    let height = 270;
    let phase = (seed % 10_000) as f32 / 10_000.0 * std::f32::consts::TAU;
    let mut image = image::RgbaImage::new(width, height);
    for x in 0..width {
        let ridge = 145.0
            + ((x as f32 * 0.025 + phase).sin() * 18.0)
            + ((x as f32 * 0.009 + phase * 1.7).sin() * 24.0);
        for y in 0..height {
            let pixel = if (y as f32) < ridge {
                let blend = y as f32 / ridge;
                image::Rgba([
                    (88.0 + 80.0 * blend) as u8,
                    (156.0 + 60.0 * blend) as u8,
                    (196.0 + 45.0 * blend) as u8,
                    255,
                ])
            } else if (y as f32) < ridge + 18.0 {
                image::Rgba([92, 113, 83, 255])
            } else {
                image::Rgba([47, 91, 65, 255])
            };
            image.put_pixel(x, y, pixel);
        }
    }

    let sun_center = (width as i32 - 86, 62);
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let dx = x - sun_center.0;
            let dy = y - sun_center.1;
            if dx * dx + dy * dy <= 20 * 20 {
                image.put_pixel(x as u32, y as u32, image::Rgba([250, 220, 145, 255]));
            }
        }
    }
    image.save(path).map_err(|err| err.to_string())
}

pub fn thumbnail_has_scene(image: &image::DynamicImage) -> bool {
    let sample = image.thumbnail(32, 18).to_rgba8();
    let mut colors = std::collections::HashSet::new();
    let mut lit_pixels = 0;
    for pixel in sample.pixels() {
        let [red, green, blue, alpha] = pixel.0;
        if alpha < 128 {
            continue;
        }
        colors.insert((u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue));
        if red.max(green).max(blue) > 3 {
            lit_pixels += 1;
        }
    }

    colors.len() >= 8 && lit_pixels >= 10
}

pub fn list_worlds() -> Vec<WorldMetadata> {
    let mut worlds = Vec::new();
    let Ok(entries) = fs::read_dir(SAVES_DIR) else {
        return worlds;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let meta_path = path.join("world.json");
        if let Ok(raw) = fs::read_to_string(meta_path) {
            if let Ok(mut meta) = serde_json::from_str::<WorldMetadata>(&raw) {
                if meta.created_epoch == 0 {
                    meta.created_epoch = fs::metadata(path.join("world.json"))
                        .and_then(|metadata| metadata.created().or_else(|_| metadata.modified()))
                        .map(system_time_epoch)
                        .unwrap_or(0);
                }
                if let Err(err) = ensure_world_thumbnail(&meta.id, meta.seed) {
                    eprintln!("Could not create preview for world '{}': {err}", meta.name);
                }
                worlds.push(meta);
            }
        }
    }
    worlds.sort_by(|a, b| b.last_played_epoch.cmp(&a.last_played_epoch));
    worlds
}

pub fn save_world_meta(meta: &WorldMetadata) -> Result<(), String> {
    let dir = world_dir(&meta.id);
    fs::create_dir_all(dir.join("chunks")).map_err(|e| e.to_string())?;
    let json = serde_json::to_vec_pretty(meta).map_err(|e| e.to_string())?;
    fs::write(dir.join("world.json"), json).map_err(|e| e.to_string())?;
    if let Err(err) = ensure_world_thumbnail(&meta.id, meta.seed) {
        eprintln!("Could not create preview for world '{}': {err}", meta.name);
    }
    Ok(())
}

pub fn delete_world(world_id: &str) -> Result<(), String> {
    let dir = world_dir(world_id);
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn save_delta(
    path: impl AsRef<Path>,
    original: &ChunkData,
    edited: &ChunkData,
) -> Result<(), String> {
    let mut d = Delta {
        cx: edited.cx,
        cz: edited.cz,
        changed: Vec::new(),
    };
    for (i, (a, b)) in original.blocks.iter().zip(&edited.blocks).enumerate() {
        if a != b {
            d.changed.push((i as u32, b.0));
        }
    }
    if d.changed.is_empty() {
        if path.as_ref().exists() {
            let _ = fs::remove_file(path.as_ref());
        }
        return Ok(());
    }
    let bytes = bincode::serialize(&d).map_err(|e| e.to_string())?;
    if let Some(p) = path.as_ref().parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    fs::write(path, bytes).map_err(|e| e.to_string())
}

pub fn load_delta(path: impl AsRef<Path>, chunk: &mut ChunkData) -> Result<bool, String> {
    let bytes = match fs::read(path) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.to_string()),
    };
    let d: Delta = bincode::deserialize(&bytes).map_err(|e| e.to_string())?;
    if d.cx != chunk.cx || d.cz != chunk.cz {
        return Err("saved chunk coordinates do not match target".into());
    }
    for (i, b) in d.changed {
        if let Some(slot) = chunk.blocks.get_mut(i as usize) {
            *slot = Block(b);
        }
    }
    // Zapis pisał bloki z pominięciem set() — przelicz statystyki
    // zasłaniania (skipy meshera) i max_nonair_y.
    chunk.recount_opacity();
    Ok(true)
}

pub fn generate_or_load_chunk(
    world_id: Option<&str>,
    generator: &VoxelWorld,
    cx: i32,
    cz: i32,
) -> ChunkData {
    let mut chunk = generator.generate_chunk(cx, cz);
    if let Some(id) = world_id {
        let path = chunk_delta_path(id, cx, cz);
        match load_delta(&path, &mut chunk) {
            Ok(true) => crate::lighting::compute_chunk_light(&mut chunk),
            Ok(false) => {}
            Err(err) => eprintln!("Failed to load chunk delta ({cx}, {cz}): {err}"),
        }
    }
    chunk
}

pub fn save_chunk_delta(
    world_id: &str,
    world: &VoxelWorld,
    chunk: &ChunkData,
) -> Result<(), String> {
    let base = VoxelWorld::new(world.seed, world.custom_blocks.clone());
    let original = base.generate_chunk(chunk.cx, chunk.cz);
    let path = chunk_delta_path(world_id, chunk.cx, chunk.cz);
    save_delta(path, &original, chunk)
}

pub fn save_all_dirty_chunks(world_id: &str, world: &mut VoxelWorld) -> Result<(), String> {
    let coords: Vec<(i32, i32)> = world.dirty_chunks.iter().copied().collect();
    for (cx, cz) in coords {
        if let Some(chunk) = world.loaded.get(&(cx, cz)) {
            save_chunk_delta(world_id, world, chunk)?;
            world.dirty_chunks.remove(&(cx, cz));
        }
    }
    Ok(())
}

pub fn serialize_inventory(slots: &[Option<ItemStack>]) -> Vec<Option<SavedItemStack>> {
    slots
        .iter()
        .map(|slot| {
            slot.as_ref().map(|s| SavedItemStack {
                id: s.id.clone(),
                count: s.count,
            })
        })
        .collect()
}

pub fn deserialize_inventory(
    saved: &[Option<SavedItemStack>],
    target_len: usize,
) -> Vec<Option<ItemStack>> {
    let mut out = vec![None; target_len];
    for (i, slot) in saved.iter().enumerate().take(target_len) {
        out[i] = slot.as_ref().map(|s| ItemStack {
            id: s.id.clone(),
            count: s.count,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_screenshots_become_opaque_rgb_without_losing_scene_color() {
        let transparent =
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(32, 18, |x, y| {
                image::Rgba([(x * 7) as u8, (y * 13) as u8, 180, 0])
            }));

        assert!(!thumbnail_has_scene(&transparent));

        let screenshot = screenshot_to_rgb(transparent);
        assert_eq!(screenshot.color(), image::ColorType::Rgb8);
        assert_eq!(
            screenshot.to_rgb8().get_pixel(7, 9),
            &image::Rgb([49, 117, 180])
        );
        assert!(thumbnail_has_scene(&screenshot));
    }

    #[test]
    fn legacy_world_metadata_defaults_creation_time() {
        let mut value =
            serde_json::to_value(WorldMetadata::new("Legacy".to_string(), 42, false)).unwrap();
        value.as_object_mut().unwrap().remove("created_epoch");

        let restored: WorldMetadata = serde_json::from_value(value).unwrap();
        assert_eq!(restored.created_epoch, 0);
    }

    #[test]
    fn chunk_deltas_roundtrip_legacy_and_new_block_ids() {
        let original = ChunkData::new(0, 0);
        let mut edited = original.clone();
        let new_block = Block::from_item_id("deepslate").expect("deepslate is placeable");
        let flowing_water = Block::flowing_water(4, false);
        let falling_lava = Block::flowing_lava(3, true);
        edited.set(1, 4, 2, Block::OAK_PLANKS);
        edited.set(3, 4, 2, new_block);
        edited.set(5, 4, 2, flowing_water);
        edited.set(7, 4, 2, falling_lava);

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "pbc-block-delta-{}-{unique}.bin",
            std::process::id()
        ));
        save_delta(&path, &original, &edited).unwrap();

        let mut restored = original;
        assert!(load_delta(&path, &mut restored).unwrap());
        assert_eq!(restored.get(1, 4, 2), Block::OAK_PLANKS);
        assert_eq!(restored.get(3, 4, 2), new_block);
        assert_eq!(restored.get(5, 4, 2), flowing_water);
        assert_eq!(restored.get(7, 4, 2), falling_lava);
        let _ = std::fs::remove_file(path);
    }
}
