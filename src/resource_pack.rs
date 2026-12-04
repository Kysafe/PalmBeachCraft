use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::log::info;
use bevy::prelude::{Assets, Handle, Image, Resource};
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use image::{DynamicImage, ImageReader, RgbaImage};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
};
use zip::ZipArchive;

use crate::world::{BlockTextureLayout, GENERATED_BLOCK_TEXTURE_PATHS, LEGACY_TEXTURE_COUNT};

/// Fixed square atlas for legacy slots, Java 26.3 model textures, fluid flow tiles,
/// and animated frames while keeping the three GPU atlases compact.
pub const ATLAS_COLS: u32 = 44;
const BLOCK_ATLAS_TILE_SIZE: u32 = 64;

// Compiled into the application so every catalog item has an offline icon fallback.
const BUNDLED_CREATIVE_ICONS: &[u8] = include_bytes!("../assets/creative_item_icons.zip");

#[derive(Deserialize)]
struct Meta {
    pack: Option<PackMeta>,
}

#[derive(Deserialize)]
struct PackMeta {
    description: Option<serde_json::Value>,
    min_format: Option<serde_json::Value>,
    max_format: Option<serde_json::Value>,
    pack_format: Option<u32>,
}

pub struct BlockAtlas {
    pub image: Image,
    pub normal_height_image: Image,
    pub orm_image: Image,
    pub specular_image: Image,
    pub animation_image: Image,
    pub tile_size: u32,
    pub texture_layout: BlockTextureLayout,
}

impl BlockAtlas {
    /// Compress the four sampled colour/material atlases to BC7 when the active GPU supports it.
    /// Animation metadata remains uncompressed because shaders read its channels as exact bytes.
    pub fn compress_bc7(&mut self, supported: bool) {
        if !supported {
            return;
        }

        let compressed = compress_image_bc7(&mut self.image, true)
            + compress_image_bc7(&mut self.normal_height_image, false)
            + compress_image_bc7(&mut self.orm_image, false)
            + compress_image_bc7(&mut self.specular_image, false);
        info!("Compressed {compressed}/4 resource-pack atlases to BC7");
    }
}

fn compress_image_bc7(image: &mut Image, srgb: bool) -> usize {
    let Some(data) = image.data.as_ref() else {
        return 0;
    };
    let mut width = image.texture_descriptor.size.width;
    let mut height = image.texture_descriptor.size.height;
    let settings = texture_compressor::Settings::new(
        texture_compressor::Format::Bc7,
        texture_compressor::Effort::Fast,
    );
    let mut blocks = Vec::new();
    let mut offset = 0;
    for _ in 0..image.texture_descriptor.mip_level_count {
        let len = width as usize * height as usize * 4;
        let Some(pixels) = data.get(offset..offset + len) else {
            return 0;
        };
        let Ok(view) =
            texture_compressor::ImageView::rgba8(pixels, width, height, width as usize * 4)
        else {
            return 0;
        };
        let Ok(mip_blocks) = texture_compressor::encode_parallel(view, &settings) else {
            return 0;
        };
        blocks.extend(mip_blocks);
        offset += len;
        width = (width / 2).max(1);
        height = (height / 2).max(1);
    }
    image.data = Some(blocks);
    image.texture_descriptor.format = if srgb {
        TextureFormat::Bc7RgbaUnormSrgb
    } else {
        TextureFormat::Bc7RgbaUnorm
    };
    1
}

fn add_material_atlas_mips(image: &mut Image, mut tile_size: u32) {
    let mut width = image.texture_descriptor.size.width as usize;
    let mut height = image.texture_descriptor.size.height as usize;
    let data = image.data.as_mut().expect("material atlas has RGBA8 pixels");
    let mut offset = 0;
    // Each 2x2 filter stays inside one tile. End at 4x4 to also keep one
    // complete BC7 block per tile at the smallest level.
    while tile_size > 4 {
        let stride = width * 4;
        let end = offset + stride * height;
        let mut next = Vec::with_capacity(width * height);
        for rows in data[offset..end].chunks_exact(stride * 2) {
            let (top, bottom) = rows.split_at(stride);
            for (top, bottom) in top.chunks_exact(8).zip(bottom.chunks_exact(8)) {
                for c in 0..4 {
                    let sum = u16::from(top[c]) + u16::from(top[c + 4])
                        + u16::from(bottom[c]) + u16::from(bottom[c + 4]);
                    next.push(((sum + 2) / 4) as u8);
                }
            }
        }
        data.extend(next);
        offset = end;
        width /= 2;
        height /= 2;
        tile_size /= 2;
        image.texture_descriptor.mip_level_count += 1;
    }
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        mipmap_filter: ImageFilterMode::Linear,
        ..ResourcePack::nearest_sampler()
    });
}

#[derive(Clone)]
struct LoadedTexture {
    image: RgbaImage,
    animation: Option<LoadedAnimation>,
}

#[derive(Clone)]
struct LoadedAnimationFrame {
    image: RgbaImage,
    frame_time_ticks: u32,
}

#[derive(Clone)]
struct LoadedAnimation {
    frames: Vec<LoadedAnimationFrame>,
    interpolate: bool,
}

struct PendingAnimation {
    base_slot: usize,
    frames: Vec<LoadedAnimationFrame>,
    interpolate: bool,
    texture_path: String,
}

fn encoded_animation_frame_ticks(ticks: u32) -> u16 {
    ticks.clamp(1, u16::MAX as u32) as u16
}

fn animation_timing_summary(ticks: impl Iterator<Item = u16>) -> [u8; 4] {
    let mut ticks = ticks;
    let first = ticks.next().unwrap_or(1);
    let mut total = u32::from(first);
    let mut uniform = true;
    for duration in ticks {
        total += u32::from(duration);
        uniform &= duration == first;
    }
    // At most 255 frames of 65535 ticks; the result fits in RGB's 24 bits.
    let [r, g, b, _] = total.to_le_bytes();
    [r, g, b, u8::from(uniform)]
}

#[derive(Resource, Default)]
pub struct ItemIconAssets {
    pub icons: HashMap<String, Handle<Image>>,
}

#[derive(Resource, Default, Clone)]
pub struct HudSpriteAssets {
    pub heart_empty: Handle<Image>,
    pub heart_full: Handle<Image>,
    pub heart_half: Handle<Image>,
    pub food_empty: Handle<Image>,
    pub food_full: Handle<Image>,
    pub food_half: Handle<Image>,
    pub xp_bg: Handle<Image>,
    pub xp_fill: Handle<Image>,
}

#[derive(Resource, Default, Clone)]
pub struct BlockCrackAssets {
    pub stages: Vec<Handle<Image>>,
}

#[derive(Resource, Default)]
pub struct ResourcePack {
    pub root: Option<PathBuf>,
    pub available_packs: Vec<String>,
    pub selected_name: Option<String>,
    pub warnings: Vec<String>,
    pub description: String,
}

