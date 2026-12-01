use bevy::platform::collections::{HashMap, HashSet};
use std::collections::{BTreeMap, VecDeque};

use super::super::modding::BlockDef;

pub const W: usize = 16;
pub const H: usize = 128;
pub const D: usize = 16;
pub const SEA_LEVEL: usize = 58;

/// Enter `debug` as a world seed to generate the flat block showcase.
/// The hexadecimal bytes spell `PBCDEBUG`, making the seed easy to identify in F3.
pub const DEBUG_SHOWCASE_SEED: u64 = 0x5042_4344_4542_5547;
pub const DEBUG_SHOWCASE_FLOOR_Y: usize = 63;
pub const DEBUG_SHOWCASE_COLUMNS: usize = 32;
pub const DEBUG_SHOWCASE_SPAWN: [f32; 3] = [0.5, DEBUG_SHOWCASE_FLOOR_Y as f32 + 2.8, 10.5];
pub const DEBUG_SHOWCASE_YAW: f32 = std::f32::consts::PI;
pub const DEBUG_SHOWCASE_PITCH: f32 = -0.12;

const DEBUG_SHOWCASE_START_X: i32 = -31;
const DEBUG_SHOWCASE_START_Z: i32 = 16;
const DEBUG_SHOWCASE_SPACING: i32 = 2;

/// Enter `sky` as a world seed to generate a SkyBlock-style void world: one
/// floating island with an oak tree and a small pond — a minimal FPS test bed.
/// The hexadecimal bytes spell `PBSKYISL`.
pub const SKYBLOCK_SEED: u64 = 0x5042_534B_5949_534C;
pub const SKYBLOCK_ISLAND_TOP_Y: usize = 70;
/// Safe respawn column (block coords) on the island — used for death/void
/// respawn so falling off the island does not loop the fall.
pub const SKYBLOCK_SPAWN_XZ: (i32, i32) = (8, 22);

