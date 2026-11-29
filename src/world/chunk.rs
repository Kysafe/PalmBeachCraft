use bevy::platform::collections::{HashMap, HashSet};
use std::collections::BTreeMap;

use super::super::modding::BlockDef;

pub const W: usize = 16;
pub const H: usize = 128;
pub const D: usize = 16;
pub const SEA_LEVEL: usize = 58;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Biome {
    Plains,
    Forest,
    BirchForest,
    Desert,
    SnowyTaiga,
    Mountains,
}

impl Biome {
    pub fn name(self) -> &'static str {
        match self {
            Self::Plains => "Plains",
            Self::Forest => "Oak Forest",
            Self::BirchForest => "Birch Forest",
            Self::Desert => "Desert",
            Self::SnowyTaiga => "Snowy Taiga",
            Self::Mountains => "Mountains",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Block(pub u16);

impl Block {
    pub const AIR: Self = Self(0);
    pub const GRASS: Self = Self(1);
    pub const DIRT: Self = Self(2);
    pub const STONE: Self = Self(3);
    pub const WATER: Self = Self(4);
    pub const LOG: Self = Self(5);
    pub const LEAVES: Self = Self(6);
    pub const SAND: Self = Self(7);
    pub const SANDSTONE: Self = Self(8);
    pub const SNOW: Self = Self(9);
    pub const ICE: Self = Self(10);
    pub const SPRUCE_LOG: Self = Self(11);
    pub const SPRUCE_LEAVES: Self = Self(12);
    pub const BIRCH_LOG: Self = Self(13);
    pub const BIRCH_LEAVES: Self = Self(14);
    pub const CACTUS: Self = Self(15);
    pub const COAL_ORE: Self = Self(16);
    pub const IRON_ORE: Self = Self(17);
    pub const COBBLESTONE: Self = Self(18);
    pub const OAK_PLANKS: Self = Self(19);
    pub const CRAFTING_TABLE: Self = Self(20);
    pub const TORCH: Self = Self(21);
    pub const DIAMOND_ORE: Self = Self(22);
    // Decoration blocks (non-solid, cross-quad or flat geometry)
    pub const TALL_GRASS: Self = Self(23);
    pub const FLOWER_RED: Self = Self(24);
    pub const FLOWER_YELLOW: Self = Self(25);
    pub const BUSH: Self = Self(26);
    pub const PEBBLES: Self = Self(27);
    pub const SMALL_ROCK: Self = Self(28);

    pub fn solid(self) -> bool {
        !matches!(self.0, 0 | 4 | 21 | 23 | 24 | 25 | 26 | 27 | 28)
    }

    pub fn is_opaque(self) -> bool {
        !matches!(self.0, 0 | 4 | 10 | 15 | 21 | 23 | 24 | 25 | 26 | 27 | 28)
    }

    pub fn is_translucent(self) -> bool {
        matches!(self.0, 4 | 10)
    }

    pub fn targetable(self) -> bool {
        !matches!(self.0, 0 | 4)
    }

    pub fn is_decoration(self) -> bool {
        matches!(self.0, 23 | 24 | 25 | 26 | 27 | 28)
    }

    pub fn hardness(self) -> f32 {
        match self {
            Self::LEAVES | Self::SPRUCE_LEAVES | Self::BIRCH_LEAVES | Self::SNOW | Self::TORCH => {
                0.25
            }
            Self::TALL_GRASS
            | Self::FLOWER_RED
            | Self::FLOWER_YELLOW
            | Self::BUSH
            | Self::PEBBLES
            | Self::SMALL_ROCK => 0.0,
            Self::GRASS | Self::DIRT | Self::SAND | Self::CACTUS => 0.45,
            Self::ICE => 0.5,
            Self::LOG
            | Self::SPRUCE_LOG
            | Self::BIRCH_LOG
            | Self::OAK_PLANKS
            | Self::CRAFTING_TABLE => 0.85,
            Self::SANDSTONE | Self::COBBLESTONE | Self::STONE => 1.4,
            Self::COAL_ORE => 1.6,
            Self::IRON_ORE => 2.0,
            Self::DIAMOND_ORE => 2.4,
            _ => 1.0,
        }
    }

    pub fn is_stone_like(self) -> bool {
        matches!(
            self,
            Self::STONE
                | Self::COBBLESTONE
                | Self::SANDSTONE
                | Self::COAL_ORE
                | Self::IRON_ORE
                | Self::DIAMOND_ORE
        )
    }

    pub fn is_wood_like(self) -> bool {
        matches!(
            self,
            Self::LOG
                | Self::SPRUCE_LOG
                | Self::BIRCH_LOG
                | Self::OAK_PLANKS
                | Self::CRAFTING_TABLE
        )
    }

    pub fn is_dirt_like(self) -> bool {
        matches!(self, Self::GRASS | Self::DIRT | Self::SAND | Self::SNOW)
    }

    pub fn drop_item(self) -> Option<&'static str> {
        match self {
            Self::GRASS => Some("dirt"),
            Self::DIRT => Some("dirt"),
            Self::STONE => Some("cobblestone"),
            Self::COBBLESTONE => Some("cobblestone"),
            Self::LOG => Some("oak_log"),
            Self::SPRUCE_LOG => Some("spruce_log"),
            Self::BIRCH_LOG => Some("birch_log"),
            Self::LEAVES => None,
            Self::SPRUCE_LEAVES => None,
            Self::BIRCH_LEAVES => None,
            Self::SAND => Some("sand"),
            Self::SANDSTONE => Some("sandstone"),
            Self::SNOW => Some("snow"),
            Self::ICE => Some("ice"),
            Self::CACTUS => Some("cactus"),
            Self::COAL_ORE => Some("coal"),
            Self::IRON_ORE => Some("raw_iron"),
            Self::DIAMOND_ORE => Some("diamond"),
            Self::OAK_PLANKS => Some("oak_planks"),
            Self::CRAFTING_TABLE => Some("crafting_table"),
            Self::TORCH => Some("torch"),
            _ => None,
        }
    }

    pub fn from_item_id(id: &str) -> Option<Self> {
        match id {
            "grass_block" => Some(Self::GRASS),
            "dirt" => Some(Self::DIRT),
            "stone" => Some(Self::STONE),
            "cobblestone" => Some(Self::COBBLESTONE),
            "oak_log" => Some(Self::LOG),
            "spruce_log" => Some(Self::SPRUCE_LOG),
            "birch_log" => Some(Self::BIRCH_LOG),
            "oak_leaves" => Some(Self::LEAVES),
            "spruce_leaves" => Some(Self::SPRUCE_LEAVES),
            "birch_leaves" => Some(Self::BIRCH_LEAVES),
            "sand" => Some(Self::SAND),
            "sandstone" => Some(Self::SANDSTONE),
            "snow" => Some(Self::SNOW),
            "ice" => Some(Self::ICE),
            "cactus" => Some(Self::CACTUS),
            "coal_ore" => Some(Self::COAL_ORE),
            "iron_ore" => Some(Self::IRON_ORE),
            "diamond_ore" => Some(Self::DIAMOND_ORE),
            "oak_planks" => Some(Self::OAK_PLANKS),
            "crafting_table" => Some(Self::CRAFTING_TABLE),
            "torch" => Some(Self::TORCH),
            "tall_grass" => Some(Self::TALL_GRASS),
            "flower_red" => Some(Self::FLOWER_RED),
            "flower_yellow" => Some(Self::FLOWER_YELLOW),
            "bush" => Some(Self::BUSH),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct ChunkData {
    pub cx: i32,
    pub cz: i32,
    pub blocks: Vec<Block>,
    pub sky: Vec<u8>,
    pub block_light: Vec<u8>,
}

impl ChunkData {
    pub fn new(cx: i32, cz: i32) -> Self {
        let volume = W * H * D;
        Self {
            cx,
            cz,
            blocks: vec![Block::AIR; volume],
            sky: vec![0; volume],
            block_light: vec![0; volume],
        }
    }

    pub fn idx(x: usize, y: usize, z: usize) -> usize {
        (y * D + z) * W + x
    }

    pub fn get(&self, x: i32, y: i32, z: i32) -> Block {
        if x < 0 || y < 0 || z < 0 || x >= W as i32 || y >= H as i32 || z >= D as i32 {
            return Block::AIR;
        }
        self.blocks[Self::idx(x as usize, y as usize, z as usize)]
    }

    pub fn set(&mut self, x: usize, y: usize, z: usize, block: Block) {
        self.blocks[Self::idx(x, y, z)] = block;
    }
}

#[derive(bevy::prelude::Resource)]
pub struct VoxelWorld {
    pub seed: u64,
    pub loaded: HashMap<(i32, i32), ChunkData>,
    pub custom_blocks: BTreeMap<String, BlockDef>,
    pub dirty_chunks: HashSet<(i32, i32)>,
}

impl VoxelWorld {
    pub fn new(seed: u64, custom_blocks: BTreeMap<String, BlockDef>) -> Self {
        Self {
            seed,
            loaded: HashMap::new(),
            custom_blocks,
            dirty_chunks: HashSet::new(),
        }
    }

    fn climate_at(&self, world_x: i32, world_z: i32) -> (Biome, f32, f32, f32) {
        let temp = value_noise(world_x, world_z, 210.0, self.seed ^ 0x1111_2222);
        let moist = value_noise(world_x, world_z, 190.0, self.seed ^ 0x3333_4444);
        let ridge = value_noise(world_x, world_z, 145.0, self.seed ^ 0x5555_6666);

        let biome = if ridge > 0.72 {
            Biome::Mountains
        } else if temp > 0.62 && moist < 0.46 {
            Biome::Desert
        } else if temp < 0.34 {
            Biome::SnowyTaiga
        } else if moist > 0.62 {
            Biome::Forest
        } else if moist > 0.48 {
            Biome::BirchForest
        } else {
            Biome::Plains
        };
        (biome, temp, moist, ridge)
    }

    pub fn biome_at(&self, world_x: i32, world_z: i32) -> Biome {
        self.climate_at(world_x, world_z).0
    }

    pub fn is_chunk_loaded(&self, world_x: i32, world_z: i32) -> bool {
        let cx = world_x.div_euclid(W as i32);
        let cz = world_z.div_euclid(D as i32);
        self.loaded.contains_key(&(cx, cz))
    }

    pub fn terrain_height_at(&self, world_x: i32, world_z: i32) -> usize {
        let (_, temp, moist, ridge) = self.climate_at(world_x, world_z);
        let base_fbm = fbm(world_x, world_z, self.seed);

        let t_birch = smooth_range(0.42, 0.54, moist);
        let t_forest = smooth_range(0.58, 0.68, moist);
        let base_moist = lerp(lerp(62.0, 63.5, t_birch), 64.0, t_forest);
        let amp_moist = lerp(lerp(7.0, 10.5, t_birch), 13.0, t_forest);

        let w_desert = smooth_range(0.55, 0.67, temp) * (1.0 - smooth_range(0.40, 0.52, moist));
        let base_warm = lerp(base_moist, 63.0, w_desert);
        let amp_warm = lerp(amp_moist, 8.0, w_desert);

        let w_snow = 1.0 - smooth_range(0.28, 0.40, temp);
        let base_land = lerp(base_warm, 65.0, w_snow);
        let amp_land = lerp(amp_warm, 12.0, w_snow);

        let w_mtn = smooth_range(0.60, 0.76, ridge);
        let base_h = lerp(base_land, 66.0, w_mtn);
        let amp = lerp(amp_land, 14.0, w_mtn);
        let peak = smooth_range(0.64, 0.98, ridge);

        let height_f = base_h + base_fbm * amp + peak * 26.0;
        (height_f as usize).clamp(4, H - 10)
    }

    pub fn block_at_world(&self, x: i32, y: i32, z: i32) -> Block {
        if y < 0 {
            return Block::STONE;
        }
        if y >= H as i32 {
            return Block::AIR;
        }
        let cx = x.div_euclid(W as i32);
        let cz = z.div_euclid(D as i32);
        let local_x = x.rem_euclid(W as i32);
        let local_z = z.rem_euclid(D as i32);
        self.loaded
            .get(&(cx, cz))
            .map(|chunk| chunk.get(local_x, y, local_z))
            .unwrap_or(Block::AIR)
    }

    pub fn set_block_world(&mut self, x: i32, y: i32, z: i32, block: Block) -> bool {
        if y < 0 || y >= H as i32 {
            return false;
        }
        let cx = x.div_euclid(W as i32);
        let cz = z.div_euclid(D as i32);
        let local_x = x.rem_euclid(W as i32) as usize;
        let local_z = z.rem_euclid(D as i32) as usize;
        let Some(chunk) = self.loaded.get_mut(&(cx, cz)) else {
            return false;
        };
        chunk.set(local_x, y as usize, local_z, block);

        self.dirty_chunks.insert((cx, cz));
        true
    }

    pub fn generate_chunk(&self, cx: i32, cz: i32) -> ChunkData {
        let mut chunk = ChunkData::new(cx, cz);

        for x in 0..W {
            for z in 0..D {
                let world_x = cx * W as i32 + x as i32;
                let world_z = cz * D as i32 + z as i32;
                let biome = self.biome_at(world_x, world_z);
                let height = self.terrain_height_at(world_x, world_z);
                let surface_y = height.min(H - 1);

                for y in 0..=surface_y {
                    let block = if y == surface_y {
                        match biome {
                            Biome::Desert => Block::SAND,
                            Biome::SnowyTaiga => Block::SNOW,
                            Biome::Mountains if surface_y >= 84 => Block::SNOW,
                            Biome::Mountains if surface_y >= 76 => Block::STONE,
                            _ if surface_y <= SEA_LEVEL + 1 => Block::SAND,
                            _ => Block::GRASS,
                        }
                    } else if y + 4 >= surface_y {
                        match biome {
                            Biome::Desert => {
                                if y + 2 >= surface_y {
                                    Block::SAND
                                } else {
                                    Block::SANDSTONE
                                }
                            }
                            Biome::Mountains if surface_y >= 76 => Block::STONE,
                            _ if surface_y <= SEA_LEVEL + 1 => Block::SAND,
                            _ => Block::DIRT,
                        }
                    } else {
                        let ore_hash =
                            hash(world_x as i64, y as i64, world_z as i64, self.seed ^ 0x7777);
                        if y < 22 && ore_hash % 199 == 0 {
                            Block::DIAMOND_ORE
                        } else if y < 52 && ore_hash % 97 == 0 {
                            Block::IRON_ORE
                        } else if y < 68 && ore_hash % 61 == 0 {
                            Block::COAL_ORE
                        } else {
                            Block::STONE
                        }
                    };
                    chunk.set(x, y, z, block);
                }

                for y in (height + 1)..=SEA_LEVEL {
                    if y < H {
                        let water_block = if biome == Biome::SnowyTaiga && y == SEA_LEVEL {
                            Block::ICE
                        } else {
                            Block::WATER
                        };
                        chunk.set(x, y, z, water_block);
                    }
                }

                for y in 1..height.saturating_sub(4) {
                    let cave_hash = hash(world_x as i64, y as i64, world_z as i64, self.seed);
                    if cave_hash % 181 == 0 {
                        chunk.set(x, y, z, Block::AIR);
                    }
                }

                // Surface features: trees and cacti
                let feat_hash = hash(world_x as i64, 0, world_z as i64, self.seed);
                if height > SEA_LEVEL
                    && height + 8 < H
                    && x >= 3
                    && x < W - 3
                    && z >= 3
                    && z < D - 3
                    && chunk.get(x as i32, height as i32 + 1, z as i32) == Block::AIR
                {
                    match biome {
                        Biome::Desert => {
                            if feat_hash % 19 == 0 {
                                let has_adjacent_cactus = [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)]
                                    .into_iter()
                                    .any(|(dx, dz)| {
                                        let nx = (x as i32 + dx) as usize;
                                        let nz = (z as i32 + dz) as usize;
                                        (1..=3).any(|dy| {
                                            chunk.get(nx as i32, (height + dy) as i32, nz as i32)
                                                == Block::CACTUS
                                        })
                                    });
                                if !has_adjacent_cactus {
                                    let cactus_h = 2 + (feat_hash % 2) as usize;
                                    for dy in 1..=cactus_h {
                                        chunk.set(x, height + dy, z, Block::CACTUS);
                                    }
                                }
                            }
                        }
                        Biome::SnowyTaiga => {
                            if feat_hash % 53 == 0 && !has_nearby_tree(&chunk, x, height, z) {
                                place_spruce_tree(&mut chunk, x, height, z);
                            }
                        }
                        Biome::Forest => {
                            if feat_hash % 47 == 0 && !has_nearby_tree(&chunk, x, height, z) {
                                place_leaf_tree(
                                    &mut chunk,
                                    x,
                                    height,
                                    z,
                                    Block::LOG,
                                    Block::LEAVES,
                                );
                            }
                        }
                        Biome::BirchForest => {
                            if feat_hash % 53 == 0 && !has_nearby_tree(&chunk, x, height, z) {
                                place_leaf_tree(
                                    &mut chunk,
                                    x,
                                    height,
                                    z,
                                    Block::BIRCH_LOG,
                                    Block::BIRCH_LEAVES,
                                );
                            }
                        }
                        Biome::Plains => {
                            if feat_hash % 193 == 0 && !has_nearby_tree(&chunk, x, height, z) {
                                place_leaf_tree(
                                    &mut chunk,
                                    x,
                                    height,
                                    z,
                                    Block::LOG,
                                    Block::LEAVES,
                                );
                            }
                        }
                        Biome::Mountains => {
                            if height < 76
                                && feat_hash % 127 == 0
                                && !has_nearby_tree(&chunk, x, height, z)
                            {
                                place_spruce_tree(&mut chunk, x, height, z);
                            }
                        }
                    }
                }

                // Surface decorations — placed on top of the surface block if it's air above
                let deco_hash = hash(world_x as i64, 1, world_z as i64, self.seed ^ 0xDEC0_1234);
                if height > SEA_LEVEL
                    && height + 1 < H
                    && chunk.get(x as i32, height as i32 + 1, z as i32) == Block::AIR
                {
                    place_decoration(&mut chunk, biome, x, height, z, feat_hash, deco_hash);
                }
            }
        }

        crate::lighting::compute_chunk_light(&mut chunk);
        chunk
    }
}

fn has_nearby_tree(chunk: &ChunkData, x: usize, height: usize, z: usize) -> bool {
    let y0 = height.saturating_sub(2) as i32;
    let y1 = (height + 4).min(H - 1) as i32;
    for dx in -2i32..=2 {
        for dz in -2i32..=2 {
            for y in y0..=y1 {
                let b = chunk.get(x as i32 + dx, y, z as i32 + dz);
                if matches!(b, Block::LOG | Block::SPRUCE_LOG | Block::BIRCH_LOG) {
                    return true;
                }
            }
        }
    }
    false
}

fn place_leaf_tree(
    chunk: &mut ChunkData,
    x: usize,
    height: usize,
    z: usize,
    log: Block,
    leaves: Block,
) {
    for y in (height + 1)..(height + 5) {
        chunk.set(x, y, z, log);
    }
    for dy in 3usize..=6 {
        let radius: i32 = if dy <= 4 { 2 } else { 1 };
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                let corner = dx.abs() == radius && dz.abs() == radius;
                if dy == 3 && corner {
                    continue;
                }
                if dy == 4 && corner && (dx + dz + x as i32 + z as i32) % 2 == 0 {
                    continue;
                }
                if dy == 6 && dx.abs() + dz.abs() > 1 {
                    continue;
                }
                let leaf_x = x as i32 + dx;
                let leaf_z = z as i32 + dz;
                let leaf_y = height + dy;
                if leaf_x >= 0
                    && leaf_x < W as i32
                    && leaf_z >= 0
                    && leaf_z < D as i32
                    && leaf_y < H
                {
                    if chunk.get(leaf_x, leaf_y as i32, leaf_z) == Block::AIR {
                        chunk.set(leaf_x as usize, leaf_y, leaf_z as usize, leaves);
                    }
                }
            }
        }
    }
}

fn place_spruce_tree(chunk: &mut ChunkData, x: usize, height: usize, z: usize) {
    for y in (height + 1)..=(height + 6) {
        chunk.set(x, y, z, Block::SPRUCE_LOG);
    }
    for dy in 2usize..=7 {
        let radius = match dy {
            2 | 3 => 2i32,
            4 | 5 => 1i32,
            _ => 0i32,
        };
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                if dx.abs() + dz.abs() > radius + 1 {
                    continue;
                }
                let leaf_x = x as i32 + dx;
                let leaf_z = z as i32 + dz;
                let leaf_y = height + dy;
                if leaf_x >= 0
                    && leaf_x < W as i32
                    && leaf_z >= 0
                    && leaf_z < D as i32
                    && leaf_y < H
                {
                    if chunk.get(leaf_x, leaf_y as i32, leaf_z) == Block::AIR {
                        chunk.set(
                            leaf_x as usize,
                            leaf_y,
                            leaf_z as usize,
                            Block::SPRUCE_LEAVES,
                        );
                    }
                }
            }
        }
    }
}