impl ResourcePack {
    pub fn discover_packs(base: &Path) -> Vec<String> {
        let mut packs = Vec::new();
        if let Ok(entries) = fs::read_dir(base) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                let valid = if path.is_dir() {
                    path.join("pack.mcmeta").is_file()
                } else if path.extension().and_then(|e| e.to_str()) == Some("zip") {
                    Self::zip_read(&path, "pack.mcmeta").is_some()
                } else {
                    false
                };
                if valid {
                    packs.push(name);
                }
            }
        }
        packs.sort();
        packs
    }

    pub fn load_selected(base: &Path, selected: Option<&str>) -> Self {
        let mut r = Self {
            available_packs: Self::discover_packs(base),
            selected_name: selected.map(ToOwned::to_owned),
            ..Self::default()
        };
        if selected == Some("Built-in") {
            r.selected_name = Some("Built-in".to_string());
            return r;
        }
        let effective_name = selected
            .filter(|name| base.join(name).exists())
            .or_else(|| r.available_packs.first().map(String::as_str));
        let Some(name) = effective_name else { return r };
        r.selected_name = Some(name.to_string());
        let path = base.join(name);
        if !path.exists() {
            r.warnings.push(format!(
                "selected pack {} not found; using fallback textures",
                path.display()
            ));
            return r;
        }
        r.root = Some(path.clone());
        let meta = if path.is_dir() {
            fs::read_to_string(path.join("pack.mcmeta")).ok()
        } else {
            Self::zip_read(&path, "pack.mcmeta")
        };
        match meta.and_then(|s| serde_json::from_str::<Meta>(&s).ok()) {
            Some(m) => {
                if let Some(p) = m.pack {
                    r.description = p.description.map(|v| v.to_string()).unwrap_or_default();
                    match (&p.min_format, &p.max_format) {
                        (Some(min), Some(max)) => {
                            if let (Some(lo), Some(hi)) =
                                (format_pair(min, false), format_pair(max, true))
                            {
                                if lo > (97, 1) || hi < (97, 1) {
                                    r.warnings.push(format!(
                                        "pack format range {:?}..{:?} does not include Java 26.3 (97.1)",
                                        lo, hi
                                    ));
                                }
                            }
                        }
                        _ => r.warnings.push(
                            "pack.mcmeta should declare both min_format and max_format for Java 26.3"
                                .into(),
                        ),
                    }
                    let _ = p.pack_format;
                }
            }
            None => r.warnings.push("pack.mcmeta missing or malformed".into()),
        }
        r
    }

    fn zip_read(path: &Path, name: &str) -> Option<String> {
        let f = fs::File::open(path).ok()?;
        let mut z = ZipArchive::new(f).ok()?;
        let mut f = z.by_name(name).ok()?;
        let mut s = String::new();
        f.read_to_string(&mut s).ok()?;
        Some(s)
    }

    pub fn texture(&self, logical: &str) -> Result<DynamicImage, String> {
        let candidates = texture_resource_paths(logical);
        let mut failures = Vec::new();
        if let Some(root) = &self.root {
            for rel in candidates {
                let decoded = if root.is_dir() {
                    let p = root.join(&rel);
                    if p.is_file() {
                        Some(
                            ImageReader::open(p)
                                .map_err(|e| e.to_string())
                                .and_then(|r| r.decode().map_err(|e| e.to_string())),
                        )
                    } else {
                        None
                    }
                } else if root.is_file() {
                    Self::zip_bytes(root, &rel)
                        .map(|bytes| image::load_from_memory(&bytes).map_err(|e| e.to_string()))
                } else {
                    None
                };
                if let Some(result) = decoded {
                    match result {
                        Ok(image) => return Ok(image),
                        Err(error) => failures.push(format!("{rel}: {error}")),
                    }
                }
            }
        }
        Err(if failures.is_empty() {
            format!("texture '{}' missing", logical)
        } else {
            format!(
                "texture '{}' failed all candidates: {}",
                logical,
                failures.join("; ")
            )
        })
    }

    fn zip_bytes(path: &Path, name: &str) -> Option<Vec<u8>> {
        let f = fs::File::open(path).ok()?;
        let mut z = ZipArchive::new(f).ok()?;
        let mut entry = z.by_name(name).ok()?;
        let mut b = Vec::new();
        entry.read_to_end(&mut b).ok()?;
        Some(b)
    }

    pub fn load_or_placeholder(&self, logical: &str) -> (DynamicImage, bool) {
        match self.texture(logical) {
            Ok(image) => (image, false),
            Err(error) => {
                eprintln!("resource pack warning: {error}");
                (placeholder(), true)
            }
        }
    }

    fn load_square_rgba(&self, logical: &str) -> Option<RgbaImage> {
        Some(square_rgba(self.texture(logical).ok()?))
    }

    pub fn build_block_atlas(&self, pbr_format: &str) -> BlockAtlas {
        let lab = match pbr_format.to_ascii_lowercase().as_str() {
            "labpbr" => true,
            "seuspbr" => false,
            _ => self
                .root
                .as_ref()
                .and_then(|root| {
                    let path = "assets/minecraft/optifine/texture.properties";
                    if root.is_dir() {
                        fs::read(root.join(path)).ok()
                    } else {
                        Self::zip_bytes(root, path)
                    }
                })
                .map(|bytes| {
                    String::from_utf8_lossy(&bytes).lines().any(|line| {
                        line.split_once('=')
                            .map(|(key, value)| {
                                key.trim() == "format" && value.trim().starts_with("lab-pbr")
                            })
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false),
        };
        const PATHS: [&str; 60] = [
            "block/grass_block_top",     // 0
            "block/grass_block_side",    // 1
            "block/dirt",                // 2
            "block/stone",               // 3
            "block/oak_log",             // 4
            "block/oak_leaves",          // 5
            "block/water_still",         // 6
            "block/oak_log_top",         // 7
            "block/sand",                // 8
            "block/sandstone",           // 9
            "block/snow",                // 10
            "block/ice",                 // 11
            "block/spruce_log",          // 12
            "block/spruce_leaves",       // 13
            "block/birch_log",           // 14
            "block/birch_leaves",        // 15
            "block/cactus_side",         // 16
            "block/cactus_top",          // 17
            "block/coal_ore",            // 18
            "block/iron_ore",            // 19
            "block/cobblestone",         // 20
            "block/oak_planks",          // 21
            "block/crafting_table_top",  // 22
            "block/crafting_table_side", // 23
            "block/torch",               // 24
            "block/diamond_ore",         // 25
            // Decoration blocks (slots 26-31)
            "block/short_grass", // 26
            "block/poppy",       // 27  flower_red
            "block/dandelion",   // 28  flower_yellow
            "block/oak_leaves",  // 29  bush (reuse oak_leaves)
            "block/cobblestone", // 30  pebbles (reuse cobblestone)
            "block/stone",       // 31  small_rock (reuse stone)
            // Extended biome blocks & flora (slots 32-58)
            "block/red_sand",          // 32
            "block/terracotta",        // 33
            "block/red_terracotta",    // 34
            "block/orange_terracotta", // 35
            "block/acacia_log",        // 36
            "block/acacia_log_top",    // 37
            "block/acacia_leaves",     // 38
            "block/jungle_log",        // 39
            "block/jungle_log_top",    // 40
            "block/jungle_leaves",     // 41
            "block/cherry_log",        // 42
            "block/cherry_log_top",    // 43
            "block/cherry_leaves",     // 44
            "block/dark_oak_log",      // 45
            "block/dark_oak_log_top",  // 46
            "block/dark_oak_leaves",   // 47
            "block/mud",               // 48
            "block/clay",              // 49
            "block/packed_ice",        // 50
            "block/blue_ice",          // 51
            "block/podzol_top",        // 52
            "block/podzol_side",       // 53
            "block/moss_block",        // 54
            "block/fern",              // 55
            "block/pink_tulip",        // 56
            "block/blue_orchid",       // 57
            "block/dead_bush",         // 58
            "block/lava_still",        // 59
        ];
        let mut selected_pack_zip = self
            .root
            .as_ref()
            .filter(|root| root.is_file())
            .and_then(|root| fs::File::open(root).ok())
            .and_then(|file| ZipArchive::new(file).ok());
        let selected_pack_is_directory = self.root.as_ref().is_some_and(|root| root.is_dir());
        let mut bundled_icons = ZipArchive::new(Cursor::new(BUNDLED_CREATIVE_ICONS)).ok();
        let load_pack_texture = |logical: &str, archive: &mut Option<ZipArchive<fs::File>>| {
            if selected_pack_is_directory {
                self.root
                    .as_deref()
                    .and_then(|root| load_texture_from_directory(root, logical))
            } else {
                archive
                    .as_mut()
                    .and_then(|archive| load_texture_from_archive(archive, logical))
            }
        };
        let resize_tile = |image: &RgbaImage| {
            image::imageops::resize(
                image,
                BLOCK_ATLAS_TILE_SIZE,
                BLOCK_ATLAS_TILE_SIZE,
                image::imageops::FilterType::Nearest,
            )
        };

        let texture_count = PATHS.len() + crate::world::GENERATED_BLOCKS.len();
        debug_assert_eq!(PATHS.len(), LEGACY_TEXTURE_COUNT);
        let capacity = (ATLAS_COLS * ATLAS_COLS) as usize;
        let mut paths = Vec::with_capacity(texture_count + 320);
        let mut decoded = Vec::with_capacity(texture_count + 320);

        for path in PATHS {
            let texture = if path == "block/short_grass" {
                load_pack_texture("block/short_grass", &mut selected_pack_zip)
                    .or_else(|| load_pack_texture("block/grass", &mut selected_pack_zip))
                    .or_else(|| load_pack_texture("block/tall_grass", &mut selected_pack_zip))
            } else {
                load_pack_texture(path, &mut selected_pack_zip)
            };
            paths.push(path.to_string());
            decoded.push(texture);
        }

        for block in crate::world::GENERATED_BLOCKS {
            let block_path = format!("block/{}", block.item_id);
            let item_path = format!("item/{}", block.item_id);
            let mut texture = load_pack_texture(&block_path, &mut selected_pack_zip);
            if texture.is_none() {
                texture = load_pack_texture(&item_path, &mut selected_pack_zip);
            }
            if texture.is_none() {
                texture = bundled_icons
                    .as_mut()
                    .and_then(|archive| load_bundled_item_icon(archive, block.item_id))
                    .map(|image| LoadedTexture {
                        image,
                        animation: None,
                    });
            }
            paths.push(block_path);
            decoded.push(texture);
        }

        // Reuse the atlas slots for resolved vanilla model texture paths wherever possible.
        // This mapping was generated from Java 26.3 blockstates/models, not guessed from
        // filename suffixes; missing custom-pack textures fall back to the item's base slot.
        let mut texture_slots_by_path = HashMap::<String, u16>::with_capacity(paths.len() + 512);
        for (slot, path) in paths.iter().enumerate() {
            texture_slots_by_path
                .entry(path.clone())
                .or_insert(slot as u16);
        }

        let mut model_texture_slot = |logical: &str, fallback_slot: u16| -> u16 {
            if let Some(slot) = texture_slots_by_path.get(logical) {
                return *slot;
            }
            // Keep the enchanting-book and fluid-flow slots available even when a custom
            // pack has a particularly large set of model-specific textures.
            if paths.len() + 3 >= capacity {
                return fallback_slot;
            }
            let Some(texture) = load_pack_texture(logical, &mut selected_pack_zip) else {
                return fallback_slot;
            };
            let slot = paths.len() as u16;
            paths.push(logical.to_string());
            decoded.push(Some(texture));
            texture_slots_by_path.insert(logical.to_string(), slot);
            slot
        };

        let mut generated_face_slots = Vec::with_capacity(crate::world::GENERATED_BLOCKS.len());
        for (index, block) in crate::world::GENERATED_BLOCKS.iter().enumerate() {
            let base_slot = (LEGACY_TEXTURE_COUNT + index) as u16;
            let model_paths = GENERATED_BLOCK_TEXTURE_PATHS
                .get(index)
                .filter(|entry| entry.item_id == block.item_id);
            let mut slots = [base_slot; 6];
            if let Some(model_paths) = model_paths {
                for (face, logical) in model_paths.faces.iter().enumerate() {
                    if !logical.is_empty() {
                        slots[face] = model_texture_slot(logical, base_slot);
                    }
                }
                if !model_paths.plant_top.is_empty() {
                    slots[2] = model_texture_slot(model_paths.plant_top, base_slot);
                }
                if !model_paths.plant_bottom.is_empty() {
                    slots[3] = model_texture_slot(model_paths.plant_bottom, base_slot);
                }
            }
            generated_face_slots.push(slots);
        }
        drop(model_texture_slot);

        let mut book_texture = load_pack_texture(
            "entity/enchantment/enchanting_table_book",
            &mut selected_pack_zip,
        )
        .or_else(|| load_pack_texture("item/book", &mut selected_pack_zip))
        .unwrap_or_else(|| LoadedTexture {
            image: fallback_enchantment_book_tile(BLOCK_ATLAS_TILE_SIZE),
            animation: None,
        });
        book_texture.image = make_enchantment_book_tile(&book_texture.image);
        if let Some(animation) = &mut book_texture.animation {
            for frame in &mut animation.frames {
                frame.image = make_enchantment_book_tile(&frame.image);
            }
        }
        let enchanting_table_book_slot = paths.len() as u16;
        paths.push("entity/enchantment/enchanting_table_book".to_string());
        decoded.push(Some(book_texture));

        let water_flow_texture = load_pack_texture("block/water_flow", &mut selected_pack_zip)
            .or_else(|| load_pack_texture("block/water_still", &mut selected_pack_zip))
            .unwrap_or_else(|| fallback_fluid_flow_texture(false, BLOCK_ATLAS_TILE_SIZE));
        let water_flow_slot = paths.len() as u16;
        paths.push("block/water_flow".to_string());
        decoded.push(Some(water_flow_texture));

        let lava_flow_texture = load_pack_texture("block/lava_flow", &mut selected_pack_zip)
            .or_else(|| load_pack_texture("block/lava_still", &mut selected_pack_zip))
            .unwrap_or_else(|| fallback_fluid_flow_texture(true, BLOCK_ATLAS_TILE_SIZE));
        let lava_flow_slot = paths.len() as u16;
        paths.push("block/lava_flow".to_string());
        decoded.push(Some(lava_flow_texture));

        let texture_layout = BlockTextureLayout::new(
            generated_face_slots,
            enchanting_table_book_slot,
            water_flow_slot,
            lava_flow_slot,
        );

        let cell = BLOCK_ATLAS_TILE_SIZE;
        let overlay = load_pack_texture("block/grass_block_side_overlay", &mut selected_pack_zip)
            .map(|texture| resize_tile(&texture.image));
        let atlas_size = cell * ATLAS_COLS;
        let mut atlas = RgbaImage::new(atlas_size, atlas_size);
        let mut normal_atlas = RgbaImage::new(atlas_size, atlas_size);
        let mut orm_atlas = RgbaImage::new(atlas_size, atlas_size);
        let mut specular_atlas =
            RgbaImage::from_pixel(atlas_size, atlas_size, image::Rgba([10, 0, 0, 255]));
        let mut pending_animations = Vec::new();
        let base_tile_count = decoded.len();

        for (slot, source) in decoded.into_iter().enumerate() {
            let mut source = source.unwrap_or_else(|| LoadedTexture {
                image: fallback_tile(&paths[slot], cell),
                animation: None,
            });
            let mut tile = resize_tile(&source.image);
            let animation = source.animation.take();
            let mut animation_frames = animation.as_ref().map(|animation| {
                animation
                    .frames
                    .iter()
                    .map(|frame| LoadedAnimationFrame {
                        image: resize_tile(&frame.image),
                        frame_time_ticks: frame.frame_time_ticks,
                    })
                    .collect::<Vec<_>>()
            });
            apply_builtin_tint(
                slot,
                &paths[slot],
                &mut tile,
                animation_frames.as_mut(),
                overlay.as_ref(),
            );

            let normal_name = format!("{}_n", paths[slot]);
            let normal_source = load_pack_texture(&normal_name, &mut selected_pack_zip);
            let mut normal_tile = match normal_source.as_ref() {
                Some(normal) => resize_tile(&normal.image),
                None => generate_normal_height_tile(&tile, &paths[slot]),
            };
            let mut orm_tile = generate_orm_tile(&tile, &paths[slot]);
            let mut specular_tile = RgbaImage::from_pixel(cell, cell, image::Rgba([10, 0, 0, 255]));
            let specular_name = format!("{}_s", paths[slot]);
            let specular = load_pack_texture(&specular_name, &mut selected_pack_zip)
                .map(|spec| resize_tile(&spec.image));
            if (lab && normal_source.is_some()) || specular.is_some() {
                for y in 0..cell {
                    for x in 0..cell {
                        if lab && normal_source.is_some() {
                            let n = normal_tile.get_pixel_mut(x, y);
                            orm_tile.get_pixel_mut(x, y)[0] = n[2];
                            let nx = n[0] as f32 / 127.5 - 1.0;
                            let ny = n[1] as f32 / 127.5 - 1.0;
                            n[2] = ((1.0 - nx * nx - ny * ny).max(0.0).sqrt() * 127.5 + 127.5)
                                .round() as u8;
                        }
                        if let Some(spec) = &specular {
                            let p = spec.get_pixel(x, y);
                            let orm = orm_tile.get_pixel_mut(x, y);
                            let (roughness, metallic, f0, emission) = decode_pbr_specular(p.0, lab);
                            orm[1] = roughness;
                            orm[2] = metallic;
                            let dst = specular_tile.get_pixel_mut(x, y);
                            dst[0] = f0;
                            dst[1] = emission;
                        }
                    }
                }
            }

            let col = (slot as u32 % ATLAS_COLS) as i64;
            let row = (slot as u32 / ATLAS_COLS) as i64;
            image::imageops::replace(
                &mut specular_atlas,
                &specular_tile,
                col * cell as i64,
                row * cell as i64,
            );
            image::imageops::replace(&mut atlas, &tile, col * cell as i64, row * cell as i64);
            image::imageops::replace(
                &mut normal_atlas,
                &normal_tile,
                col * cell as i64,
                row * cell as i64,
            );
            image::imageops::replace(
                &mut orm_atlas,
                &orm_tile,
                col * cell as i64,
                row * cell as i64,
            );

            if let (Some(animation), Some(frames)) = (animation, animation_frames) {
                if frames.len() > 1 {
                    pending_animations.push(PendingAnimation {
                        base_slot: slot,
                        frames,
                        interpolate: animation.interpolate,
                        texture_path: paths[slot].clone(),
                    });
                }
            }
        }

        // Descriptor tiles, individual frame durations, then per-animation totals.
        let mut animation_metadata = RgbaImage::new(ATLAS_COLS, ATLAS_COLS * 3);
        let mut next_animation_slot = base_tile_count;
        for animation in pending_animations {
            let frame_count = animation.frames.len();
            let remaining = capacity.saturating_sub(next_animation_slot);
            if frame_count < 2 {
                continue;
            }
            if frame_count > u8::MAX as usize {
                eprintln!(
                    "resource pack warning: animation {} has {frame_count} frames; atlas metadata supports at most 255",
                    animation.texture_path
                );
                continue;
            }
            if frame_count > remaining {
                eprintln!(
                    "resource pack warning: animation {} needs {frame_count} atlas slots, only {remaining} remain",
                    animation.texture_path
                );
                continue;
            }
            let start_slot = next_animation_slot;
            let base_col = (animation.base_slot as u32 % ATLAS_COLS) * cell;
            let base_row = (animation.base_slot as u32 / ATLAS_COLS) * cell;
            let base_spec_tile =
                image::imageops::crop_imm(&specular_atlas, base_col, base_row, cell, cell)
                    .to_image();
            let timing_summary = animation_timing_summary(
                animation
                    .frames
                    .iter()
                    .map(|frame| encoded_animation_frame_ticks(frame.frame_time_ticks)),
            );
            for frame in animation.frames {
                let tile = frame.image;
                let normal_tile = generate_normal_height_tile(&tile, &animation.texture_path);
                let orm_tile = generate_orm_tile(&tile, &animation.texture_path);
                let col = (next_animation_slot as u32 % ATLAS_COLS) as i64;
                let row = (next_animation_slot as u32 / ATLAS_COLS) as i64;
                image::imageops::replace(
                    &mut specular_atlas,
                    &base_spec_tile,
                    col * cell as i64,
                    row * cell as i64,
                );
                image::imageops::replace(&mut atlas, &tile, col * cell as i64, row * cell as i64);
                image::imageops::replace(
                    &mut normal_atlas,
                    &normal_tile,
                    col * cell as i64,
                    row * cell as i64,
                );
                image::imageops::replace(
                    &mut orm_atlas,
                    &orm_tile,
                    col * cell as i64,
                    row * cell as i64,
                );
                let frame_time = encoded_animation_frame_ticks(frame.frame_time_ticks);
                let metadata_x = (next_animation_slot as u32 % ATLAS_COLS) as u32;
                let metadata_y = (next_animation_slot as u32 / ATLAS_COLS) as u32;
                animation_metadata.put_pixel(
                    metadata_x,
                    metadata_y + ATLAS_COLS,
                    image::Rgba([
                        (frame_time & 0xff) as u8,
                        ((frame_time >> 8) & 0xff) as u8,
                        0,
                        0,
                    ]),
                );
                next_animation_slot += 1;
            }

            let descriptor = image::Rgba([
                (start_slot & 0xff) as u8,
                ((start_slot >> 8) & 0xff) as u8,
                frame_count as u8,
                u8::from(animation.interpolate),
            ]);
            let x = (animation.base_slot as u32 % ATLAS_COLS) as u32;
            let y = (animation.base_slot as u32 / ATLAS_COLS) as u32;
            animation_metadata.put_pixel(x, y, descriptor);
            animation_metadata.put_pixel(x, y + ATLAS_COLS * 2, image::Rgba(timing_summary));
        }

        let atlas_w = cell * ATLAS_COLS;
        let atlas_h = atlas_w;
        let mut image = Image::new(
            Extent3d {
                width: atlas_w,
                height: atlas_h,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            atlas.into_raw(),
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = ImageSampler::Descriptor(Self::nearest_sampler());

        let mut normal_height_image = Image::new(
            Extent3d {
                width: atlas_w,
                height: atlas_h,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            normal_atlas.into_raw(),
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );

        let mut orm_image = Image::new(
            Extent3d {
                width: atlas_w,
                height: atlas_h,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            orm_atlas.into_raw(),
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );

        let mut specular_image = orm_image.clone();
        specular_image.data = Some(specular_atlas.into_raw());
        for material_atlas in [&mut normal_height_image, &mut orm_image, &mut specular_image] {
            add_material_atlas_mips(material_atlas, cell);
        }

        let mut animation_image = Image::new(
            Extent3d {
                width: ATLAS_COLS,
                height: ATLAS_COLS * 3,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            animation_metadata.into_raw(),
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        animation_image.sampler = ImageSampler::Descriptor(Self::nearest_sampler());

        BlockAtlas {
            image,
            normal_height_image,
            orm_image,
            specular_image,
            animation_image,
            tile_size: cell,
            texture_layout,
        }
    }

    pub fn build_item_icons(&self, images: &mut Assets<Image>) -> ItemIconAssets {
        let mappings: &[(&str, &str, Option<[f32; 3]>)] = &[
            ("grass_block", "block/grass_block_side", None),
            ("dirt", "block/dirt", None),
            ("stone", "block/stone", None),
            ("cobblestone", "block/cobblestone", None),
            ("sand", "block/sand", None),
            ("sandstone", "block/sandstone", None),
            ("snow", "block/snow", None),
            ("ice", "block/ice", None),
            ("oak_log", "block/oak_log", None),
            ("spruce_log", "block/spruce_log", None),
            ("birch_log", "block/birch_log", None),
            ("oak_leaves", "block/oak_leaves", Some([0.42, 0.78, 0.25])),
            (
                "spruce_leaves",
                "block/spruce_leaves",
                Some([0.32, 0.56, 0.36]),
            ),
            (
                "birch_leaves",
                "block/birch_leaves",
                Some([0.52, 0.82, 0.34]),
            ),
            ("cactus", "block/cactus_side", None),
            ("coal_ore", "block/coal_ore", None),
            ("iron_ore", "block/iron_ore", None),
            ("diamond_ore", "block/diamond_ore", None),
            ("oak_planks", "block/oak_planks", None),
            ("crafting_table", "block/crafting_table_top", None),
            ("torch", "block/torch", None),
            ("tall_grass", "block/short_grass", Some([0.58, 0.88, 0.34])),
            ("flower_red", "block/poppy", None),
            ("flower_yellow", "block/dandelion", None),
            ("bush", "block/oak_leaves", Some([0.38, 0.72, 0.22])),
            ("pebbles", "block/cobblestone", None),
            ("small_rock", "block/stone", None),
            ("red_sand", "block/red_sand", None),
            ("terracotta", "block/terracotta", None),
            ("red_terracotta", "block/red_terracotta", None),
            ("orange_terracotta", "block/orange_terracotta", None),
            ("acacia_log", "block/acacia_log", None),
            (
                "acacia_leaves",
                "block/acacia_leaves",
                Some([0.56, 0.74, 0.24]),
            ),
            ("jungle_log", "block/jungle_log", None),
            (
                "jungle_leaves",
                "block/jungle_leaves",
                Some([0.32, 0.82, 0.20]),
            ),
            ("cherry_log", "block/cherry_log", None),
            ("cherry_leaves", "block/cherry_leaves", None),
            ("dark_oak_log", "block/dark_oak_log", None),
            (
                "dark_oak_leaves",
                "block/dark_oak_leaves",
                Some([0.34, 0.62, 0.22]),
            ),
            ("mud", "block/mud", None),
            ("clay", "block/clay", None),
            ("packed_ice", "block/packed_ice", None),
            ("blue_ice", "block/blue_ice", None),
            ("podzol", "block/podzol_side", None),
            ("moss_block", "block/moss_block", None),
            ("fern", "block/fern", Some([0.46, 0.82, 0.28])),
            ("pink_tulip", "block/pink_tulip", None),
            ("blue_orchid", "block/blue_orchid", None),
            ("dead_bush", "block/dead_bush", None),
            ("stick", "item/stick", None),
            ("coal", "item/coal", None),
            ("raw_iron", "item/raw_iron", None),
            ("iron_ingot", "item/iron_ingot", None),
            ("diamond", "item/diamond", None),
            ("wooden_sword", "item/wooden_sword", None),
            ("stone_sword", "item/stone_sword", None),
            ("iron_sword", "item/iron_sword", None),
            ("diamond_sword", "item/diamond_sword", None),
            ("wooden_pickaxe", "item/wooden_pickaxe", None),
            ("stone_pickaxe", "item/stone_pickaxe", None),
            ("iron_pickaxe", "item/iron_pickaxe", None),
            ("diamond_pickaxe", "item/diamond_pickaxe", None),
            ("wooden_axe", "item/wooden_axe", None),
            ("stone_axe", "item/stone_axe", None),
            ("iron_axe", "item/iron_axe", None),
            ("diamond_axe", "item/diamond_axe", None),
            ("wooden_shovel", "item/wooden_shovel", None),
            ("stone_shovel", "item/stone_shovel", None),
            ("iron_shovel", "item/iron_shovel", None),
            ("diamond_shovel", "item/diamond_shovel", None),
        ];

        let overlay = self
            .load_square_rgba("block/grass_block_side_overlay")
            .map(|img| image::imageops::resize(&img, 64, 64, image::imageops::FilterType::Nearest));

        let mut icons =
            HashMap::with_capacity(crate::inventory_crafting::all_creative_items().len());
        let mut selected_pack_zip = self
            .root
            .as_ref()
            .filter(|root| root.is_file())
            .and_then(|root| fs::File::open(root).ok())
            .and_then(|file| ZipArchive::new(file).ok());
        let selected_pack_is_directory = self.root.as_ref().is_some_and(|root| root.is_dir());
        let mut bundled_icons = ZipArchive::new(Cursor::new(BUNDLED_CREATIVE_ICONS)).ok();
        for &id in crate::inventory_crafting::all_creative_items() {
            let custom_mapping = mappings.iter().find(|mapping| mapping.0 == id);
            let tint = custom_mapping.and_then(|mapping| mapping.2);
            let mut texture_candidates = Vec::new();
            if let Some(mapping) = custom_mapping {
                texture_candidates.push(mapping.1.to_string());
            }
            for path in item_icon_texture_candidates(id) {
                if !texture_candidates.contains(&path) {
                    texture_candidates.push(path);
                }
            }
            let fallback_path = texture_candidates
                .first()
                .map(String::as_str)
                .unwrap_or("item/unknown");
            let pack_icon = if let Some(archive) = selected_pack_zip.as_mut() {
                texture_candidates
                    .iter()
                    .find_map(|path| load_square_rgba_from_archive(archive, path))
            } else if selected_pack_is_directory {
                texture_candidates
                    .iter()
                    .find_map(|path| self.load_square_rgba(path))
            } else {
                None
            };
            let mut rgba = if let Some(img) = pack_icon {
                image::imageops::resize(&img, 64, 64, image::imageops::FilterType::Nearest)
            } else if let Some(img) = bundled_icons
                .as_mut()
                .and_then(|archive| load_bundled_item_icon(archive, id))
            {
                image::imageops::resize(&img, 64, 64, image::imageops::FilterType::Nearest)
            } else {
                fallback_tile(fallback_path, 64)
            };
            if id == "grass_block" {
                if let Some(ref ov) = overlay {
                    composite_tinted(&mut rgba, ov, [0.58, 0.85, 0.34]);
                }
            }
            if id == "tipped_arrow" {
                if let Some(head) = self.load_square_rgba("item/tipped_arrow_head") {
                    let head = image::imageops::resize(
                        &head,
                        64,
                        64,
                        image::imageops::FilterType::Nearest,
                    );
                    image::imageops::overlay(&mut rgba, &head, 0, 0);
                }
            }
            if let Some(t) = tint {
                tint_rgb(&mut rgba, t);
            }
            let mut bevy_img = Image::new(
                Extent3d {
                    width: 64,
                    height: 64,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                rgba.into_raw(),
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
            );
            bevy_img.sampler = ImageSampler::Descriptor(Self::nearest_sampler());
            icons.insert(id.to_string(), images.add(bevy_img));
        }
        ItemIconAssets { icons }
    }

    pub fn build_hud_sprites(&self, images: &mut Assets<Image>) -> HudSpriteAssets {
        let load_exact = |logical: &str| -> Option<RgbaImage> {
            self.texture(logical).ok().map(|img| img.to_rgba8())
        };

        let heart_bg =
            load_exact("gui/sprites/hud/heart/container").unwrap_or_else(|| fallback_heart_rgba(0));
        let heart_full_ov =
            load_exact("gui/sprites/hud/heart/full").unwrap_or_else(|| fallback_heart_rgba(2));
        let heart_half_ov =
            load_exact("gui/sprites/hud/heart/half").unwrap_or_else(|| fallback_heart_rgba(1));
        let heart_full = composite_over(&heart_bg, &heart_full_ov);
        let heart_half = composite_over(&heart_bg, &heart_half_ov);

        let food_bg =
            load_exact("gui/sprites/hud/food_empty").unwrap_or_else(|| fallback_food_rgba(0));
        let food_full_ov =
            load_exact("gui/sprites/hud/food_full").unwrap_or_else(|| fallback_food_rgba(2));
        let food_half_ov =
            load_exact("gui/sprites/hud/food_half").unwrap_or_else(|| fallback_food_rgba(1));
        let food_full = composite_over(&food_bg, &food_full_ov);
        let food_half = composite_over(&food_bg, &food_half_ov);

        let xp_bg = load_exact("gui/sprites/hud/experience_bar_background")
            .unwrap_or_else(|| fallback_xp_rgba(false));
        let xp_fill = load_exact("gui/sprites/hud/experience_bar_progress")
            .unwrap_or_else(|| fallback_xp_rgba(true));

        HudSpriteAssets {
            heart_empty: rgba_to_bevy_image(heart_bg, images),
            heart_full: rgba_to_bevy_image(heart_full, images),
            heart_half: rgba_to_bevy_image(heart_half, images),
            food_empty: rgba_to_bevy_image(food_bg, images),
            food_full: rgba_to_bevy_image(food_full, images),
            food_half: rgba_to_bevy_image(food_half, images),
            xp_bg: rgba_to_bevy_image(xp_bg, images),
            xp_fill: rgba_to_bevy_image(xp_fill, images),
        }
    }

    pub fn build_block_cracks(&self, images: &mut Assets<Image>) -> BlockCrackAssets {
        let mut stages = Vec::with_capacity(10);
        for stage in 0..10 {
            let logical = format!("block/destroy_stage_{stage}");
            let rgba = self
                .load_square_rgba(&logical)
                .unwrap_or_else(|| fallback_destroy_stage_rgba(stage, 32));
            stages.push(rgba_to_bevy_image(rgba, images));
        }
        BlockCrackAssets { stages }
    }

    pub fn nearest_sampler() -> ImageSamplerDescriptor {
        ImageSamplerDescriptor {
            mag_filter: ImageFilterMode::Nearest,
            min_filter: ImageFilterMode::Nearest,
            mipmap_filter: ImageFilterMode::Nearest,
            ..Default::default()
        }
    }

    pub fn alpha_class(img: &DynamicImage) -> AlphaClass {
        let rgba = img.to_rgba8();
        let mut partial = false;
        let mut clear = false;
        for p in rgba.pixels() {
            if p[3] == 0 {
                clear = true;
            } else if p[3] < 255 {
                partial = true;
            }
        }
        if partial {
            AlphaClass::Translucent
        } else if clear {
            AlphaClass::Cutout
        } else {
            AlphaClass::Opaque
        }
    }
}

fn load_texture_from_directory(root: &Path, logical: &str) -> Option<LoadedTexture> {
    for relative in texture_resource_paths(logical) {
        let image_path = root.join(&relative);
        let Ok(bytes) = fs::read(&image_path) else {
            continue;
        };
        let metadata = fs::read(root.join(format!("{relative}.mcmeta"))).ok();
        if let Some(texture) = decode_loaded_texture(&bytes, metadata.as_deref()) {
            return Some(texture);
        }
    }
    None
}

fn load_texture_from_archive<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    logical: &str,
) -> Option<LoadedTexture> {
    for relative in texture_resource_paths(logical) {
        let bytes = {
            let Ok(mut entry) = archive.by_name(&relative) else {
                continue;
            };
            let mut bytes = Vec::new();
            if entry.read_to_end(&mut bytes).is_err() {
                continue;
            }
            bytes
        };
        let metadata = {
            let mut metadata = Vec::new();
            archive
                .by_name(&format!("{relative}.mcmeta"))
                .ok()
                .and_then(|mut entry| entry.read_to_end(&mut metadata).ok())
                .map(|_| metadata)
        };
        if let Some(texture) = decode_loaded_texture(&bytes, metadata.as_deref()) {
            return Some(texture);
        }
    }
    None
}

fn decode_loaded_texture(bytes: &[u8], metadata: Option<&[u8]>) -> Option<LoadedTexture> {
    let source = image::load_from_memory(bytes).ok()?.to_rgba8();
    let metadata: serde_json::Value = metadata
        .and_then(|bytes| serde_json::from_slice(bytes).ok())
        .unwrap_or(serde_json::Value::Null);
    let Some(animation) = metadata
        .get("animation")
        .and_then(serde_json::Value::as_object)
    else {
        return Some(LoadedTexture {
            image: square_rgba(DynamicImage::ImageRgba8(source)),
            animation: None,
        });
    };

    let source_width = source.width();
    let source_height = source.height();
    let default_frame_size = source_width.min(source_height);
    let frame_width = animation
        .get("width")
        .and_then(serde_json::Value::as_u64)
        .map(|value| value as u32)
        .unwrap_or(default_frame_size);
    let frame_height = animation
        .get("height")
        .and_then(serde_json::Value::as_u64)
        .map(|value| value as u32)
        .unwrap_or(default_frame_size);
    if frame_width == 0
        || frame_height == 0
        || source_width % frame_width != 0
        || source_height % frame_height != 0
    {
        return Some(LoadedTexture {
            image: square_rgba(DynamicImage::ImageRgba8(source)),
            animation: None,
        });
    }

    let frames_per_row = source_width / frame_width;
    let available_frames = frames_per_row * (source_height / frame_height);
    let default_frame_time = animation
        .get("frametime")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(1)
        .clamp(1, u32::MAX as u64) as u32;
    let specified_frames = animation
        .get("frames")
        .and_then(serde_json::Value::as_array)
        .map(|frames| {
            frames
                .iter()
                .filter_map(|frame| {
                    let (index, frame_time_ticks) = if let Some(index) = frame.as_u64() {
                        (index, default_frame_time)
                    } else {
                        let object = frame.as_object()?;
                        let index = object.get("index")?.as_u64()?;
                        let frame_time_ticks = object
                            .get("time")
                            .and_then(serde_json::Value::as_u64)
                            .unwrap_or(default_frame_time as u64)
                            .clamp(1, u32::MAX as u64)
                            as u32;
                        (index, frame_time_ticks)
                    };
                    (index < available_frames as u64).then_some((index as u32, frame_time_ticks))
                })
                .collect::<Vec<_>>()
        })
        .filter(|frames| !frames.is_empty());
    let frame_specs = specified_frames.unwrap_or_else(|| {
        (0..available_frames)
            .map(|index| (index, default_frame_time))
            .collect::<Vec<_>>()
    });
    let mut frames = Vec::with_capacity(frame_specs.len());
    for (index, frame_time_ticks) in frame_specs {
        let x = (index % frames_per_row) * frame_width;
        let y = (index / frames_per_row) * frame_height;
        frames.push(LoadedAnimationFrame {
            image: image::imageops::crop_imm(&source, x, y, frame_width, frame_height).to_image(),
            frame_time_ticks,
        });
    }

    let Some(first) = frames.first().map(|frame| frame.image.clone()) else {
        return Some(LoadedTexture {
            image: square_rgba(DynamicImage::ImageRgba8(source)),
            animation: None,
        });
    };
    let texture_animation = (frames.len() > 1).then(|| LoadedAnimation {
        frames,
        interpolate: animation
            .get("interpolate")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    });
    Some(LoadedTexture {
        image: first,
        animation: texture_animation,
    })
}

fn apply_builtin_tint(
    slot: usize,
    path: &str,
    tile: &mut RgbaImage,
    animation_frames: Option<&mut Vec<LoadedAnimationFrame>>,
    overlay: Option<&RgbaImage>,
) {
    fn apply(slot: usize, path: &str, tile: &mut RgbaImage, overlay: Option<&RgbaImage>) {
        if path == "block/water_flow" {
            tint_rgb(tile, [0.36, 0.68, 1.31]);
            return;
        }
        match slot {
            0 => tint_rgb(tile, [0.58, 0.85, 0.34]),
            1 => {
                if let Some(overlay) = overlay {
                    composite_tinted(tile, overlay, [0.58, 0.85, 0.34]);
                }
            }
            5 => tint_rgb(tile, [0.42, 0.78, 0.25]),
            6 => tint_rgb(tile, [0.36, 0.68, 1.31]),
            13 => tint_rgb(tile, [0.32, 0.56, 0.36]),
            15 => tint_rgb(tile, [0.52, 0.82, 0.34]),
            26 => tint_rgb(tile, [0.58, 0.88, 0.34]),
            29 => tint_rgb(tile, [0.38, 0.72, 0.22]),
            38 => tint_rgb(tile, [0.56, 0.74, 0.24]),
            41 => tint_rgb(tile, [0.32, 0.82, 0.20]),
            47 => tint_rgb(tile, [0.34, 0.62, 0.22]),
            55 => tint_rgb(tile, [0.46, 0.82, 0.28]),
            _ => {}
        }
    }
    apply(slot, path, tile, overlay);
    if let Some(frames) = animation_frames {
        for frame in frames {
            apply(slot, path, &mut frame.image, overlay);
        }
    }
}

fn fallback_fluid_flow_texture(is_lava: bool, size: u32) -> LoadedTexture {
    let frame_count = 8u32;
    let mut frames = Vec::with_capacity(frame_count as usize);
    let step = (size / 8).max(1);
    for frame_idx in 0..frame_count {
        let mut img = RgbaImage::new(size, size);
        let scroll = (frame_idx * size) / frame_count;
        for y in 0..size {
            let sy = y.wrapping_sub(scroll);
            for x in 0..size {
                let streak = ((x / step).wrapping_mul(3) + (sy / step)) % 4;
                let rgba = if is_lava {
                    match streak {
                        0 => [252, 132, 28, 255],
                        1 => [242, 92, 20, 255],
                        2 => [216, 64, 14, 255],
                        _ => [255, 168, 42, 255],
                    }
                } else {
                    let v = match streak {
                        0 => 196,
                        1 => 176,
                        2 => 158,
                        _ => 184,
                    };
                    [v, v, v, 196]
                };
                img.put_pixel(x, y, image::Rgba(rgba));
            }
        }
        frames.push(LoadedAnimationFrame {
            image: img,
            frame_time_ticks: if is_lava { 3 } else { 2 },
        });
    }
    let first = frames[0].image.clone();
    LoadedTexture {
        image: first,
        animation: Some(LoadedAnimation {
            frames,
            interpolate: true,
        }),
    }
}

fn make_enchantment_book_tile(source: &RgbaImage) -> RgbaImage {
    let mut output = RgbaImage::new(BLOCK_ATLAS_TILE_SIZE, BLOCK_ATLAS_TILE_SIZE);
    let (width, height) = (source.width(), source.height());
    if width < 4 || height < 4 {
        return fallback_enchantment_book_tile(BLOCK_ATLAS_TILE_SIZE);
    }
    let crop_width = (width / 4).max(1).min(width);
    let crop_height = (height / 4).max(1).min(height);
    let cover = image::imageops::crop_imm(source, 0, 0, crop_width, crop_height).to_image();
    let page_y = (height / 2).min(height - crop_height);
    let pages = image::imageops::crop_imm(source, 0, page_y, crop_width, crop_height).to_image();
    let cover = image::imageops::resize(
        &cover,
        BLOCK_ATLAS_TILE_SIZE,
        BLOCK_ATLAS_TILE_SIZE / 2,
        image::imageops::FilterType::Nearest,
    );
    let pages = image::imageops::resize(
        &pages,
        BLOCK_ATLAS_TILE_SIZE,
        BLOCK_ATLAS_TILE_SIZE / 2,
        image::imageops::FilterType::Nearest,
    );
    image::imageops::replace(&mut output, &cover, 0, 0);
    image::imageops::replace(&mut output, &pages, 0, (BLOCK_ATLAS_TILE_SIZE / 2) as i64);
    output
}

fn fallback_enchantment_book_tile(size: u32) -> RgbaImage {
    let half = size / 2;
    let mut tile = RgbaImage::new(size, size);
    for (x, y, pixel) in tile.enumerate_pixels_mut() {
        let is_cover = y < half;
        let edge =
            x < (size / 12).max(1) || x >= size - (size / 12).max(1) || y < (size / 12).max(1);
        let base = if is_cover {
            if edge {
                [224, 174, 48, 255]
            } else {
                [108, 61, 31, 255]
            }
        } else if (x / 4 + y / 4) % 2 == 0 {
            [232, 220, 174, 255]
        } else {
            [211, 196, 149, 255]
        };
        *pixel = image::Rgba(base);
    }
    tile
}

fn texture_resource_paths(logical: &str) -> Vec<String> {
    let normalized = logical.trim_start_matches('/').replace('\\', "/");
    let mut candidates = vec![format!("assets/minecraft/textures/{normalized}.png")];
    if normalized.starts_with("block/") {
        candidates.push(format!(
            "assets/minecraft/textures/blocks/{}.png",
            normalized.trim_start_matches("block/")
        ));
    }
    if normalized.starts_with("item/") {
        candidates.push(format!(
            "assets/minecraft/textures/items/{}.png",
            normalized.trim_start_matches("item/")
        ));
    }
    candidates
}

fn square_rgba(image: DynamicImage) -> RgbaImage {
    let mut rgba = image.to_rgba8();
    let width = rgba.width();
    let height = rgba.height();
    if width > 0 && height > width && height % width == 0 {
        rgba = image::imageops::crop_imm(&rgba, 0, 0, width, width).to_image();
    }
    rgba
}

fn load_square_rgba_from_archive<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    logical: &str,
) -> Option<RgbaImage> {
    for path in texture_resource_paths(logical) {
        let Ok(mut entry) = archive.by_name(&path) else {
            continue;
        };
        let mut bytes = Vec::new();
        if entry.read_to_end(&mut bytes).is_ok() {
            if let Ok(image) = image::load_from_memory(&bytes) {
                return Some(square_rgba(image));
            }
        }
    }
    None
}

fn item_icon_texture(item_id: &str) -> String {
    let path = match item_id {
        "clock" => "item/clock_00",
        "compass" => "item/compass_00",
        "recovery_compass" => "item/recovery_compass_00",
        "light" => "item/light_00",
        "crossbow" => "item/crossbow_standby",
        "redstone_torch" => "item/custom/redstone_torch",
        "tipped_arrow" => "item/tipped_arrow_base",
        _ => return format!("item/{item_id}"),
    };
    path.to_string()
}

fn item_icon_texture_candidates(item_id: &str) -> Vec<String> {
    let mut candidates = vec![item_icon_texture(item_id)];
    for path in [format!("item/{item_id}"), format!("block/{item_id}")] {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    }
    candidates
}

fn load_bundled_item_icon<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    item_id: &str,
) -> Option<RgbaImage> {
    let mut entry = archive.by_name(&format!("item_icons/{item_id}.png")).ok()?;
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes).ok()?;
    image::load_from_memory(&bytes)
        .ok()
        .map(|image| image.to_rgba8())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaClass {
    Opaque,
    Cutout,
    Translucent,
}

fn format_pair(value: &serde_json::Value, is_max: bool) -> Option<(u32, u32)> {
    match value {
        serde_json::Value::Number(n) => {
            Some((n.as_u64()? as u32, if is_max { u32::MAX } else { 0 }))
        }
        serde_json::Value::Array(a) if !a.is_empty() => Some((
            a.first()?.as_u64()? as u32,
            a.get(1).and_then(|v| v.as_u64()).unwrap_or(0) as u32,
        )),
        _ => None,
    }
}

fn tint_rgb(image: &mut RgbaImage, tint: [f32; 3]) {
    for pixel in image.pixels_mut() {
        for channel in 0..3 {
            pixel[channel] = (pixel[channel] as f32 * tint[channel]).clamp(0.0, 255.0) as u8;
        }
    }
}

fn composite_tinted(base: &mut RgbaImage, overlay: &RgbaImage, tint: [f32; 3]) {
    let width = base.width().min(overlay.width());
    let height = base.height().min(overlay.height());
    for y in 0..height {
        for x in 0..width {
            let over = overlay.get_pixel(x, y);
            let alpha = over[3] as f32 / 255.0;
            let under = base.get_pixel_mut(x, y);
            for channel in 0..3 {
                let top = (over[channel] as f32 * tint[channel]).clamp(0.0, 255.0);
                under[channel] =
                    (top * alpha + under[channel] as f32 * (1.0 - alpha)).clamp(0.0, 255.0) as u8;
            }
            under[3] = 255;
        }
    }
}

fn fallback_tile(path: &str, size: u32) -> RgbaImage {
    let color = match path {
        p if p.contains("lava") => [242, 82, 20, 255],
        p if p.contains("water") => [62, 134, 220, 255],
        p if p.contains("sandstone") => [216, 198, 146, 255],
        p if p.contains("red_sand") => [190, 102, 52, 255],
        p if p.contains("sand") => [226, 210, 158, 255],
        p if p.contains("red_terracotta") => [144, 62, 46, 255],
        p if p.contains("orange_terracotta") => [162, 84, 38, 255],
        p if p.contains("terracotta") => [152, 92, 68, 255],
        p if p.contains("snow") => [244, 248, 255, 255],
        p if p.contains("blue_ice") => [118, 174, 248, 255],
        p if p.contains("packed_ice") => [140, 186, 244, 255],
        p if p.contains("ice") => [155, 205, 250, 235],
        p if p.contains("spruce_log") => [58, 40, 25, 255],
        p if p.contains("birch_log") => [215, 212, 204, 255],
        p if p.contains("acacia_log") => [104, 96, 86, 255],
        p if p.contains("jungle_log") => [84, 68, 36, 255],
        p if p.contains("cherry_log") => [54, 34, 42, 255],
        p if p.contains("dark_oak_log") => [60, 44, 28, 255],
        p if p.contains("leaves") => {
            let base = if path.contains("spruce_leaves") {
                [48, 92, 58]
            } else if path.contains("birch_leaves") {
                [112, 174, 80]
            } else if path.contains("acacia_leaves") {
                [118, 144, 62]
            } else if path.contains("jungle_leaves") {
                [58, 142, 44]
            } else if path.contains("cherry_leaves") {
                [236, 164, 196]
            } else if path.contains("dark_oak_leaves") {
                [58, 96, 42]
            } else {
                [76, 144, 52]
            };
            let mut img = RgbaImage::new(size, size);
            let step = (size / 8).max(1);
            for y in 0..size {
                for x in 0..size {
                    let gx = x / step;
                    let gy = y / step;
                    let cutout = ((gx * 7 + gy * 13) % 5 == 0) && ((gx + gy) % 2 == 1);
                    if !cutout {
                        let shade = if (gx + gy) % 2 == 0 { 0i16 } else { -12i16 };
                        img.put_pixel(
                            x,
                            y,
                            image::Rgba([
                                (base[0] as i16 + shade).clamp(0, 255) as u8,
                                (base[1] as i16 + shade).clamp(0, 255) as u8,
                                (base[2] as i16 + shade).clamp(0, 255) as u8,
                                255,
                            ]),
                        );
                    }
                }
            }
            return img;
        }
        p if p.contains("mud") => [62, 56, 54, 255],
        p if p.contains("clay") => [158, 164, 178, 255],
        p if p.contains("podzol") => [102, 72, 38, 255],
        p if p.contains("moss") => [88, 128, 46, 255],
        p if p.contains("cactus") => [44, 126, 48, 255],
        p if p.contains("coal") => [56, 56, 62, 255],
        p if p.contains("iron") => [186, 154, 134, 255],
        p if p.contains("cobble") => [116, 116, 118, 255],
        p if p.contains("planks") => [164, 126, 76, 255],
        p if p.contains("crafting_table") => [146, 102, 58, 255],
        p if p.contains("torch") => [255, 204, 82, 255],
        p if p.contains("stick") => [138, 98, 52, 255],
        p if p.contains("pickaxe") || p.contains("axe") || p.contains("shovel") => {
            [156, 142, 124, 255]
        }
        p if p.contains("short_grass") || p.contains("tall_grass") || p.contains("fern") => {
            let mut img = RgbaImage::new(size, size);
            for y in 0..size {
                for x in 0..size {
                    let nx = (x as f32 / size as f32) * 16.0;
                    let ny = (y as f32 / size as f32) * 16.0;
                    let blade1 = (nx - 3.0 - (16.0 - ny) * 0.12).abs() < 1.1 && ny > 4.0;
                    let blade2 = (nx - 8.0 + (16.0 - ny) * 0.08).abs() < 1.2 && ny > 2.0;
                    let blade3 = (nx - 12.5 - (16.0 - ny) * 0.10).abs() < 1.1 && ny > 5.0;
                    if blade1 || blade2 || blade3 {
                        let shade: f32 = if ny < 7.0 { 1.15 } else { 0.85 };
                        img.put_pixel(
                            x,
                            y,
                            image::Rgba([
                                (78.0 * shade).min(255.0) as u8,
                                (152.0 * shade).min(255.0) as u8,
                                (46.0 * shade).min(255.0) as u8,
                                255,
                            ]),
                        );
                    }
                }
            }
            return img;
        }
        p if p.contains("poppy") || p.contains("flower_red") => [220, 50, 40, 255],
        p if p.contains("dandelion") || p.contains("flower_yellow") => [240, 210, 40, 255],
        p if p.contains("pink_tulip") => [238, 152, 188, 255],
        p if p.contains("blue_orchid") => [56, 174, 232, 255],
        p if p.contains("dead_bush") => [128, 92, 48, 255],
        _ => {
            return image::imageops::resize(
                &placeholder().to_rgba8(),
                size,
                size,
                image::imageops::FilterType::Nearest,
            );
        }
    };
    let mut img = RgbaImage::new(size, size);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let shade = if (x / 8 + y / 8) % 2 == 0 {
            0i16
        } else {
            -10i16
        };
        *p = image::Rgba([
            (color[0] as i16 + shade).clamp(0, 255) as u8,
            (color[1] as i16 + shade).clamp(0, 255) as u8,
            (color[2] as i16 + shade).clamp(0, 255) as u8,
            color[3],
        ]);
    }
    img
}

fn placeholder() -> DynamicImage {
    let mut image = RgbaImage::new(2, 2);
    for (x, y, p) in image.enumerate_pixels_mut() {
        *p = if (x + y) % 2 == 0 {
            image::Rgba([255, 0, 255, 255])
        } else {
            image::Rgba([24, 24, 24, 255])
        };
    }
    DynamicImage::ImageRgba8(image)
}

#[inline]
fn luma_at(img: &RgbaImage, x: i32, y: i32) -> f32 {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let px = img.get_pixel(x.rem_euclid(w) as u32, y.rem_euclid(h) as u32);
    (0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32) / 255.0
}

/// Generate a tangent-space normal map (RGB) + height map (A) using a Sobel filter
/// on the albedo luminance. Wrapping sampling keeps tile edges seamless.
fn generate_normal_height_tile(tile: &RgbaImage, path: &str) -> RgbaImage {
    let w = tile.width();
    let h = tile.height();
    let mut out = RgbaImage::new(w, h);

    // Gentle relief so 64x64 pixel-art textures don't look overly sharpened
    // or catch harsh specular highlights on matte grass/dirt at night.
    let strength = if path.contains("cobble")
        || path.contains("log")
        || path.contains("ore")
        || path.contains("planks")
    {
        1.05
    } else if path.contains("stone") || path.contains("terracotta") {
        0.60
    } else if path.contains("grass")
        || path.contains("dirt")
        || path.contains("sand")
        || path.contains("podzol")
        || path.contains("moss")
        || path.contains("mud")
        || path.contains("leaves")
    {
        0.34
    } else if path.contains("water") || path.contains("ice") || path.contains("snow") {
        0.22
    } else {
        0.42
    };

    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let tl = luma_at(tile, x - 1, y - 1);
            let tc = luma_at(tile, x, y - 1);
            let tr = luma_at(tile, x + 1, y - 1);
            let ml = luma_at(tile, x - 1, y);
            let mc = luma_at(tile, x, y);
            let mr = luma_at(tile, x + 1, y);
            let bl = luma_at(tile, x - 1, y + 1);
            let bc = luma_at(tile, x, y + 1);
            let br = luma_at(tile, x + 1, y + 1);

            let dx = (tr + 2.0 * mr + br) - (tl + 2.0 * ml + bl);
            let dy = (bl + 2.0 * bc + br) - (tl + 2.0 * tc + tr);

            let nx = -dx * strength;
            let ny = -dy * strength;
            let nz = 1.0f32;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();

            let r = ((nx / len) * 0.5 + 0.5).clamp(0.0, 1.0);
            let g = ((ny / len) * 0.5 + 0.5).clamp(0.0, 1.0);
            let b = ((nz / len) * 0.5 + 0.5).clamp(0.0, 1.0);

            out.put_pixel(
                x as u32,
                y as u32,
                image::Rgba([
                    (r * 255.0) as u8,
                    (g * 255.0) as u8,
                    (b * 255.0) as u8,
                    (mc.clamp(0.0, 1.0) * 255.0) as u8,
                ]),
            );
        }
    }
    out
}

/// Generate an ORM (R = AO, G = Roughness, B = Metallic, A = 255) tile for PBR.
/// True for solid metal/gem blocks that should look polished and reflective
/// in RT/PT (and PBR raster) modes.
fn is_solid_metal_block(path: &str) -> bool {
    const METAL_BLOCKS: [&str; 12] = [
        "gold_block",
        "iron_block",
        "copper_block",
        "netherite_block",
        "emerald_block",
        "diamond_block",
        "lapis_block",
        "redstone_block",
        "raw_iron_block",
        "raw_gold_block",
        "raw_copper_block",
        "iron_bars",
    ];
    METAL_BLOCKS.iter().any(|name| path.contains(name))
}

/// True for ore textures whose flecks should catch torchlight like in the
/// vanilla game (diamonds, metals, redstone and so on).
fn is_glossy_ore(path: &str) -> bool {
    const ORE_NAMES: [&str; 9] = [
        "diamond_ore",
        "emerald_ore",
        "gold_ore",
        "iron_ore",
        "copper_ore",
        "redstone_ore",
        "lapis_ore",
        "coal_ore",
        "amethyst",
    ];
    ORE_NAMES.iter().any(|name| path.contains(name))
}

fn generate_orm_tile(tile: &RgbaImage, path: &str) -> RgbaImage {
    let w = tile.width();
    let h = tile.height();
    let mut out = RgbaImage::new(w, h);

    let (base_rough, base_metal, solid_metal): (f32, f32, bool) = if path.contains("water") {
        (0.06, 0.0, false)
    } else if path.contains("ice") {
        (0.12, 0.0, false)
    } else if is_solid_metal_block(path) {
        // Solid metals: polished and fully metallic so they reflect light.
        (0.22, 1.0, true)
    } else if is_glossy_ore(path) {
        // Ore matrices stay stony, but the bright flecks are glossy and
        // metallic so torchlight glints off them in caves.
        (0.42, 0.9, false)
    } else if path.contains("stone") || path.contains("cobble") || path.contains("coal") {
        (0.80, 0.0, false)
    } else if path.contains("log") || path.contains("planks") || path.contains("crafting_table") {
        (0.82, 0.0, false)
    } else if path.contains("snow") {
        (0.88, 0.0, false)
    } else {
        // Grass, dirt, sand, leaves, foliage — keep matte so night lighting does not look glossy
        (0.96, 0.0, false)
    };

    for y in 0..h {
        for x in 0..w {
            let px = tile.get_pixel(x, y);
            let lum = (0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32) / 255.0;
            // Crevices (darker pixels) get slightly higher roughness & subtle micro-AO
            let ao = (0.80 + 0.20 * lum).clamp(0.60, 1.0);
            let (rough, metal) = if solid_metal {
                ((base_rough + (0.5 - lum) * 0.10).clamp(0.04, 0.99), 1.0)
            } else if base_metal > 0.0 && lum > 0.62 {
                // Bright ore flecks: glossy and strongly metallic.
                ((base_rough - 0.22).clamp(0.04, 0.99), base_metal)
            } else {
                let min_rough = if base_rough >= 0.90 { 0.88 } else { 0.04 };
                (
                    (base_rough + (0.5 - lum) * 0.10).clamp(min_rough, 0.99),
                    0.0,
                )
            };

            out.put_pixel(
                x,
                y,
                image::Rgba([
                    (ao * 255.0) as u8,
                    (rough * 255.0) as u8,
                    (metal * 255.0) as u8,
                    255,
                ]),
            );
        }
    }
    out
}

fn rgba_to_bevy_image(rgba: RgbaImage, images: &mut Assets<Image>) -> Handle<Image> {
    let w = rgba.width().max(1);
    let h = rgba.height().max(1);
    let mut img = Image::new(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        rgba.into_raw(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    img.sampler = ImageSampler::Descriptor(ResourcePack::nearest_sampler());
    images.add(img)
}

fn composite_over(base: &RgbaImage, overlay: &RgbaImage) -> RgbaImage {
    let w = base.width().max(overlay.width());
    let h = base.height().max(overlay.height());
    let mut out = image::imageops::resize(base, w, h, image::imageops::FilterType::Nearest);
    let over = image::imageops::resize(overlay, w, h, image::imageops::FilterType::Nearest);
    for y in 0..h {
        for x in 0..w {
            let fg = over.get_pixel(x, y);
            let bg = out.get_pixel(x, y);
            let fa = fg[3] as f32 / 255.0;
            let ba = bg[3] as f32 / 255.0;
            let oa = fa + ba * (1.0 - fa);
            if oa <= 1e-4 {
                out.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
            } else {
                let blend = |fc: u8, bc: u8| -> u8 {
                    ((fc as f32 * fa + bc as f32 * ba * (1.0 - fa)) / oa).clamp(0.0, 255.0) as u8
                };
                out.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        blend(fg[0], bg[0]),
                        blend(fg[1], bg[1]),
                        blend(fg[2], bg[2]),
                        (oa * 255.0).clamp(0.0, 255.0) as u8,
                    ]),
                );
            }
        }
    }
    out
}

fn fallback_heart_rgba(fill_mode: u8) -> RgbaImage {
    const PATTERN: [&str; 9] = [
        ".OO...OO.",
        "ORRO.ORRO",
        "ORRRRRRRO",
        "ORRRRRRRO",
        "ORRRRRRRO",
        ".ORRRRRO.",
        "..ORRRO..",
        "...ORO...",
        "....O....",
    ];
    let mut img = RgbaImage::new(36, 36);
    for (py, row) in PATTERN.iter().enumerate() {
        for (px, ch) in row.chars().enumerate() {
            let rgba = match ch {
                'O' => [20, 12, 16, 255],
                'R' => {
                    let filled = fill_mode == 2 || (fill_mode == 1 && px <= 4);
                    if !filled {
                        [46, 36, 38, 220]
                    } else if px == 2 && py == 2 {
                        [255, 210, 210, 255]
                    } else {
                        [224, 34, 34, 255]
                    }
                }
                _ => [0, 0, 0, 0],
            };
            for sy in 0..4u32 {
                for sx in 0..4u32 {
                    img.put_pixel(px as u32 * 4 + sx, py as u32 * 4 + sy, image::Rgba(rgba));
                }
            }
        }
    }
    img
}

fn fallback_food_rgba(fill_mode: u8) -> RgbaImage {
    const PATTERN: [&str; 9] = [
        "....OOOO.",
        "...OMMMMO",
        "..OMMMMMO",
        ".OMMMMMMO",
        ".OMMMMMO.",
        ".OMMMOO..",
        "..OOOB...",
        "..OBB....",
        ".BB......",
    ];
    let mut img = RgbaImage::new(36, 36);
    for (py, row) in PATTERN.iter().enumerate() {
        for (px, ch) in row.chars().enumerate() {
            let rgba = match ch {
                'O' => [28, 18, 12, 255],
                'B' => [216, 200, 178, 255],
                'M' => {
                    let filled = fill_mode == 2 || (fill_mode == 1 && px >= 4);
                    if !filled {
                        [52, 42, 34, 220]
                    } else if py == 2 && px == 4 {
                        [226, 152, 92, 255]
                    } else {
                        [182, 102, 48, 255]
                    }
                }
                _ => [0, 0, 0, 0],
            };
            for sy in 0..4u32 {
                for sx in 0..4u32 {
                    img.put_pixel(px as u32 * 4 + sx, py as u32 * 4 + sy, image::Rgba(rgba));
                }
            }
        }
    }
    img
}

fn fallback_xp_rgba(filled: bool) -> RgbaImage {
    let w = 364u32;
    let h = 10u32;
    let mut img = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let border = x == 0 || y == 0 || x == w - 1 || y == h - 1;
            let px = if border {
                [18, 26, 18, 240]
            } else if filled {
                if y <= 3 {
                    [168, 248, 88, 255]
                } else {
                    [102, 212, 46, 255]
                }
            } else {
                [26, 36, 26, 200]
            };
            img.put_pixel(x, y, image::Rgba(px));
        }
    }
    img
}