/// Enter `flat` as a world seed to generate a 4-layer superflat world
/// (grass / dirt / dirt / bedrock) — a minimal FPS test bed.
/// The hexadecimal bytes spell `PBFLAT4L`.
pub const SUPERFLAT_SEED: u64 = 0x5042_464C_4154_344C;
/// Topmost solid layer of the superflat world (grass); bedrock sits at y=0.
pub const SUPERFLAT_TOP_Y: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Biome {
    Plains,
    Forest,
    BirchForest,
    Desert,
    SnowyTaiga,
    Mountains,
    Savanna,
    Badlands,
    Jungle,
    CherryGrove,
    Swamp,
    IceSpikes,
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
            Self::Savanna => "Savanna",
            Self::Badlands => "Badlands",
            Self::Jungle => "Jungle",
            Self::CherryGrove => "Cherry Grove",
            Self::Swamp => "Swamp",
            Self::IceSpikes => "Ice Spikes",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Block(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FluidKind {
    Water,
    Lava,
}

#[derive(Clone, Copy, Debug)]
pub struct GeneratedBlockInfo {
    pub item_id: &'static str,
    pub solid: bool,
    pub opaque: bool,
    pub leaves: bool,
    pub decoration: bool,
}

/// IDs 0..=50 are the original persisted block values. New catalog entries are
/// append-only so existing world deltas keep their meaning.
pub const GENERATED_BLOCK_START_ID: u16 = 51;
/// Open trapdoor/door variants live in the free block-ID range right above
/// the fluid IDs so every persisted block ID keeps its exact meaning. The open
/// variant of a toggleable block is `TRAPDOOR_OPEN_START + (closed_id -
/// GENERATED_BLOCK_START_ID)`: it aliases its closed variant's catalog entry
/// (same textures and flags) and only differs in mesh shape and collision.
pub const TRAPDOOR_OPEN_START: u16 = 1163;

#[path = "generated_block_catalog.rs"]
mod generated_block_catalog;
pub use generated_block_catalog::{GENERATED_BLOCKS, PLACEABLE_BLOCK_ITEMS};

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
    // Extended biome blocks & flora
    pub const RED_SAND: Self = Self(29);
    pub const TERRACOTTA: Self = Self(30);
    pub const RED_TERRACOTTA: Self = Self(31);
    pub const ORANGE_TERRACOTTA: Self = Self(32);
    pub const ACACIA_LOG: Self = Self(33);
    pub const ACACIA_LEAVES: Self = Self(34);
    pub const JUNGLE_LOG: Self = Self(35);
    pub const JUNGLE_LEAVES: Self = Self(36);
    pub const CHERRY_LOG: Self = Self(37);
    pub const CHERRY_LEAVES: Self = Self(38);
    pub const DARK_OAK_LOG: Self = Self(39);
    pub const DARK_OAK_LEAVES: Self = Self(40);
    pub const MUD: Self = Self(41);
    pub const CLAY: Self = Self(42);
    pub const PACKED_ICE: Self = Self(43);
    pub const BLUE_ICE: Self = Self(44);
    pub const PODZOL: Self = Self(45);
    pub const MOSS_BLOCK: Self = Self(46);
    pub const FERN: Self = Self(47);
    pub const PINK_TULIP: Self = Self(48);
    pub const BLUE_ORCHID: Self = Self(49);
    pub const DEAD_BUSH: Self = Self(50);
    /// Bedrock from the generated catalog (`("bedrock", Block(99))` in
    /// generated_block_catalog.rs); used by the superflat test world.
    pub const BEDROCK: Self = Self(99);
    /// Still/source lava, appended after the Java 26.3 generated block range (51..=1133).
    pub const LAVA: Self = Self(1134);

    // Flow levels are persisted as append-only block IDs. Level 1 is nearest to a
    // source; the falling variants render at full height while descending.
    const FLOWING_WATER_START: u16 = 1135;
    const FALLING_WATER_START: u16 = 1142;
    const FLOWING_LAVA_START: u16 = 1149;
    const FALLING_LAVA_START: u16 = 1156;
    const MAX_FLOW_LEVEL: u8 = 7;

    pub fn flowing_water(level: u8, falling: bool) -> Self {
        let level = level.clamp(1, Self::MAX_FLOW_LEVEL) as u16;
        Self(if falling {
            Self::FALLING_WATER_START + level - 1
        } else {
            Self::FLOWING_WATER_START + level - 1
        })
    }

    pub fn flowing_lava(level: u8, falling: bool) -> Self {
        let level = level.clamp(1, Self::MAX_FLOW_LEVEL) as u16;
        Self(if falling {
            Self::FALLING_LAVA_START + level - 1
        } else {
            Self::FLOWING_LAVA_START + level - 1
        })
    }

    pub fn flowing(kind: FluidKind, level: u8, falling: bool) -> Self {
        match kind {
            FluidKind::Water => Self::flowing_water(level, falling),
            FluidKind::Lava => Self::flowing_lava(level, falling),
        }
    }

    pub fn generated_info(self) -> Option<&'static GeneratedBlockInfo> {
        // Open trapdoor/door variants alias their closed variant's catalog
        // entry: same textures and flags, different mesh and collision.
        let raw = if self.0 >= TRAPDOOR_OPEN_START {
            self.0 - TRAPDOOR_OPEN_START
        } else {
            self.0.checked_sub(GENERATED_BLOCK_START_ID)?
        };
        GENERATED_BLOCKS.get(raw as usize)
    }

    /// False for transparent blocks such as glass: they must not block sun
    /// shadows or ray-traced GI/reflection rays.
    pub fn casts_ray_shadow(self) -> bool {
        match self.generated_info() {
            Some(info) => !info.item_id.contains("glass"),
            None => true,
        }
    }

    /// True for door and trapdoor item ids — both toggle between their closed
    /// and open variants. Note `"_trapdoor"` does NOT end with `"_door"`.
    fn is_openable_item(item_id: &str) -> bool {
        item_id.ends_with("_door") || item_id.ends_with("_trapdoor")
    }

    /// True for the open variant of a trapdoor or door (see [`TRAPDOOR_OPEN_START`]).
    pub fn is_open_variant(self) -> bool {
        self.0 >= TRAPDOOR_OPEN_START
            && self
                .generated_info()
                .is_some_and(|info| Self::is_openable_item(info.item_id))
    }

    /// Toggle a trapdoor or door between its closed and open variant. Open
    /// variants live in the reserved [`TRAPDOOR_OPEN_START`] range so persisted
    /// block IDs (including fluids) never shift.
    pub fn toggle_openable(self) -> Option<Self> {
        let info = self.generated_info()?;
        if !Self::is_openable_item(info.item_id) {
            return None;
        }
        if self.is_open_variant() {
            Some(Block(
                self.0 - TRAPDOOR_OPEN_START + GENERATED_BLOCK_START_ID,
            ))
        } else {
            Some(Block(
                self.0 - GENERATED_BLOCK_START_ID + TRAPDOOR_OPEN_START,
            ))
        }
    }

    pub fn solid(self) -> bool {
        if self.is_fluid() {
            return false;
        }
        if let Some(info) = self.generated_info() {
            return info.solid;
        }
        !matches!(
            self.0,
            0 | 21 | 23 | 24 | 25 | 26 | 27 | 28 | 47 | 48 | 49 | 50
        )
    }

    pub fn is_leaves(self) -> bool {
        if self.generated_info().is_some_and(|info| info.leaves) {
            return true;
        }
        matches!(self.0, 6 | 12 | 14 | 34 | 36 | 38 | 40)
    }

    pub fn is_opaque(self) -> bool {
        if self.is_water() {
            return false;
        }
        if let Some(info) = self.generated_info() {
            return info.opaque;
        }
        !matches!(
            self.0,
            0 | 4 | 10 | 15 | 21 | 23 | 24 | 25 | 26 | 27 | 28 | 47 | 48 | 49 | 50
        )
    }

    pub fn is_opaque_for_culling(self) -> bool {
        self.is_opaque() && !self.is_leaves() && !self.is_fluid()
    }

    pub fn fluid_kind(self) -> Option<FluidKind> {
        match self.0 {
            4 | 1135..=1148 => Some(FluidKind::Water),
            1134 | 1149..=1162 => Some(FluidKind::Lava),
            _ => None,
        }
    }

    /// Source blocks have level zero; flowing levels range from one to seven.
    pub fn fluid_level(self) -> Option<u8> {
        match self.0 {
            4 | 1134 => Some(0),
            1135..=1141 => Some((self.0 - 1134) as u8),
            1142..=1148 => Some((self.0 - 1141) as u8),
            1149..=1155 => Some((self.0 - 1148) as u8),
            1156..=1162 => Some((self.0 - 1155) as u8),
            _ => None,
        }
    }

    pub fn is_falling_fluid(self) -> bool {
        matches!(self.0, 1142..=1148 | 1156..=1162)
    }

    pub fn is_source_fluid(self) -> bool {
        self.fluid_level() == Some(0)
    }

    pub fn is_flowing_fluid(self) -> bool {
        self.fluid_level().is_some_and(|level| level > 0)
    }

    pub fn is_water(self) -> bool {
        matches!(self.0, 4 | 1135..=1148)
    }

    pub fn is_lava(self) -> bool {
        matches!(self.0, 1134 | 1149..=1162)
    }

    pub fn is_fluid(self) -> bool {
        self.fluid_kind().is_some()
    }

    pub fn is_translucent(self) -> bool {
        // Lava uses the opaque voxel material; water and ice use the blended mesh/material.
        self.is_water() || self == Self::ICE
    }

    pub fn targetable(self) -> bool {
        self != Self::AIR && !self.is_fluid()
    }

    pub fn is_decoration(self) -> bool {
        if let Some(info) = self.generated_info() {
            return info.decoration;
        }
        matches!(self.0, 23 | 24 | 25 | 26 | 27 | 28 | 47 | 48 | 49 | 50)
    }

    pub fn hardness(self) -> f32 {
        match self {
            Self::LEAVES
            | Self::SPRUCE_LEAVES
            | Self::BIRCH_LEAVES
            | Self::ACACIA_LEAVES
            | Self::JUNGLE_LEAVES
            | Self::CHERRY_LEAVES
            | Self::DARK_OAK_LEAVES
            | Self::SNOW
            | Self::TORCH => 0.25,
            Self::TALL_GRASS
            | Self::FLOWER_RED
            | Self::FLOWER_YELLOW
            | Self::BUSH
            | Self::PEBBLES
            | Self::SMALL_ROCK
            | Self::FERN
            | Self::PINK_TULIP
            | Self::BLUE_ORCHID
            | Self::DEAD_BUSH => 0.0,
            Self::MOSS_BLOCK => 0.35,
            Self::GRASS
            | Self::DIRT
            | Self::SAND
            | Self::RED_SAND
            | Self::MUD
            | Self::PODZOL
            | Self::CACTUS => 0.45,
            Self::ICE | Self::CLAY => 0.55,
            Self::PACKED_ICE => 0.65,
            Self::BLUE_ICE => 0.85,
            Self::LOG
            | Self::SPRUCE_LOG
            | Self::BIRCH_LOG
            | Self::ACACIA_LOG
            | Self::JUNGLE_LOG
            | Self::CHERRY_LOG
            | Self::DARK_OAK_LOG
            | Self::OAK_PLANKS
            | Self::CRAFTING_TABLE => 0.85,
            Self::TERRACOTTA | Self::RED_TERRACOTTA | Self::ORANGE_TERRACOTTA => 1.25,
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
                | Self::TERRACOTTA
                | Self::RED_TERRACOTTA
                | Self::ORANGE_TERRACOTTA
                | Self::PACKED_ICE
                | Self::BLUE_ICE
        )
    }

    pub fn is_wood_like(self) -> bool {
        matches!(
            self,
            Self::LOG
                | Self::SPRUCE_LOG
                | Self::BIRCH_LOG
                | Self::ACACIA_LOG
                | Self::JUNGLE_LOG
                | Self::CHERRY_LOG
                | Self::DARK_OAK_LOG
                | Self::OAK_PLANKS
                | Self::CRAFTING_TABLE
        )
    }

    pub fn is_dirt_like(self) -> bool {
        matches!(
            self,
            Self::GRASS
                | Self::DIRT
                | Self::SAND
                | Self::RED_SAND
                | Self::SNOW
                | Self::MUD
                | Self::CLAY
                | Self::PODZOL
                | Self::MOSS_BLOCK
        )
    }

    pub fn drop_item(self) -> Option<&'static str> {
        match self {
            Self::GRASS | Self::DIRT | Self::PODZOL => Some("dirt"),
            Self::STONE => Some("cobblestone"),
            Self::COBBLESTONE => Some("cobblestone"),
            Self::LOG => Some("oak_log"),
            Self::SPRUCE_LOG => Some("spruce_log"),
            Self::BIRCH_LOG => Some("birch_log"),
            Self::ACACIA_LOG => Some("acacia_log"),
            Self::JUNGLE_LOG => Some("jungle_log"),
            Self::CHERRY_LOG => Some("cherry_log"),
            Self::DARK_OAK_LOG => Some("dark_oak_log"),
            Self::LEAVES
            | Self::SPRUCE_LEAVES
            | Self::BIRCH_LEAVES
            | Self::ACACIA_LEAVES
            | Self::JUNGLE_LEAVES
            | Self::CHERRY_LEAVES
            | Self::DARK_OAK_LEAVES => None,
            Self::SAND => Some("sand"),
            Self::RED_SAND => Some("red_sand"),
            Self::SANDSTONE => Some("sandstone"),
            Self::TERRACOTTA => Some("terracotta"),
            Self::RED_TERRACOTTA => Some("red_terracotta"),
            Self::ORANGE_TERRACOTTA => Some("orange_terracotta"),
            Self::SNOW => Some("snow"),
            Self::ICE => Some("ice"),
            Self::PACKED_ICE => Some("packed_ice"),
            Self::BLUE_ICE => Some("blue_ice"),
            Self::MUD => Some("mud"),
            Self::CLAY => Some("clay"),
            Self::MOSS_BLOCK => Some("moss_block"),
            Self::CACTUS => Some("cactus"),
            Self::COAL_ORE => Some("coal"),
            Self::IRON_ORE => Some("raw_iron"),
            Self::DIAMOND_ORE => Some("diamond"),
            Self::OAK_PLANKS => Some("oak_planks"),
            Self::CRAFTING_TABLE => Some("crafting_table"),
            Self::TORCH => Some("torch"),
            Self::FLOWER_RED => Some("flower_red"),
            Self::FLOWER_YELLOW => Some("flower_yellow"),
            Self::PINK_TULIP => Some("pink_tulip"),
            Self::BLUE_ORCHID => Some("blue_orchid"),
            Self::TALL_GRASS => Some("tall_grass"),
            Self::BUSH => Some("bush"),
            Self::PEBBLES => Some("pebbles"),
            Self::SMALL_ROCK => Some("small_rock"),
            Self::FERN => Some("fern"),
            Self::DEAD_BUSH => Some("dead_bush"),
            _ => None,
        }
    }

    pub fn from_item_id(id: &str) -> Option<Self> {
        let id = id.rsplit(':').next().unwrap_or(id);
        PLACEABLE_BLOCK_ITEMS
            .iter()
            .find_map(|&(item_id, block)| (item_id == id).then_some(block))
    }

    /// Resolve one of the supported filled buckets to its source fluid block.
    pub fn from_bucket_item(id: &str) -> Option<Self> {
        match id.rsplit(':').next().unwrap_or(id) {
            "water_bucket" => Some(Self::WATER),
            "lava_bucket" => Some(Self::LAVA),
            _ => None,
        }
    }

    pub fn filled_bucket_item(self) -> Option<&'static str> {
        if !self.is_source_fluid() {
            return None;
        }
        match self.fluid_kind()? {
            FluidKind::Water => Some("water_bucket"),
            FluidKind::Lava => Some("lava_bucket"),
        }
    }
}