/// Place surface decoration blocks deterministically based on biome and hashes.
fn place_decoration(
    chunk: &mut ChunkData,
    biome: Biome,
    x: usize,
    height: usize,
    z: usize,
    feat_hash: u64,
    deco_hash: u64,
) {
    let surface = chunk.get(x as i32, height as i32, z as i32);
    let is_grassy = matches!(surface, Block::GRASS);
    let is_sandy = matches!(surface, Block::SAND | Block::SANDSTONE);
    let is_snowy = matches!(surface, Block::SNOW);
    let is_stony = surface.is_stone_like();
    let dy = height + 1;
    if dy >= H {
        return;
    }

    match biome {
        Biome::Plains => {
            if is_grassy {
                match deco_hash % 180 {
                    0..=28 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    29..=32 => chunk.set(x, dy, z, Block::FLOWER_RED),
                    33..=36 => chunk.set(x, dy, z, Block::FLOWER_YELLOW),
                    37 => chunk.set(x, dy, z, Block::PEBBLES),
                    _ => {}
                }
            }
        }
        Biome::Forest => {
            if is_grassy {
                match deco_hash % 180 {
                    0..=30 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    31..=34 => chunk.set(x, dy, z, Block::FLOWER_RED),
                    35..=38 => chunk.set(x, dy, z, Block::FLOWER_YELLOW),
                    39..=44 => chunk.set(x, dy, z, Block::BUSH),
                    45 => chunk.set(x, dy, z, Block::PEBBLES),
                    _ => {}
                }
            }
        }
        Biome::BirchForest => {
            if is_grassy {
                match deco_hash % 180 {
                    0..=26 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    27..=31 => chunk.set(x, dy, z, Block::FLOWER_YELLOW),
                    32..=36 => chunk.set(x, dy, z, Block::BUSH),
                    37 => chunk.set(x, dy, z, Block::PEBBLES),
                    _ => {}
                }
            }
        }
        Biome::Desert => {
            if is_sandy {
                match deco_hash % 240 {
                    0 => chunk.set(x, dy, z, Block::PEBBLES),
                    1 => chunk.set(x, dy, z, Block::SMALL_ROCK),
                    _ => {}
                }
            }
        }
        Biome::SnowyTaiga => {
            if is_snowy || is_grassy {
                match deco_hash % 160 {
                    0..=8 => chunk.set(x, dy, z, Block::BUSH),
                    9 => chunk.set(x, dy, z, Block::SMALL_ROCK),
                    _ => {}
                }
            }
        }
        Biome::Mountains => {
            if is_stony || is_grassy || is_snowy {
                match deco_hash % 110 {
                    0..=2 => chunk.set(x, dy, z, Block::SMALL_ROCK),
                    3..=4 => chunk.set(x, dy, z, Block::PEBBLES),
                    _ => {}
                }
            }
        }
    }
    let _ = feat_hash;
}