fn fallback_destroy_stage_rgba(stage: usize, size: u32) -> RgbaImage {
    const CRACKS: &[&[(i32, i32, i32, i32)]] = &[
        &[(7, 7, 9, 8)],
        &[(8, 8, 5, 6), (8, 8, 11, 10)],
        &[(7, 7, 4, 4), (9, 8, 12, 11)],
        &[(8, 7, 6, 3), (8, 9, 10, 13), (5, 6, 3, 9)],
        &[(7, 8, 2, 10), (10, 10, 14, 12), (9, 6, 13, 3)],
        &[(6, 3, 2, 2), (10, 13, 14, 15), (6, 10, 4, 14)],
        &[(12, 11, 15, 7), (4, 4, 1, 6), (11, 5, 15, 1)],
        &[(4, 14, 1, 15), (7, 4, 9, 1), (13, 9, 15, 14)],
        &[(2, 6, 0, 3), (3, 12, 0, 13), (9, 12, 6, 15)],
        &[
            (1, 1, 5, 2),
            (12, 2, 15, 5),
            (5, 13, 11, 15),
            (14, 13, 15, 15),
        ],
    ];

    let mut base = RgbaImage::new(16, 16);
    let max_stage = stage.min(CRACKS.len() - 1);
    for (s, segs) in CRACKS.iter().take(max_stage + 1).enumerate() {
        let alpha = if s == max_stage { 220 } else { 245 };
        for &(x0, y0, x1, y1) in *segs {
            let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let px = (x0 as f32 + (x1 - x0) as f32 * t).round() as i32;
                let py = (y0 as f32 + (y1 - y0) as f32 * t).round() as i32;
                if (0..16).contains(&px) && (0..16).contains(&py) {
                    base.put_pixel(px as u32, py as u32, image::Rgba([28, 28, 28, alpha]));
                }
            }
        }
    }
    if size == 16 {
        base
    } else {
        image::imageops::resize(&base, size, size, image::imageops::FilterType::Nearest)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        decode_loaded_texture, item_icon_texture, load_bundled_item_icon, BUNDLED_CREATIVE_ICONS,
        LEGACY_TEXTURE_COUNT,
    };
    use image::{DynamicImage, Rgba, RgbaImage};
    use std::io::{Cursor, Read};

    #[test]
    fn material_mips_keep_tile_boundaries_and_compress_all_levels() {
        use super::*;

        let source = RgbaImage::from_fn(16, 8, |x, _| {
            image::Rgba(if x < 8 { [0, 0, 0, 255] } else { [255; 4] })
        });
        let mut atlas = Image::new(
            Extent3d { width: 16, height: 8, depth_or_array_layers: 1 },
            TextureDimension::D2,
            source.into_raw(),
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::default(),
        );
        add_material_atlas_mips(&mut atlas, 8);
        assert_eq!(atlas.texture_descriptor.mip_level_count, 2);
        let mip = &atlas.data.as_ref().unwrap()[16 * 8 * 4..];
        for row in mip.chunks_exact(32) {
            assert_eq!(row[..16], [0, 0, 0, 255].repeat(4));
            assert_eq!(row[16..], [255; 16]);
        }
        assert_eq!(compress_image_bc7(&mut atlas, false), 1);
        assert_eq!(atlas.data.unwrap().len(), (4 * 2 + 2) * 16);
    }

    #[test]
    fn animated_and_component_textures_resolve_to_one_icon_per_item() {
        assert_eq!(item_icon_texture("clock"), "item/clock_00");
        assert_eq!(item_icon_texture("compass"), "item/compass_00");
        assert_eq!(
            item_icon_texture("recovery_compass"),
            "item/recovery_compass_00"
        );
        assert_eq!(item_icon_texture("light"), "item/light_00");
        assert_eq!(item_icon_texture("crossbow"), "item/crossbow_standby");
        assert_eq!(item_icon_texture("tipped_arrow"), "item/tipped_arrow_base");
        assert_eq!(
            item_icon_texture("redstone_torch"),
            "item/custom/redstone_torch"
        );
    }

    #[test]
    fn bundled_offline_icon_archive_covers_the_complete_creative_catalog() {
        let mut archive =
            zip::ZipArchive::new(std::io::Cursor::new(BUNDLED_CREATIVE_ICONS)).unwrap();
        let items = crate::inventory_crafting::all_creative_items();
        assert_eq!(items.len(), 1661);
        for &item_id in items {
            let icon = load_bundled_item_icon(&mut archive, item_id)
                .unwrap_or_else(|| panic!("missing bundled Creative icon for {item_id}"));
            assert_eq!(
                (icon.width(), icon.height()),
                (64, 64),
                "wrong icon size for {item_id}"
            );
        }

        let mut manifest_file = archive.by_name("manifest.json").unwrap();
        let mut manifest = String::new();
        manifest_file.read_to_string(&mut manifest).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
        assert_eq!(manifest["minecraft_version"].as_str(), Some("Java 26.3"));
        assert_eq!(manifest["item_count"].as_u64(), Some(items.len() as u64));
    }

    #[test]
    fn timing_summary_encodes_total_and_uniform_flag() {
        use super::{animation_timing_summary, encoded_animation_frame_ticks};

        assert_eq!(animation_timing_summary([3, 7, 3].into_iter()), [13, 0, 0, 0]);
        assert_eq!(animation_timing_summary([3, 3, 3].into_iter()), [9, 0, 0, 1]);
        let full = animation_timing_summary(std::iter::repeat_n(u16::MAX, 255));
        assert_eq!(u32::from_le_bytes([full[0], full[1], full[2], 0]), 255 * 65535);
        assert_eq!(full[3], 1);
        assert_eq!(encoded_animation_frame_ticks(0), 1);
        assert_eq!(encoded_animation_frame_ticks(u32::MAX), u16::MAX);
    }

    #[test]
    fn animation_metadata_keeps_per_frame_durations_and_interpolation() {
        let mut source = RgbaImage::new(2, 4);
        source.put_pixel(0, 0, Rgba([10, 20, 30, 255]));
        source.put_pixel(0, 2, Rgba([40, 50, 60, 255]));
        let mut encoded = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(source)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let metadata = br#"{
            "animation": {
                "frametime": 3,
                "frames": [0, {"index": 1, "time": 7}, 0],
                "interpolate": true
            }
        }"#;

        let loaded = decode_loaded_texture(&encoded.into_inner(), Some(metadata)).unwrap();
        let animation = loaded.animation.unwrap();
        assert_eq!(animation.frames.len(), 3);
        assert_eq!(animation.frames[0].frame_time_ticks, 3);
        assert_eq!(animation.frames[1].frame_time_ticks, 7);
        assert_eq!(animation.frames[2].frame_time_ticks, 3);
        assert!(animation.interpolate);
        assert_eq!(
            animation.frames[0].image.get_pixel(0, 0).0,
            [10, 20, 30, 255]
        );
        assert_eq!(
            animation.frames[1].image.get_pixel(0, 0).0,
            [40, 50, 60, 255]
        );
    }

    #[test]
    fn expanded_block_atlas_fits_base_slots_and_book_texture() {
        let texture_count = LEGACY_TEXTURE_COUNT + crate::world::GENERATED_BLOCKS.len();
        assert_eq!(texture_count, 1143);
        assert_eq!(super::ATLAS_COLS, 44);
        assert!(texture_count + 3 <= (super::ATLAS_COLS * super::ATLAS_COLS) as usize);
        assert_eq!(super::BLOCK_ATLAS_TILE_SIZE, 64);
    }
}