/// Returns the world-space X/Z cell for an item in the regular debug grid.
pub fn debug_showcase_block_position(index: usize) -> Option<(i32, i32)> {
    if index >= PLACEABLE_BLOCK_ITEMS.len() {
        return None;
    }
    let column = index % DEBUG_SHOWCASE_COLUMNS;
    let row = index / DEBUG_SHOWCASE_COLUMNS;
    Some((
        DEBUG_SHOWCASE_START_X + column as i32 * DEBUG_SHOWCASE_SPACING,
        DEBUG_SHOWCASE_START_Z + row as i32 * DEBUG_SHOWCASE_SPACING,
    ))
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

    pub fn get_sky(&self, x: i32, y: i32, z: i32) -> u8 {
        if x < 0 || y < 0 || z < 0 || x >= W as i32 || y >= H as i32 || z >= D as i32 {
            return 15;
        }
        self.sky[Self::idx(x as usize, y as usize, z as usize)]
    }

    pub fn set(&mut self, x: usize, y: usize, z: usize, block: Block) {
        self.blocks[Self::idx(x, y, z)] = block;
    }
}

pub fn can_fluid_displace(block: Block) -> bool {
    block == Block::AIR || (!block.is_fluid() && !block.solid())
}

#[derive(bevy::prelude::Resource)]
pub struct VoxelWorld {
    pub seed: u64,
    pub loaded: HashMap<(i32, i32), ChunkData>,
    pub custom_blocks: BTreeMap<String, BlockDef>,
    pub dirty_chunks: HashSet<(i32, i32)>,
    pending_fluid_updates: VecDeque<(i32, i32, i32)>,
    queued_fluid_updates: HashSet<(i32, i32, i32)>,
}

impl VoxelWorld {
    pub fn new(seed: u64, custom_blocks: BTreeMap<String, BlockDef>) -> Self {
        Self {
            seed,
            loaded: HashMap::new(),
            custom_blocks,
            dirty_chunks: HashSet::new(),
            pending_fluid_updates: VecDeque::new(),
            queued_fluid_updates: HashSet::new(),
        }
    }

    pub fn clear_fluid_updates(&mut self) {
        self.pending_fluid_updates.clear();
        self.queued_fluid_updates.clear();
    }

    pub fn pending_fluid_update_count(&self) -> usize {
        self.pending_fluid_updates.len()
    }

    pub fn deactivate_fluid_updates_in_chunk(&mut self, cx: i32, cz: i32) {
        self.pending_fluid_updates
            .retain(|&(x, _, z)| x.div_euclid(W as i32) != cx || z.div_euclid(D as i32) != cz);
        self.queued_fluid_updates
            .retain(|&(x, _, z)| x.div_euclid(W as i32) != cx || z.div_euclid(D as i32) != cz);
    }