fn hash(x: i64, y: i64, z: i64, seed: u64) -> u64 {
    let mut value = (x as u64).wrapping_mul(0x9E3779B185EBCA87)
        ^ (y as u64).wrapping_mul(0xC2B2AE3D27D4EB4F)
        ^ (z as u64).wrapping_mul(0x165667B19E3779F9)
        ^ seed;
    value ^= value >> 30;
    value = value.wrapping_mul(0xBF58476D1CE4E5B9);
    value ^= value >> 27;
    value = value.wrapping_mul(0x94D049BB133111EB);
    value ^ (value >> 31)
}

fn fbm(x: i32, z: i32, seed: u64) -> f32 {
    let broad = value_noise(x, z, 64.0, seed);
    let detail = value_noise(x, z, 24.0, seed ^ 0x9E37_79B9);
    ((broad * 0.68 + detail * 0.32) * 2.0) - 1.0
}

fn value_noise(x: i32, z: i32, scale: f32, seed: u64) -> f32 {
    let fx = x as f32 / scale;
    let fz = z as f32 / scale;
    let x0 = fx.floor() as i64;
    let z0 = fz.floor() as i64;
    let tx = smooth(fx - x0 as f32);
    let tz = smooth(fz - z0 as f32);
    let a = noise_corner(x0, z0, seed);
    let b = noise_corner(x0 + 1, z0, seed);
    let c = noise_corner(x0, z0 + 1, seed);
    let d = noise_corner(x0 + 1, z0 + 1, seed);
    lerp(lerp(a, b, tx), lerp(c, d, tx), tz)
}