/// Convert LabPBR / SeusPBR `_s` channels into the renderer's linear material maps:
/// `(roughness, metallic, dielectric_f0, emission)`.
fn decode_pbr_specular(p: [u8; 4], lab: bool) -> (u8, u8, u8, u8) {
    let roughness = 255 - p[0];
    if lab {
        (
            roughness,
            if p[1] >= 230 { 255 } else { 0 },
            if p[1] < 230 { p[1] } else { 10 },
            if p[3] == 255 { 0 } else { p[3] },
        )
    } else {
        (roughness, p[1], 10, p[2])
    }
}

#[cfg(test)]
mod pbr_format_tests {
    use super::decode_pbr_specular;

    #[test]
    fn lab_dielectric_keeps_f0_and_ignores_opaque_alpha() {
        assert_eq!(
            decode_pbr_specular([200, 229, 120, 255], true),
            (55, 0, 229, 0)
        );
    }

    #[test]
    fn lab_metal_threshold_and_emission() {
        assert_eq!(
            decode_pbr_specular([255, 230, 0, 254], true),
            (0, 255, 10, 254)
        );
    }

    #[test]
    fn seus_reads_metal_and_emission_from_different_channels() {
        assert_eq!(
            decode_pbr_specular([64, 128, 192, 255], false),
            (191, 128, 10, 192)
        );
    }
}