    pub fn enqueue_fluid_update(&mut self, x: i32, y: i32, z: i32) {
        if y < 0 || y >= H as i32 || !self.is_chunk_loaded(x, z) {
            return;
        }
        let pos = (x, y, z);
        if self.queued_fluid_updates.insert(pos) {
            self.pending_fluid_updates.push_back(pos);
        }
    }

    pub fn pop_fluid_update(&mut self) -> Option<(i32, i32, i32)> {
        let pos = self.pending_fluid_updates.pop_front()?;
        self.queued_fluid_updates.remove(&pos);
        Some(pos)
    }

    /// Activate fluid cells that can currently advance, and wake existing fluid
    /// at the newly loaded chunk's borders so flows resume after streaming.
    pub fn activate_fluid_updates_in_chunk(&mut self, cx: i32, cz: i32) {
        let Some(chunk) = self.loaded.get(&(cx, cz)) else {
            return;
        };
        let fluid_positions: Vec<_> = chunk
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(index, block)| {
                if !block.is_fluid() {
                    return None;
                }
                let x = index % W;
                let z = (index / W) % D;
                let y = index / (W * D);
                Some((
                    cx * W as i32 + x as i32,
                    y as i32,
                    cz * D as i32 + z as i32,
                    *block,
                ))
            })
            .collect();

        for (x, y, z, block) in fluid_positions {
            if self.fluid_needs_update(x, y, z, block) {
                self.enqueue_fluid_update(x, y, z);
            }
        }