fn noise_corner(x: i64, z: i64, seed: u64) -> f32 {
    ((hash(x, 0, z, seed) >> 40) as f32) / 16_777_215.0
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn smooth_range(edge0: f32, edge1: f32, x: f32) -> f32 {
    smooth(((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0))
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn test_multiple_biomes_generated() {
        let world = VoxelWorld::new(0xC0FFEE, BTreeMap::new());
        let mut seen = HashSet::new();
        for z in (-2000..=2000).step_by(80) {
            for x in (-2000..=2000).step_by(80) {
                seen.insert(format!("{:?}", world.biome_at(x, z)));
            }
        }
        assert!(
            seen.len() >= 4,
            "Expected at least 4 biomes, got {:?}",
            seen
        );
    }

    #[test]
    fn test_terrain_smooth_across_biomes() {
        let world = VoxelWorld::new(0xC0FFEE, BTreeMap::new());
        for z in (-512..=512).step_by(7) {
            for x in -512..=512 {
                let h0 = world.terrain_height_at(x, z) as i32;
                let hx = world.terrain_height_at(x + 1, z) as i32;
                let hz = world.terrain_height_at(x, z + 1) as i32;
                assert!(
                    (h0 - hx).abs() <= 2 && (h0 - hz).abs() <= 2,
                    "Steep terrain discontinuity near ({x}, {z}): h0={h0}, hx={hx}, hz={hz}"
                );
            }
        }
    }

    #[test]
    fn test_chunk_sky_light_initialized() {
        let world = VoxelWorld::new(0xC0FFEE, BTreeMap::new());
        let chunk = world.generate_chunk(0, 0);
        assert_eq!(chunk.sky[ChunkData::idx(0, H - 1, 0)], 15);
    }

    #[test]
    fn test_set_block_world() {
        let mut world = VoxelWorld::new(0xC0FFEE, BTreeMap::new());
        let chunk = world.generate_chunk(0, 0);
        world.loaded.insert((0, 0), chunk);
        assert!(world.set_block_world(3, 60, 4, Block::OAK_PLANKS));
        assert_eq!(world.block_at_world(3, 60, 4), Block::OAK_PLANKS);
        assert_eq!(Block::from_item_id("oak_planks"), Some(Block::OAK_PLANKS));
    }
}