        let min_x = cx * W as i32;
        let min_z = cz * D as i32;
        let max_x = min_x + W as i32 - 1;
        let max_z = min_z + D as i32 - 1;
        for y in 0..H as i32 {
            for offset in 0..W as i32 {
                for (nx, nz) in [
                    (min_x - 1, min_z + offset),
                    (max_x + 1, min_z + offset),
                    (min_x + offset, min_z - 1),
                    (min_x + offset, max_z + 1),
                ] {
                    if self.block_at_world(nx, y, nz).is_fluid() {
                        self.enqueue_fluid_update(nx, y, nz);
                    }
                }
            }
        }
    }

    fn fluid_needs_update(&self, x: i32, y: i32, z: i32, block: Block) -> bool {
        if block.is_flowing_fluid() {
            return true;
        }
        let Some(kind) = block.fluid_kind() else {
            return false;
        };
        let below = (x, y - 1, z);
        if self.is_chunk_loaded(below.0, below.2) {
            let b = self.block_at_world(below.0, below.1, below.2);
            if can_fluid_displace(b) || b.fluid_kind().is_some_and(|other| other != kind) {
                return true;
            }
        }
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (nx, nz) = (x + dx, z + dz);
            if !self.is_chunk_loaded(nx, nz) {
                continue;
            }
            let neighbor = self.block_at_world(nx, y, nz);
            if can_fluid_displace(neighbor)
                || neighbor.fluid_kind().is_some_and(|other| other != kind)
            {
                return true;
            }
        }
        false
    }

    fn climate_at(&self, world_x: i32, world_z: i32) -> (Biome, f32, f32, f32, f32) {
        let temp = value_noise(world_x, world_z, 210.0, self.seed ^ 0x1111_2222);
        let moist = value_noise(world_x, world_z, 190.0, self.seed ^ 0x3333_4444);
        let ridge = value_noise(world_x, world_z, 145.0, self.seed ^ 0x5555_6666);
        let weird = value_noise(world_x, world_z, 165.0, self.seed ^ 0x7777_8888);

        let biome = if ridge > 0.72 {
            Biome::Mountains
        } else if temp < 0.28 {
            if weird > 0.52 || ridge > 0.56 {
                Biome::IceSpikes
            } else {
                Biome::SnowyTaiga
            }
        } else if temp < 0.36 {
            Biome::SnowyTaiga
        } else if temp > 0.62 {
            if moist < 0.38 {
                if weird > 0.50 {
                    Biome::Badlands
                } else {
                    Biome::Desert
                }
            } else if moist < 0.54 {
                Biome::Savanna
            } else {
                Biome::Jungle
            }
        } else if moist > 0.64 && ridge < 0.48 {
            Biome::Swamp
        } else if moist > 0.58 {
            Biome::Forest
        } else if moist > 0.44 {
            if weird > 0.50 {
                Biome::CherryGrove
            } else {
                Biome::BirchForest
            }
        } else {
            Biome::Plains
        };
        (biome, temp, moist, ridge, weird)
    }

    pub fn biome_at(&self, world_x: i32, world_z: i32) -> Biome {
        if self.seed == DEBUG_SHOWCASE_SEED {
            Biome::Plains
        } else {
            self.climate_at(world_x, world_z).0
        }
    }

    pub fn is_chunk_loaded(&self, world_x: i32, world_z: i32) -> bool {
        let cx = world_x.div_euclid(W as i32);
        let cz = world_z.div_euclid(D as i32);
        self.loaded.contains_key(&(cx, cz))
    }

    pub fn terrain_height_at(&self, world_x: i32, world_z: i32) -> usize {
        if self.seed == DEBUG_SHOWCASE_SEED {
            return DEBUG_SHOWCASE_FLOOR_Y;
        }
        if self.seed == SKYBLOCK_SEED {
            return SKYBLOCK_ISLAND_TOP_Y;
        }
        if self.seed == SUPERFLAT_SEED {
            return SUPERFLAT_TOP_Y;
        }
        let (_, temp, moist, ridge, weird) = self.climate_at(world_x, world_z);
        let base_fbm = fbm(world_x, world_z, self.seed);

        let t_birch = smooth_range(0.42, 0.54, moist);
        let t_forest = smooth_range(0.58, 0.68, moist);
        let mut base_moist = lerp(lerp(62.0, 63.5, t_birch), 64.0, t_forest);
        let mut amp_moist = lerp(lerp(7.0, 10.5, t_birch), 13.0, t_forest);

        // Swamp gently dips toward sea level with flatter terrain
        let w_swamp = smooth_range(0.58, 0.70, moist)
            * (1.0 - smooth_range(0.36, 0.52, ridge))
            * (1.0 - smooth_range(0.60, 0.70, temp));
        base_moist = lerp(base_moist, 59.5, w_swamp * 0.7);
        amp_moist = lerp(amp_moist, 4.5, w_swamp * 0.7);

        let w_warm = smooth_range(0.56, 0.68, temp);
        let w_arid = w_warm * (1.0 - smooth_range(0.34, 0.46, moist));
        let w_badlands = w_arid * smooth_range(0.46, 0.58, weird);
        let mut base_warm = lerp(base_moist, 63.0, w_arid);
        let mut amp_warm = lerp(amp_moist, 8.0, w_arid);
        base_warm = lerp(base_warm, 70.0, w_badlands);
        amp_warm = lerp(amp_warm, 11.0, w_badlands);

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

    pub fn sky_light_at(&self, x: i32, y: i32, z: i32) -> u8 {
        if y < 0 {
            return 0;
        }
        if y >= H as i32 {
            return 15;
        }
        let cx = x.div_euclid(W as i32);
        let cz = z.div_euclid(D as i32);
        let local_x = x.rem_euclid(W as i32);
        let local_z = z.rem_euclid(D as i32);
        self.loaded
            .get(&(cx, cz))
            .map(|chunk| chunk.get_sky(local_x, y, local_z))
            .unwrap_or(15)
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
        let old = chunk.get(local_x as i32, y, local_z as i32);
        if old == block {
            return true;
        }
        chunk.set(local_x, y as usize, local_z, block);

        self.dirty_chunks.insert((cx, cz));
        if block.is_fluid() {
            self.enqueue_fluid_update(x, y, z);
        }
        for (dx, dy, dz) in [
            (1, 0, 0),
            (-1, 0, 0),
            (0, 1, 0),
            (0, -1, 0),
            (0, 0, 1),
            (0, 0, -1),
        ] {
            let (nx, ny, nz) = (x + dx, y + dy, z + dz);
            if self.block_at_world(nx, ny, nz).is_fluid() {
                self.enqueue_fluid_update(nx, ny, nz);
            }
        }
        true
    }

    fn generate_debug_showcase_chunk(&self, cx: i32, cz: i32) -> ChunkData {
        let mut chunk = ChunkData::new(cx, cz);
        for x in 0..W {
            for z in 0..D {
                chunk.set(x, DEBUG_SHOWCASE_FLOOR_Y, z, Block::STONE);
            }
        }

        for (index, &(_, block)) in PLACEABLE_BLOCK_ITEMS.iter().enumerate() {
            let (world_x, world_z) = debug_showcase_block_position(index)
                .expect("index came from the placeable block catalog");
            if world_x.div_euclid(W as i32) == cx && world_z.div_euclid(D as i32) == cz {
                chunk.set(
                    world_x.rem_euclid(W as i32) as usize,
                    DEBUG_SHOWCASE_FLOOR_Y + 1,
                    world_z.rem_euclid(D as i32) as usize,
                    block,
                );
            }
        }

        crate::lighting::compute_chunk_light(&mut chunk);
        chunk
    }

    /// SkyBlock-style void world: one floating island (grass over dirt over a
    /// tapering stone core) centered on the default spawn chunk, with an oak
    /// tree and a 2x2 water pond flush with the grass. Everything else is void.
    fn generate_skyblock_chunk(&self, cx: i32, cz: i32) -> ChunkData {
        const CENTER_X: f32 = 8.5;
        const CENTER_Z: f32 = 24.5;
        const TREE_X: i32 = 11;
        const TREE_Z: i32 = 26;
        const POND_X0: i32 = 3;
        const POND_Z0: i32 = 22;

        let mut chunk = ChunkData::new(cx, cz);
        let top = SKYBLOCK_ISLAND_TOP_Y;

        for x in 0..W {
            for z in 0..D {
                let world_x = cx * W as i32 + x as i32;
                let world_z = cz * D as i32 + z as i32;
                let fdx = world_x as f32 + 0.5 - CENTER_X;
                let fdz = world_z as f32 + 0.5 - CENTER_Z;
                let dist = (fdx * fdx + fdz * fdz).sqrt();
                let jitter = (hash(world_x as i64, 0, world_z as i64, self.seed ^ 0x5B10) % 128)
                    as f32
                    / 128.0;
                let radius = 5.8 + jitter * 1.4;
                if dist > radius {
                    continue;
                }
                chunk.set(x, top, z, Block::GRASS);
                chunk.set(x, top - 1, z, Block::DIRT);
                chunk.set(x, top - 2, z, Block::DIRT);
                if dist <= radius - 1.0 {
                    chunk.set(x, top - 3, z, Block::STONE);
                    chunk.set(x, top - 4, z, Block::STONE);
                }
                if dist <= radius - 2.5 {
                    chunk.set(x, top - 5, z, Block::STONE);
                }
                if dist <= radius - 4.0 {
                    chunk.set(x, top - 6, z, Block::STONE);
                }
            }
        }

        // 2x2 water pond: sources flush with the grass, contained by the rim.
        for px in POND_X0..POND_X0 + 2 {
            for pz in POND_Z0..POND_Z0 + 2 {
                if px.div_euclid(W as i32) == cx && pz.div_euclid(D as i32) == cz {
                    chunk.set(
                        px.rem_euclid(W as i32) as usize,
                        top,
                        pz.rem_euclid(D as i32) as usize,
                        Block::WATER,
                    );
                }
            }
        }

        // Oak canopy first, then the trunk overwrites the center column.
        for (ly, rad) in [(top + 3, 2i32), (top + 4, 2), (top + 5, 1), (top + 6, 1)] {
            for dx in -rad..=rad {
                for dz in -rad..=rad {
                    if dx.abs() + dz.abs() > rad + 1 {
                        continue;
                    }
                    let lx = TREE_X + dx;
                    let lz = TREE_Z + dz;
                    if lx.div_euclid(W as i32) == cx && lz.div_euclid(D as i32) == cz {
                        chunk.set(
                            lx.rem_euclid(W as i32) as usize,
                            ly,
                            lz.rem_euclid(D as i32) as usize,
                            Block::LEAVES,
                        );
                    }
                }
            }
        }
        for ty in (top + 1)..=(top + 4) {
            if TREE_X.div_euclid(W as i32) == cx && TREE_Z.div_euclid(D as i32) == cz {
                chunk.set(
                    TREE_X.rem_euclid(W as i32) as usize,
                    ty,
                    TREE_Z.rem_euclid(D as i32) as usize,
                    Block::LOG,
                );
            }
        }

        crate::lighting::compute_chunk_light(&mut chunk);
        chunk
    }

    /// 4-layer superflat world: grass / dirt / dirt / bedrock.
    fn generate_superflat_chunk(&self, cx: i32, cz: i32) -> ChunkData {
        let mut chunk = ChunkData::new(cx, cz);
        for x in 0..W {
            for z in 0..D {
                chunk.set(x, 0, z, Block::BEDROCK);
                chunk.set(x, 1, z, Block::DIRT);
                chunk.set(x, 2, z, Block::DIRT);
                chunk.set(x, SUPERFLAT_TOP_Y, z, Block::GRASS);
            }
        }
        crate::lighting::compute_chunk_light(&mut chunk);
        chunk
    }

    pub fn generate_chunk(&self, cx: i32, cz: i32) -> ChunkData {
        if self.seed == DEBUG_SHOWCASE_SEED {
            return self.generate_debug_showcase_chunk(cx, cz);
        }
        if self.seed == SKYBLOCK_SEED {
            return self.generate_skyblock_chunk(cx, cz);
        }
        if self.seed == SUPERFLAT_SEED {
            return self.generate_superflat_chunk(cx, cz);
        }

        let mut chunk = ChunkData::new(cx, cz);

        for x in 0..W {
            for z in 0..D {
                let world_x = cx * W as i32 + x as i32;
                let world_z = cz * D as i32 + z as i32;
                let biome = self.biome_at(world_x, world_z);
                let height = self.terrain_height_at(world_x, world_z);
                let surface_y = height.min(H - 1);
                let patch_hash = hash(world_x as i64, 7, world_z as i64, self.seed ^ 0xA1B2);

                for y in 0..=surface_y {
                    let block = if y == surface_y {
                        match biome {
                            Biome::Desert => Block::SAND,
                            Biome::Badlands => {
                                if surface_y >= 69 {
                                    badlands_strata_block(y, patch_hash)
                                } else {
                                    Block::RED_SAND
                                }
                            }
                            Biome::SnowyTaiga => Block::SNOW,
                            Biome::IceSpikes => {
                                if patch_hash % 7 == 0 {
                                    Block::PACKED_ICE
                                } else {
                                    Block::SNOW
                                }
                            }
                            Biome::Mountains if surface_y >= 84 => Block::SNOW,
                            Biome::Mountains if surface_y >= 76 => Block::STONE,
                            Biome::Swamp => {
                                if surface_y <= SEA_LEVEL {
                                    if patch_hash % 4 == 0 {
                                        Block::CLAY
                                    } else {
                                        Block::MUD
                                    }
                                } else if patch_hash % 3 == 0 {
                                    Block::MUD
                                } else {
                                    Block::GRASS
                                }
                            }
                            Biome::Jungle => {
                                if surface_y <= SEA_LEVEL + 1 {
                                    Block::SAND
                                } else if patch_hash % 11 == 0 {
                                    Block::MOSS_BLOCK
                                } else if patch_hash % 9 == 0 {
                                    Block::PODZOL
                                } else {
                                    Block::GRASS
                                }
                            }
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
                            Biome::Badlands => {
                                if y + 1 >= surface_y && surface_y < 69 {
                                    Block::RED_SAND
                                } else {
                                    badlands_strata_block(y, patch_hash)
                                }
                            }
                            Biome::Swamp if surface_y <= SEA_LEVEL + 1 => {
                                if patch_hash % 3 == 0 {
                                    Block::CLAY
                                } else {
                                    Block::MUD
                                }
                            }
                            Biome::IceSpikes if y + 2 >= surface_y => Block::PACKED_ICE,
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
                        let water_block = if matches!(biome, Biome::SnowyTaiga | Biome::IceSpikes)
                            && y == SEA_LEVEL
                        {
                            Block::ICE
                        } else {
                            Block::WATER
                        };
                        chunk.set(x, y, z, water_block);
                    }
                }

                // Surface features: biome trees, cacti, and ice spikes
                let feat_hash = hash(world_x as i64, 0, world_z as i64, self.seed);
                if height > SEA_LEVEL
                    && height + 10 < H
                    && x >= 3
                    && x < W - 3
                    && z >= 3
                    && z < D - 3
                    && chunk.get(x as i32, height as i32 + 1, z as i32) == Block::AIR
                {
                    match biome {
                        Biome::Desert | Biome::Badlands => {
                            let cactus_mod = if biome == Biome::Desert { 19 } else { 43 };
                            if feat_hash % cactus_mod == 0 {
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
                        Biome::IceSpikes => {
                            if feat_hash % 61 == 0 && !has_nearby_tree(&chunk, x, height, z) {
                                place_ice_spike(&mut chunk, x, height, z, feat_hash);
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
                        Biome::CherryGrove => {
                            if feat_hash % 59 == 0 && !has_nearby_tree(&chunk, x, height, z) {
                                place_cherry_tree(&mut chunk, x, height, z);
                            }
                        }
                        Biome::Savanna => {
                            if feat_hash % 83 == 0 && !has_nearby_tree(&chunk, x, height, z) {
                                place_acacia_tree(&mut chunk, x, height, z, feat_hash);
                            }
                        }
                        Biome::Jungle => {
                            if feat_hash % 37 == 0 && !has_nearby_tree(&chunk, x, height, z) {
                                place_jungle_tree(&mut chunk, x, height, z, feat_hash);
                            }
                        }
                        Biome::Swamp => {
                            if feat_hash % 67 == 0 && !has_nearby_tree(&chunk, x, height, z) {
                                place_dark_oak_tree(&mut chunk, x, height, z);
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

fn badlands_strata_block(y: usize, patch_hash: u64) -> Block {
    let shift = ((patch_hash >> 4) % 3) as usize;
    match (y + shift) % 6 {
        0 | 1 => Block::TERRACOTTA,
        2 | 3 => Block::ORANGE_TERRACOTTA,
        4 => Block::RED_TERRACOTTA,
        _ => Block::TERRACOTTA,
    }
}

fn has_nearby_tree(chunk: &ChunkData, x: usize, height: usize, z: usize) -> bool {
    let y0 = height.saturating_sub(2) as i32;
    let y1 = (height + 5).min(H - 1) as i32;
    for dx in -2i32..=2 {
        for dz in -2i32..=2 {
            for y in y0..=y1 {
                let b = chunk.get(x as i32 + dx, y, z as i32 + dz);
                if matches!(
                    b,
                    Block::LOG
                        | Block::SPRUCE_LOG
                        | Block::BIRCH_LOG
                        | Block::ACACIA_LOG
                        | Block::JUNGLE_LOG
                        | Block::CHERRY_LOG
                        | Block::DARK_OAK_LOG
                        | Block::PACKED_ICE
                        | Block::BLUE_ICE
                ) {
                    return true;
                }
            }
        }
    }
    false
}

fn set_air_only(chunk: &mut ChunkData, x: i32, y: usize, z: i32, block: Block) {
    if (0..W as i32).contains(&x) && (0..D as i32).contains(&z) && y < H {
        if chunk.get(x, y as i32, z) == Block::AIR {
            chunk.set(x as usize, y, z as usize, block);
        }
    }
}

fn set_solid(chunk: &mut ChunkData, x: i32, y: usize, z: i32, block: Block) {
    if (0..W as i32).contains(&x) && (0..D as i32).contains(&z) && y < H {
        chunk.set(x as usize, y, z as usize, block);
    }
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
                set_air_only(chunk, x as i32 + dx, height + dy, z as i32 + dz, leaves);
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
                set_air_only(
                    chunk,
                    x as i32 + dx,
                    height + dy,
                    z as i32 + dz,
                    Block::SPRUCE_LEAVES,
                );
            }
        }
    }
}

fn place_acacia_tree(chunk: &mut ChunkData, x: usize, height: usize, z: usize, seed_hash: u64) {
    let lean_x: i32 = if (seed_hash >> 3) % 2 == 0 { 1 } else { -1 };
    let lean_z: i32 = if (seed_hash >> 5) % 2 == 0 { 0 } else { 1 };
    for dy in 1..=3 {
        set_solid(chunk, x as i32, height + dy, z as i32, Block::ACACIA_LOG);
    }
    let top_x = (x as i32 + lean_x).clamp(2, W as i32 - 3);
    let top_z = (z as i32 + lean_z).clamp(2, D as i32 - 3);
    for dy in 4..=5 {
        set_solid(chunk, top_x, height + dy, top_z, Block::ACACIA_LOG);
    }
    // Flat savanna umbrella canopy
    for dx in -2i32..=2 {
        for dz in -2i32..=2 {
            if dx.abs() == 2 && dz.abs() == 2 {
                continue;
            }
            set_air_only(
                chunk,
                top_x + dx,
                height + 5,
                top_z + dz,
                Block::ACACIA_LEAVES,
            );
            if dx.abs() <= 1 && dz.abs() <= 1 {
                set_air_only(
                    chunk,
                    top_x + dx,
                    height + 6,
                    top_z + dz,
                    Block::ACACIA_LEAVES,
                );
            }
        }
    }
}

fn place_jungle_tree(chunk: &mut ChunkData, x: usize, height: usize, z: usize, seed_hash: u64) {
    let trunk_h = 6 + (seed_hash % 3) as usize;
    for dy in 1..=trunk_h {
        set_solid(chunk, x as i32, height + dy, z as i32, Block::JUNGLE_LOG);
    }
    let crown_base = trunk_h - 1;
    for dy in crown_base..=(trunk_h + 2) {
        let radius = if dy <= trunk_h { 2i32 } else { 1i32 };
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                if dx.abs() == 2 && dz.abs() == 2 {
                    continue;
                }
                set_air_only(
                    chunk,
                    x as i32 + dx,
                    height + dy,
                    z as i32 + dz,
                    Block::JUNGLE_LEAVES,
                );
            }
        }
    }
}

fn place_cherry_tree(chunk: &mut ChunkData, x: usize, height: usize, z: usize) {
    for dy in 1..=5 {
        set_solid(chunk, x as i32, height + dy, z as i32, Block::CHERRY_LOG);
    }
    for dy in 3usize..=6 {
        let radius = if dy <= 5 { 2i32 } else { 1i32 };
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                if dx.abs() == 2 && dz.abs() == 2 && dy != 4 {
                    continue;
                }
                set_air_only(
                    chunk,
                    x as i32 + dx,
                    height + dy,
                    z as i32 + dz,
                    Block::CHERRY_LEAVES,
                );
            }
        }
    }
}

fn place_dark_oak_tree(chunk: &mut ChunkData, x: usize, height: usize, z: usize) {
    for dy in 1..=4 {
        set_solid(chunk, x as i32, height + dy, z as i32, Block::DARK_OAK_LOG);
    }
    for dy in 3usize..=5 {
        let radius = if dy <= 4 { 2i32 } else { 1i32 };
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                set_air_only(
                    chunk,
                    x as i32 + dx,
                    height + dy,
                    z as i32 + dz,
                    Block::DARK_OAK_LEAVES,
                );
            }
        }
    }
}

fn place_ice_spike(chunk: &mut ChunkData, x: usize, height: usize, z: usize, seed_hash: u64) {
    let spike_h = 5 + (seed_hash % 5) as usize;
    for dy in 1..=spike_h {
        let ice = if dy + 2 >= spike_h {
            Block::BLUE_ICE
        } else {
            Block::PACKED_ICE
        };
        set_solid(chunk, x as i32, height + dy, z as i32, ice);
        if dy <= spike_h / 2 {
            for &(dx, dz) in &[(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
                set_solid(
                    chunk,
                    x as i32 + dx,
                    height + dy,
                    z as i32 + dz,
                    Block::PACKED_ICE,
                );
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
    let is_grassy = matches!(surface, Block::GRASS | Block::MOSS_BLOCK | Block::PODZOL);
    let is_sandy = matches!(
        surface,
        Block::SAND
            | Block::SANDSTONE
            | Block::RED_SAND
            | Block::TERRACOTTA
            | Block::RED_TERRACOTTA
            | Block::ORANGE_TERRACOTTA
    );
    let is_snowy = matches!(surface, Block::SNOW | Block::PACKED_ICE);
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
        Biome::CherryGrove => {
            if is_grassy {
                match deco_hash % 150 {
                    0..=18 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    19..=34 => chunk.set(x, dy, z, Block::PINK_TULIP),
                    35..=37 => chunk.set(x, dy, z, Block::BUSH),
                    _ => {}
                }
            }
        }
        Biome::Savanna => {
            if is_grassy {
                match deco_hash % 160 {
                    0..=36 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    37..=40 => chunk.set(x, dy, z, Block::DEAD_BUSH),
                    41 => chunk.set(x, dy, z, Block::PEBBLES),
                    _ => {}
                }
            }
        }
        Biome::Jungle => {
            if is_grassy {
                match deco_hash % 140 {
                    0..=26 => chunk.set(x, dy, z, Block::FERN),
                    27..=42 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    43..=50 => chunk.set(x, dy, z, Block::BUSH),
                    _ => {}
                }
            }
        }
        Biome::Swamp => {
            if is_grassy || surface == Block::MUD {
                match deco_hash % 150 {
                    0..=14 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    15..=22 => chunk.set(x, dy, z, Block::BLUE_ORCHID),
                    23..=27 => chunk.set(x, dy, z, Block::FERN),
                    28..=30 => chunk.set(x, dy, z, Block::BUSH),
                    _ => {}
                }
            }
        }
        Biome::Desert | Biome::Badlands => {
            if is_sandy {
                match deco_hash % 180 {
                    0..=4 => chunk.set(x, dy, z, Block::DEAD_BUSH),
                    5 => chunk.set(x, dy, z, Block::PEBBLES),
                    6 => chunk.set(x, dy, z, Block::SMALL_ROCK),
                    _ => {}
                }
            }
        }
        Biome::SnowyTaiga => {
            if is_snowy || is_grassy {
                match deco_hash % 160 {
                    0..=8 => chunk.set(x, dy, z, Block::BUSH),
                    9..=12 => chunk.set(x, dy, z, Block::FERN),
                    13 => chunk.set(x, dy, z, Block::SMALL_ROCK),
                    _ => {}
                }
            }
        }
        Biome::IceSpikes => {
            if is_snowy {
                if deco_hash % 140 == 0 {
                    chunk.set(x, dy, z, Block::SMALL_ROCK);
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
        assert_eq!(seen.len(), 12, "Expected all 12 biomes, got {:?}", seen);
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

    #[test]
    fn lava_bucket_fluid_has_a_non_colliding_id_after_the_generated_catalog() {
        let last_generated_id = GENERATED_BLOCK_START_ID + GENERATED_BLOCKS.len() as u16 - 1;
        assert_eq!(last_generated_id, 1133);
        assert_eq!(Block::LAVA.0, 1134);
        assert!(Block::LAVA.0 > last_generated_id);
        assert!(Block::LAVA.is_fluid());
        assert!(!Block::LAVA.solid());
        assert!(Block::LAVA.is_opaque());
        assert!(!Block::LAVA.is_opaque_for_culling());
        assert!(!Block::WATER.is_opaque_for_culling());
        assert!(!Block::LAVA.is_translucent());
        assert!(!Block::LAVA.targetable());
        assert_eq!(
            Block::from_bucket_item("minecraft:water_bucket"),
            Some(Block::WATER)
        );
        assert_eq!(Block::from_bucket_item("lava_bucket"), Some(Block::LAVA));
        assert_eq!(Block::WATER.filled_bucket_item(), Some("water_bucket"));
        assert_eq!(Block::LAVA.filled_bucket_item(), Some("lava_bucket"));
        assert_eq!(Block::from_item_id("lava_bucket"), None);

        let flowing_water = Block::flowing_water(3, false);
        let falling_water = Block::flowing_water(3, true);
        let flowing_lava = Block::flowing_lava(3, false);
        let falling_lava = Block::flowing_lava(3, true);
        assert_eq!(flowing_water.0, 1137);
        assert_eq!(falling_water.0, 1144);
        assert_eq!(flowing_lava.0, 1151);
        assert_eq!(falling_lava.0, 1158);
        for fluid in [flowing_water, falling_water, flowing_lava, falling_lava] {
            assert!(fluid.is_fluid());
            assert!(!fluid.solid());
            assert!(!fluid.is_opaque_for_culling());
            assert!(!fluid.targetable());
            assert!(fluid.filled_bucket_item().is_none());
        }
        assert!(flowing_water.is_translucent());
        assert!(falling_water.is_water());
        assert!(flowing_lava.is_opaque());
        assert!(falling_lava.is_lava());
        assert!(falling_lava.is_falling_fluid());
    }

    #[test]
    fn trapdoors_and_doors_toggle_between_closed_and_reserved_open_ids() {
        // Open variants live above the fluid range so persisted IDs stay stable.
        assert_eq!(Block::FALLING_LAVA_START + 6 + 1, TRAPDOOR_OPEN_START);
        for item_id in [
            "acacia_trapdoor",
            "mangrove_trapdoor",
            "iron_trapdoor",
            "iron_door",
            "oak_door",
        ] {
            let closed = Block::from_item_id(item_id).expect("openable is placeable");
            let open = closed.toggle_openable().expect("openable toggles");
            assert_ne!(open, closed);
            assert!(open.is_open_variant());
            assert!(!closed.is_open_variant());
            assert_eq!(open.generated_info().unwrap().item_id, item_id);
            assert_eq!(open.toggle_openable(), Some(closed));
        }
        // Non-toggleable blocks do not toggle and fluids keep their fixed IDs.
        assert_eq!(Block::STONE.toggle_openable(), None);
        assert_eq!(Block::LAVA.toggle_openable(), None);
        assert!(!Block::LAVA.is_open_variant());
    }

    #[test]
    fn placeable_block_catalog_covers_registry_blocks_and_keeps_nonblocks_inventory_only() {
        let mut item_ids = HashSet::new();
        let mut block_ids = HashSet::new();
        let creative_items = crate::inventory_crafting::all_creative_items();

        assert_eq!(GENERATED_BLOCKS.len(), 1083);
        assert_eq!(PLACEABLE_BLOCK_ITEMS.len(), 1132);
        for &(item_id, block) in PLACEABLE_BLOCK_ITEMS {
            assert!(item_ids.insert(item_id), "duplicate item ID {item_id}");
            assert!(block_ids.insert(block.0), "duplicate block ID {}", block.0);
            assert_eq!(Block::from_item_id(item_id), Some(block));
            assert!(
                creative_items.contains(&item_id),
                "missing creative item {item_id}"
            );
        }
        let last_generated_id = GENERATED_BLOCK_START_ID + GENERATED_BLOCKS.len() as u16 - 1;
        let expected_block_ids: HashSet<_> = (1..=last_generated_id)
            .filter(|&block_id| block_id != Block::WATER.0)
            .collect();
        assert_eq!(block_ids, expected_block_ids);
        for (index, info) in GENERATED_BLOCKS.iter().enumerate() {
            assert_eq!(
                Block::from_item_id(info.item_id),
                Some(Block(GENERATED_BLOCK_START_ID + index as u16)),
                "generated metadata order drifted at {}",
                info.item_id
            );
        }
        assert_eq!(Block::from_item_id("minecraft:stone"), Some(Block::STONE));
        assert_eq!(Block::from_item_id("water"), None);
        assert_eq!(Block::from_item_id("air"), None);
        for inventory_only in ["stick", "diamond", "oak_boat", "creeper_spawn_egg"] {
            assert!(creative_items.contains(&inventory_only));
            assert_eq!(Block::from_item_id(inventory_only), None);
        }

        let glass = Block::from_item_id("glass").unwrap();
        assert!(glass.solid());
        assert!(!glass.is_opaque());
        let leaves = Block::from_item_id("pale_oak_leaves").unwrap();
        assert!(leaves.is_leaves());
        assert!(leaves.is_opaque());
        assert!(!leaves.is_opaque_for_culling());
        let flower = Block::from_item_id("dandelion").unwrap();
        assert!(!flower.solid());
        assert!(flower.is_decoration());
    }

    #[test]
    fn debug_seed_generates_a_flat_floor_and_every_placeable_block() {
        let world = VoxelWorld::new(DEBUG_SHOWCASE_SEED, BTreeMap::new());
        let mut chunks = BTreeMap::new();

        for (index, &(_, expected)) in PLACEABLE_BLOCK_ITEMS.iter().enumerate() {
            let (x, z) = debug_showcase_block_position(index).unwrap();
            let cx = x.div_euclid(W as i32);
            let cz = z.div_euclid(D as i32);
            let chunk = chunks
                .entry((cx, cz))
                .or_insert_with(|| world.generate_chunk(cx, cz));
            assert_eq!(
                chunk.get(
                    x.rem_euclid(W as i32),
                    DEBUG_SHOWCASE_FLOOR_Y as i32 + 1,
                    z.rem_euclid(D as i32),
                ),
                expected,
                "showcase entry {index} at ({x}, {z})"
            );
        }

        for chunk in chunks.values() {
            for x in 0..W {
                for z in 0..D {
                    assert_eq!(
                        chunk.get(x as i32, DEBUG_SHOWCASE_FLOOR_Y as i32, z as i32),
                        Block::STONE
                    );
                }
            }
        }
        assert_eq!(
            debug_showcase_block_position(PLACEABLE_BLOCK_ITEMS.len()),
            None
        );
    }
}
