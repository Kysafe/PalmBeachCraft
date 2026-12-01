//! Rozbudowany generator biomów (etap 1) — inspirowany Tectonic/Terralith,
//! Dwarf Fortress, Vintage Story i Valheim: 29 biomów, kontynenty i oceany,
//! wieloskalowe grzbiety górskie, wzgórza, niecki (wgłębienia), doliny rzek,
//! jaskinie 3D, kopalnie ze słupami i latarkami oraz drzewa o różnych rozmiarach.
//!
//! Moduł jest samodzielny poza kilkoma helperami z `chunk.rs` (szumy, sadzenie
//! drzew) — dzięki temu integracja sprowadza się do podmiany `climate_at`,
//! `terrain_height_at` i pętli wypełniania w `generate_chunk`.

use super::{
    hash, has_nearby_tree, lerp, place_acacia_tree, place_cherry_tree, place_dark_oak_tree,
    place_ice_spike, place_jungle_tree, place_leaf_tree, place_spruce_tree, set_air_only,
    set_tree_trunk, smooth, smooth_range, value_noise, Block, ChunkData, D, H, SEA_LEVEL, W,
};

// ── Bloki z katalogu generowanego (istniejące, append-only ID) ─────────────
const ANDESITE: Block = Block(70);
const BASALT: Block = Block(97);
const BLACKSTONE: Block = Block(134);
const BROWN_MUSHROOM: Block = Block(174);
const CALCITE: Block = Block(189);
const COPPER_ORE: Block = Block(261);
const DEEPSLATE: Block = Block(350);
const DIORITE: Block = Block(369);
const GLOW_LICHEN: Block = Block(421);
const GOLD_ORE: Block = Block(424);
const GRANITE: Block = Block(426);
const GRAVEL: Block = Block(430);
const MOSSY_COBBLESTONE: Block = Block(606);
const OBSIDIAN: Block = Block(648);
const PUMPKIN: Block = Block(790);
const RED_MUSHROOM: Block = Block(829);
const RED_SANDSTONE: Block = Block(836);
const REDSTONE_ORE: Block = Block(850);
const SNOW_BLOCK: Block = Block(900);
const TUFF: Block = Block(987);
// Rudy w warstwie deepslate (warianty tekstur z katalogu).
const DEEPSLATE_COAL_ORE: Block = Block(355);
const DEEPSLATE_COPPER_ORE: Block = Block(356);
const DEEPSLATE_DIAMOND_ORE: Block = Block(357);
const DEEPSLATE_GOLD_ORE: Block = Block(359);
const DEEPSLATE_IRON_ORE: Block = Block(360);
const DEEPSLATE_REDSTONE_ORE: Block = Block(362);
const EMERALD_ORE: Block = Block(382);
const LAPIS_ORE: Block = Block(507);

// ── Progi wysokości (storage y; MC y = storage − 64) ──────────────────────
/// Linia śniegu na szczytach — SNOW/CALCITE.
const SNOW_LINE_Y: usize = SEA_LEVEL + 42;
/// Goła skała w górach.
const STONE_LINE_Y: usize = SEA_LEVEL + 26;
/// Czapa SNOW_BLOCK w Snowy Mountains.
const SNOWCAP_Y: usize = SEA_LEVEL + 24;
/// Poniżej tej wysokości badlands mają piaskowe podnóża zamiast warstwic.
const MESA_TOP_Y: usize = SEA_LEVEL + 11;
/// Granica drzew w górach.
const TREE_LINE_Y: usize = SEA_LEVEL + 22;
/// Górną granicą jaskiń tunele; głębiej komory i lawa.
const CAVE_TUNNEL_TOP_Y: usize = SEA_LEVEL + 6;
const CAVE_CHEESE_TOP_Y: usize = SEA_LEVEL - 12;
/// Kopalnie: poziomy 32..=104 (40–90 bloków pod typowym terenem).
const MINE_TOP_Y: usize = 104;
const MINE_BOTTOM_Y: usize = 32;
/// Deepslate: do MC y = 0 (storage 64), z pasmem przejściowym do 72.
const DEEPSLATE_TOP_Y: i32 = 64;
const DEEP_TRANSITION_TOP_Y: i32 = 72;

// ── Biomy ─────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Biome {
    // Zimne
    SnowyPlains,
    Tundra,
    IceSpikes,
    SnowyTaiga,
    Taiga,
    // Górskie
    Mountains,
    SnowyMountains,
    StonyPeaks,
    AlpineMeadow,
    WindsweptHills,
    // Umiarkowane
    Plains,
    FlowerFields,
    Forest,
    BirchForest,
    DarkForest,
    CherryGrove,
    // Ciepłe i suche
    Steppe,
    Savanna,
    Desert,
    Dunes,
    Badlands,
    Canyon,
    Volcanic,
    // Mokre
    Swamp,
    Bog,
    Jungle,
    SparseJungle,
    // Wodne
    Ocean,
    DeepOcean,
}

impl Biome {
    pub fn name(self) -> &'static str {
        match self {
            Self::SnowyPlains => "Snowy Plains",
            Self::Tundra => "Tundra",
            Self::IceSpikes => "Ice Spikes",
            Self::SnowyTaiga => "Snowy Taiga",
            Self::Taiga => "Taiga",
            Self::Mountains => "Mountains",
            Self::SnowyMountains => "Snowy Mountains",
            Self::StonyPeaks => "Stony Peaks",
            Self::AlpineMeadow => "Alpine Meadow",
            Self::WindsweptHills => "Windswept Hills",
            Self::Plains => "Plains",
            Self::FlowerFields => "Flower Fields",
            Self::Forest => "Oak Forest",
            Self::BirchForest => "Birch Forest",
            Self::DarkForest => "Dark Forest",
            Self::CherryGrove => "Cherry Grove",
            Self::Steppe => "Steppe",
            Self::Savanna => "Savanna",
            Self::Desert => "Desert",
            Self::Dunes => "Sand Dunes",
            Self::Badlands => "Badlands",
            Self::Canyon => "Canyon",
            Self::Volcanic => "Volcanic Wasteland",
            Self::Swamp => "Swamp",
            Self::Bog => "Bog",
            Self::Jungle => "Jungle",
            Self::SparseJungle => "Sparse Jungle",
            Self::Ocean => "Ocean",
            Self::DeepOcean => "Deep Ocean",
        }
    }

    /// Czy zimą woda na powierzchni zamarza w lód.
    pub fn frozen(self) -> bool {
        matches!(
            self,
            Self::SnowyPlains | Self::Tundra | Self::IceSpikes | Self::SnowyTaiga
        )
    }
}

// ── Szumy 3D i grzbiety (nowe helpery) ────────────────────────────────────

fn noise_corner3(x: i64, y: i64, z: i64, seed: u64) -> f32 {
    ((hash(x, y, z, seed) >> 40) as f32) / 16_777_215.0
}

fn value_noise3(x: f32, y: f32, z: f32, scale: f32, seed: u64) -> f32 {
    let fx = x / scale;
    let fy = y / scale;
    let fz = z / scale;
    let x0 = fx.floor() as i64;
    let y0 = fy.floor() as i64;
    let z0 = fz.floor() as i64;
    let tx = smooth(fx - x0 as f32);
    let ty = smooth(fy - y0 as f32);
    let tz = smooth(fz - z0 as f32);
    let c000 = noise_corner3(x0, y0, z0, seed);
    let c100 = noise_corner3(x0 + 1, y0, z0, seed);
    let c010 = noise_corner3(x0, y0 + 1, z0, seed);
    let c110 = noise_corner3(x0 + 1, y0 + 1, z0, seed);
    let c001 = noise_corner3(x0, y0, z0 + 1, seed);
    let c101 = noise_corner3(x0 + 1, y0, z0 + 1, seed);
    let c011 = noise_corner3(x0, y0 + 1, z0 + 1, seed);
    let c111 = noise_corner3(x0 + 1, y0 + 1, z0 + 1, seed);
    let x00 = lerp(c000, c100, tx);
    let x10 = lerp(c010, c110, tx);
    let x01 = lerp(c001, c101, tx);
    let x11 = lerp(c011, c111, tx);
    lerp(lerp(x00, x10, ty), lerp(x01, x11, ty), tz)
}

/// Grzbiety (ridged) — 1-|2n-1| daje ostre granie zamiast miękkich górek.
fn ridged_noise(x: i32, z: i32, scale: f32, seed: u64) -> f32 {
    let n = value_noise(x, z, scale, seed);
    1.0 - (2.0 * n - 1.0).abs()
}

/// Wieloskalowe grzbiety: duże pasma górskie + drobne ostańce.
fn ridged_fbm(x: i32, z: i32, seed: u64) -> f32 {
    let broad = ridged_noise(x, z, 300.0, seed);
    let detail = ridged_noise(x, z, 110.0, seed ^ 0x5150_FB09);
    broad * 0.72 + detail * 0.28
}

/// Płaska krawędź kanału rzeki (1 w osi rzeki, 0 poza doliną) — z zakłóceniem.
fn river_mask(x: i32, z: i32, seed: u64) -> f32 {
    let warp_x = value_noise(x, z, 90.0, seed ^ 0x5E77_11A5) - 0.5;
    let warp_z = value_noise(x, z, 90.0, seed ^ 0x7A11_E551) - 0.5;
    let sx = x as f32 + warp_x * 46.0;
    let sz = z as f32 + warp_z * 46.0;
    let band = value_noise3(sx, 0.0, sz, 240.0, seed ^ 0x217E_2001);
    let d = (band - 0.5).abs();
    smooth_range(0.052, 0.012, d)
}

// ── Klimat i biome ────────────────────────────────────────────────────────

pub struct Climate {
    pub biome: Biome,
    pub height: usize,
    pub temp: f32,
    pub moist: f32,
    pub cont: f32,
    pub ridge: f32,
    pub weird: f32,
    pub river: f32,
}

fn pick_biome(
    temp: f32,
    moist: f32,
    cont: f32,
    ero: f32,
    ridge: f32,
    weird: f32,
    mtn: f32,
    basin: f32,
    river: f32,
) -> Biome {
    // Oceany: wielkoskalowe obniżenia kontynentów.
    if cont < 0.34 && mtn < 0.30 {
        return if cont < 0.22 || river > 0.4 {
            Biome::DeepOcean
        } else {
            Biome::Ocean
        };
    }
    // Biomy górskie.
    if mtn > 0.62 {
        return if temp < 0.30 {
            Biome::SnowyMountains
        } else if ridge > 0.86 || (temp > 0.62 && moist < 0.34) {
            Biome::StonyPeaks
        } else {
            Biome::Mountains
        };
    }
    if mtn > 0.34 {
        return if temp < 0.26 {
            Biome::WindsweptHills
        } else if weird > 0.56 {
            Biome::AlpineMeadow
        } else {
            Biome::WindsweptHills
        };
    }
    // Strefy klimatyczne na nizinach.
    if temp < 0.22 {
        return if weird > 0.62 {
            Biome::IceSpikes
        } else if moist > 0.52 {
            Biome::SnowyTaiga
        } else if moist < 0.34 {
            Biome::Tundra
        } else {
            Biome::SnowyPlains
        };
    }
    if temp < 0.38 {
        return if moist > 0.50 {
            Biome::Taiga
        } else if moist < 0.33 {
            Biome::Tundra
        } else {
            Biome::SnowyTaiga
        };
    }
    if temp > 0.68 {
        return if moist < 0.26 {
            if weird > 0.58 {
                Biome::Dunes
            } else {
                Biome::Desert
            }
        } else if moist < 0.40 {
            if weird > 0.55 {
                Biome::Badlands
            } else {
                Biome::Savanna
            }
        } else if moist < 0.58 {
            Biome::Savanna
        } else if moist > 0.74 {
            Biome::Jungle
        } else {
            Biome::SparseJungle
        };
    }
    // Rzadkie osobliwości.
    if weird > 0.82 && ridge > 0.55 && temp > 0.48 {
        return Biome::Volcanic;
    }
    if weird > 0.70 && temp > 0.52 && moist < 0.42 && ero > 0.48 {
        return Biome::Canyon;
    }
    if basin > 0.52 && moist > 0.60 {
        return Biome::Bog;
    }
    if moist > 0.74 && ero > 0.50 {
        return Biome::Swamp;
    }
    if moist > 0.62 {
        return if weird > 0.55 {
            Biome::DarkForest
        } else {
            Biome::Forest
        };
    }
    if moist > 0.46 {
        return if weird > 0.62 {
            Biome::CherryGrove
        } else if weird < 0.38 {
            Biome::BirchForest
        } else {
            Biome::Forest
        };
    }
    if weird > 0.64 && temp < 0.55 && moist > 0.34 {
        return Biome::FlowerFields;
    }
    if moist < 0.30 {
        return Biome::Steppe;
    }
    Biome::Plains
}

/// Pełny odczyt klimatu + biome + wysokość terenu dla kolumny (x, z).
pub fn climate_at(seed: u64, world_x: i32, world_z: i32) -> Climate {
    let cont = value_noise(world_x, world_z, 640.0, seed ^ 0xC011_71AE);
    let ero = value_noise(world_x, world_z, 260.0, seed ^ 0xE705_10A1);
    let temp = value_noise(world_x, world_z, 340.0, seed ^ 0x7E11_2222);
    let moist = value_noise(world_x, world_z, 300.0, seed ^ 0x3333_4444);
    let weird = value_noise(world_x, world_z, 170.0, seed ^ 0x7777_8888);
    let ridge = ridged_fbm(world_x, world_z, seed ^ 0x5151_6666);
    let basin_n = value_noise(world_x, world_z, 150.0, seed ^ 0xBA51_B451);
    let river = river_mask(world_x, world_z, seed ^ 0x217E_2002);

    let mtn = smooth_range(0.50, 0.92, ridge * (0.55 + 0.45 * ero));
    let basin = smooth_range(0.72, 0.88, basin_n) * (1.0 - mtn);
    // Płaskowyże (mesa/badlands/canyon): suche, "dziwniejsze" obszary.
    let mesa = smooth_range(0.58, 0.76, weird)
        * (1.0 - smooth_range(0.42, 0.56, moist))
        * (1.0 - mtn);

    let biome = pick_biome(temp, moist, cont, ero, ridge, weird, mtn, basin, river);
    let height = terrain_height(world_x, world_z, seed, cont, mtn, ridge, basin, river, mesa);

    Climate {
        biome,
        height,
        temp,
        moist,
        cont,
        ridge,
        weird,
        river,
    }
}

#[allow(clippy::too_many_arguments)]
fn terrain_height(
    world_x: i32,
    world_z: i32,
    seed: u64,
    cont: f32,
    mtn: f32,
    ridge: f32,
    basin: f32,
    river: f32,
    mesa: f32,
) -> usize {
    let hills = super::fbm(world_x, world_z, seed ^ 0x4111_5555); // -1..1
    let detail = value_noise(world_x, world_z, 22.0, seed ^ 0xDE7A_1101);

    // Kontynenty: dno oceanu ~101 .. wyżyny ~153 (MC y 37..89).
    let base = SEA_LEVEL as f32 + (cont - 0.5) * 52.0;
    // Pargórki (im mniejsze mtn, tym więcej falowania).
    let hills_amt = hills * 12.0 * (1.0 - mtn);
    // Ostrzejsze góry: maska + izolowane szczyty (Valheim/Tectonic).
    let peaks = smooth_range(0.72, 1.0, ridge) * 36.0;
    let mtn_amt = mtn * 28.0 + peaks * mtn.max(0.25);
    // Płaskowyże badlands/canyon, wgłębienia (niecki) i doliny rzek.
    let mesa_amt = mesa * 15.0;
    let basin_amt = -basin * 13.0;
    let river_amt = -river * 11.0 * (1.0 - mtn * 0.85);
    // Drobnicowy szum terenu.
    let micro = (detail - 0.5) * 4.0;

    let height = base + hills_amt + mtn_amt + mesa_amt + basin_amt + river_amt + micro;
    (height as usize).clamp(8, H - 24)
}

// ── Powierzchnie i podłoże ────────────────────────────────────────────────

fn strata_block(y: usize, patch_hash: u64) -> Block {
    let shift = ((patch_hash >> 4) % 3) as usize;
    match (y + shift) % 7 {
        0 | 1 => Block::TERRACOTTA,
        2 | 3 => Block::ORANGE_TERRACOTTA,
        4 | 5 => Block::RED_TERRACOTTA,
        _ => Block::TERRACOTTA,
    }
}

/// Wierzchni blok biomu (ten jeden blok na szczycie kolumny).
pub fn surface_block(c: &Climate, surface_y: usize, patch_hash: u64) -> Block {
    match c.biome {
        Biome::Desert => Block::SAND,
        Biome::Dunes => {
            if patch_hash % 5 == 0 {
                RED_SANDSTONE
            } else {
                Block::SAND
            }
        }
        Biome::Badlands => {
            if surface_y >= MESA_TOP_Y {
                strata_block(surface_y, patch_hash)
            } else {
                Block::RED_SAND
            }
        }
        Biome::Canyon => strata_block(surface_y, patch_hash),
        Biome::Volcanic => match patch_hash % 10 {
            0 | 1 => BASALT,
            2 | 3 => BLACKSTONE,
            4 => OBSIDIAN,
            _ => {
                if surface_y < SEA_LEVEL + 2 {
                    BLACKSTONE
                } else {
                    Block::STONE
                }
            }
        },
        Biome::SnowyPlains | Biome::SnowyTaiga => Block::SNOW,
        Biome::IceSpikes => {
            if patch_hash % 7 == 0 {
                Block::PACKED_ICE
            } else {
                Block::SNOW
            }
        }
        Biome::Tundra => match patch_hash % 6 {
            0 | 1 => GRAVEL,
            2 => Block::STONE,
            _ => Block::SNOW,
        },
        Biome::StonyPeaks => match patch_hash % 9 {
            0 => ANDESITE,
            1 => DIORITE,
            2 => GRANITE,
            3 => TUFF,
            4 => CALCITE,
            _ => Block::STONE,
        },
        Biome::SnowyMountains => {
            if surface_y >= SNOWCAP_Y {
                if patch_hash % 4 == 0 {
                    CALCITE
                } else {
                    SNOW_BLOCK
                }
            } else {
                Block::STONE
            }
        }
        Biome::Mountains if surface_y >= SNOW_LINE_Y => {
            if patch_hash % 5 == 0 {
                CALCITE
            } else {
                Block::SNOW
            }
        }
        Biome::Mountains if surface_y >= STONE_LINE_Y => {
            if patch_hash % 6 == 0 {
                TUFF
            } else {
                Block::STONE
            }
        }
        Biome::WindsweptHills => match patch_hash % 8 {
            0 | 1 => Block::STONE,
            2 => GRAVEL,
            _ => Block::GRASS,
        },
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
        Biome::Bog => match patch_hash % 6 {
            0 | 1 => Block::MUD,
            2 => Block::MOSS_BLOCK,
            3 => Block::PODZOL,
            _ => Block::GRASS,
        },
        Biome::DarkForest => {
            if patch_hash % 3 == 0 {
                Block::PODZOL
            } else {
                Block::GRASS
            }
        }
        Biome::Taiga => {
            if patch_hash % 3 == 0 {
                Block::PODZOL
            } else {
                Block::GRASS
            }
        }
        Biome::Jungle | Biome::SparseJungle => {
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
        Biome::Ocean | Biome::DeepOcean => match patch_hash % 6 {
            0 | 1 => GRAVEL,
            2 => Block::CLAY,
            3 => Block::DIRT,
            _ => Block::SAND,
        },
        Biome::Steppe => {
            if patch_hash % 5 == 0 {
                Block::DIRT
            } else {
                Block::GRASS
            }
        }
        _ if surface_y <= SEA_LEVEL + 1 => Block::SAND,
        _ => Block::GRASS,
    }
}

/// Podłoże (2–4 bloki pod powierzchnią).
pub fn subsurface_block(c: &Climate, y: usize, surface_y: usize, patch_hash: u64) -> Block {
    match c.biome {
        Biome::Desert => {
            if y + 2 >= surface_y {
                Block::SAND
            } else {
                Block::SANDSTONE
            }
        }
        Biome::Dunes => {
            if y + 2 >= surface_y && patch_hash % 3 != 0 {
                Block::SAND
            } else if patch_hash % 2 == 0 {
                RED_SANDSTONE
            } else {
                Block::SANDSTONE
            }
        }
        Biome::Badlands | Biome::Canyon => {
            if y + 1 >= surface_y && surface_y < MESA_TOP_Y && c.biome == Biome::Badlands {
                Block::RED_SAND
            } else {
                strata_block(y, patch_hash)
            }
        }
        Biome::Volcanic => {
            if patch_hash % 3 == 0 {
                BASALT
            } else {
                BLACKSTONE
            }
        }
        Biome::Tundra | Biome::WindsweptHills if patch_hash % 3 == 0 => GRAVEL,
        Biome::SnowyMountains if surface_y >= SNOWCAP_Y => Block::STONE,
        Biome::Mountains if surface_y >= STONE_LINE_Y => Block::STONE,
        Biome::StonyPeaks => Block::STONE,
        Biome::IceSpikes if y + 2 >= surface_y => Block::PACKED_ICE,
        Biome::Swamp | Biome::Bog if surface_y <= SEA_LEVEL + 1 => {
            if patch_hash % 3 == 0 {
                Block::CLAY
            } else {
                Block::MUD
            }
        }
        Biome::Ocean | Biome::DeepOcean => {
            if y + 2 >= surface_y {
                GRAVEL
            } else {
                Block::DIRT
            }
        }
        _ if surface_y <= SEA_LEVEL + 1 => Block::SAND,
        _ => Block::DIRT,
    }
}

/// Głębsza skała: deepslate (MC y ≤ 0) z pasmem przejścia do kamienia,
/// rudy wg głębokości (głębokie warianty w deepslate) i żyły skał.
pub fn deep_block(world_x: i32, y: i32, world_z: i32, seed: u64) -> Block {
    let ore_hash = hash(world_x as i64, y as i64, world_z as i64, seed ^ 0x7777);

    if y < DEEP_TRANSITION_TOP_Y {
        // Podłoże deepslate + pasmo przejściowe 64..72 (deepslate → kamień/łupek).
        let base = if y < DEEPSLATE_TOP_Y {
            DEEPSLATE
        } else {
            let stone_chance = ((y - DEEPSLATE_TOP_Y) * 100
                / (DEEP_TRANSITION_TOP_Y - DEEPSLATE_TOP_Y)) as u64;
            if ore_hash % 100 < stone_chance {
                if ore_hash % 7 == 0 {
                    TUFF
                } else {
                    Block::STONE
                }
            } else {
                DEEPSLATE
            }
        };
        // Głębokie rudy (warianty deepslate; redstone świeci).
        match ore_hash % 421 {
            0 | 1 if y < 48 => DEEPSLATE_DIAMOND_ORE,
            2..=5 => DEEPSLATE_REDSTONE_ORE,
            6..=8 => DEEPSLATE_GOLD_ORE,
            9..=12 => DEEPSLATE_IRON_ORE,
            13..=15 => DEEPSLATE_COPPER_ORE,
            16 => DEEPSLATE_COAL_ORE,
            17 if y < 64 => LAPIS_ORE,
            _ => base,
        }
    } else {
        // Strefa kamienia: rudy wg głębokości + żyły skał.
        match ore_hash % 241 {
            0 if y < 80 => Block::DIAMOND_ORE,
            1..=3 if y < 88 => REDSTONE_ORE,
            4..=5 if y < 104 => GOLD_ORE,
            6..=7 if y < 120 => LAPIS_ORE,
            8..=11 if y < 160 => Block::IRON_ORE,
            12..=13 if y < 170 => EMERALD_ORE,
            14..=17 if y < 180 => COPPER_ORE,
            18..=23 if y < 200 => Block::COAL_ORE,
            24 => GRANITE,
            25 => DIORITE,
            26 => ANDESITE,
            27 => TUFF,
            28 => GRAVEL,
            _ => Block::STONE,
        }
    }
}

// ── Jaskinie i kopalnie ───────────────────────────────────────────────────

pub enum Carve {
    /// Zostaw normalny blok z wypełniania.
    None,
    /// Wydrąż (powietrze).
    Air,
    /// Wstaw konkretny blok (kopalnia, lawa, porosty).
    Place(Block),
}

/// Jaskinie 3D + kopalnie. Tylko pod powierzchnią (z marginesem), żeby nie
/// przebijać terenu i nie psuć gładkości wysokości.
pub fn carve(seed: u64, world_x: i32, y: i32, world_z: i32, surface_y: usize) -> Carve {
    if y < 7 || y + 3 > surface_y as i32 {
        return Carve::None;
    }
    if let Some(block) = mineshaft_block(seed, world_x, y, world_z) {
        return block;
    }
    if y <= CAVE_TUNNEL_TOP_Y as i32 {
        // Tunele (wstęgi szumu 3D).
        let band = value_noise3(world_x as f32, y as f32, world_z as f32, 26.0, seed ^ 0xCA7E_0001);
        if (band - 0.5).abs() < 0.036 {
            return Carve::Air;
        }
    }
    if y <= CAVE_CHEESE_TOP_Y as i32 {
        // Serowe komory.
        let cheese = value_noise3(world_x as f32, y as f32, world_z as f32, 54.0, seed ^ 0xCA7E_0002);
        if cheese < 0.155 {
            // Dno komory głęboko = jeziorko lawy.
            if y <= 26 {
                let floor_probe = value_noise3(
                    world_x as f32,
                    (y + 1) as f32,
                    world_z as f32,
                    54.0,
                    seed ^ 0xCA7E_0002,
                );
                if floor_probe >= 0.155 {
                    return Carve::Place(Block::LAVA);
                }
            }
            return Carve::Air;
        }
    }
    // Rzadkie porosty na ścianach jaskiń (dekoracja podziemna).
    if y <= CAVE_CHEESE_TOP_Y as i32 {
        let lichen = hash(world_x as i64, y as i64, world_z as i64, seed ^ 0x11C4_0003);
        let air_neighbor = value_noise3(
            world_x as f32,
            y as f32,
            world_z as f32,
            26.0,
            seed ^ 0xCA7E_0001,
        );
        if lichen % 211 == 0 && (air_neighbor - 0.5).abs() < 0.085 {
            return Carve::Place(GLOW_LICHEN);
        }
    }
    Carve::None
}

/// Kopalnie: siatka komór 44×44, poziomy 20..=46, tunele 3×3 z podłogą z
/// bruku, drewnianymi słupami, belkami i latarkami; okazjonalna lawa.
fn mineshaft_block(seed: u64, world_x: i32, y: i32, world_z: i32) -> Option<Carve> {
    if y < MINE_BOTTOM_Y as i32 || y > MINE_TOP_Y as i32 {
        return None;
    }
    const CELL: i32 = 44;
    const BAND_H: i32 = 9;
    let band = (y - MINE_BOTTOM_Y as i32) / BAND_H;
    let cx = world_x.div_euclid(CELL);
    let cz = world_z.div_euclid(CELL);
    let hub = hash(cx as i64, band as i64, cz as i64, seed ^ 0x4D1E_5A54);
    if hub % 100 >= 44 {
        return None;
    }
    let lx = world_x.rem_euclid(CELL);
    let lz = world_z.rem_euclid(CELL);
    let dy = y - 20 - band * BAND_H; // 0..8 w paśmie
    let center = CELL / 2;

    // Korytarz osiowy (3 szeroki, 4 wysoki) albo komora huba (7×7).
    let dir_x = (hub >> 8) & 1 == 0;
    let (along, across) = if dir_x { (lx, lz) } else { (lz, lx) };
    let in_corridor = (center - 1..=center + 1).contains(&across) && (2..=5).contains(&dy);
    let in_hub = (center - 3..=center + 3).contains(&lx)
        && (center - 3..=center + 3).contains(&lz)
        && (2..=6).contains(&dy);
    if !in_corridor && !in_hub {
        return None;
    }

    // Konstrukcja: podłoga, słupy co 6 klocków, belki i latarki.
    let floor_y = 2;
    if dy == floor_y {
        let pool = hash(world_x as i64, y as i64, world_z as i64, seed ^ 0x1A7A_0004);
        if pool % 37 == 0 {
            return Some(Carve::Place(Block::LAVA));
        }
        return Some(Carve::Place(Block::COBBLESTONE));
    }
    let support = along % 6 == 0;
    if support && across == center - 1 {
        return Some(Carve::Place(Block::OAK_PLANKS));
    }
    if support && dy == floor_y + 2 && across == center {
        return Some(Carve::Place(Block::TORCH));
    }
    if support && dy == floor_y + 3 && (center..=center + 1).contains(&across) {
        return Some(Carve::Place(MOSSY_COBBLESTONE));
    }
    // Okazjonalny gruz przy ścianach.
    let rubble = hash(world_x as i64, band as i64, world_z as i64, seed ^ 0x8B1E_0005);
    if rubble % 61 == 0 && across == center + 1 && dy == floor_y + 1 {
        return Some(Carve::Place(GRAVEL));
    }
    Some(Carve::Air)
}

// ── Drzewa o różnych rozmiarach ───────────────────────────────────────────

/// Wielki dąb (7–9 bloków) z szeroką koroną i gałęziami.
pub fn place_big_oak(chunk: &mut ChunkData, x: usize, height: usize, z: usize, seed_hash: u64) {
    let trunk_h = 7 + (seed_hash % 3) as usize;
    for dy in 1..=trunk_h {
        set_tree_trunk(chunk, x as i32, height + dy, z as i32, Block::LOG);
    }
    // Gałęzie.
    for &(dx, dz) in &[(2i32, 0i32), (-2, 0), (0, 2), (0, -2)] {
        if (seed_hash >> (dx + dz + 4)) & 1 == 0 {
            continue;
        }
        set_air_only(chunk, x as i32 + dx, height + trunk_h - 2, z as i32 + dz, Block::LOG);
    }
    for dy in (trunk_h - 2)..=(trunk_h + 2) {
        let radius: i32 = if dy <= trunk_h { 3 } else { 2 };
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                let corner = dx.abs() == radius && dz.abs() == radius;
                if corner && ((dx + dz + x as i32 + z as i32) & 1) == 0 {
                    continue;
                }
                if dy == trunk_h + 2 && dx.abs() + dz.abs() > 2 {
                    continue;
                }
                set_air_only(chunk, x as i32 + dx, height + dy, z as i32 + dz, Block::LEAVES);
            }
        }
    }
}

/// Wielka świerkowa jodła (10–14) — wąski, warstwowy stożek.
pub fn place_giant_spruce(chunk: &mut ChunkData, x: usize, height: usize, z: usize, seed_hash: u64) {
    let trunk_h = 10 + (seed_hash % 5) as usize;
    for dy in 1..=trunk_h {
        set_tree_trunk(chunk, x as i32, height + dy, z as i32, Block::SPRUCE_LOG);
    }
    for dy in 2..=(trunk_h + 1) {
        let from_top = (trunk_h + 1) - dy;
        let radius = match from_top {
            0 | 1 => 0i32,
            2 | 3 => 1,
            4 | 5 | 6 => 2,
            _ => 3,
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

/// Wysoka brzoza (7–9).
pub fn place_tall_birch(chunk: &mut ChunkData, x: usize, height: usize, z: usize, seed_hash: u64) {
    let trunk_h = 7 + (seed_hash % 3) as usize;
    for dy in 1..=trunk_h {
        set_tree_trunk(chunk, x as i32, height + dy, z as i32, Block::BIRCH_LOG);
    }
    for dy in (trunk_h - 2)..=(trunk_h + 2) {
        let radius: i32 = if dy <= trunk_h { 2 } else { 1 };
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                if dx.abs() == 2 && dz.abs() == 2 {
                    continue;
                }
                set_air_only(chunk, x as i32 + dx, height + dy, z as i32 + dz, Block::BIRCH_LEAVES);
            }
        }
    }
}

/// Gigantyczna dżungla (14–20) z rozłożystą koroną.
pub fn place_giant_jungle(chunk: &mut ChunkData, x: usize, height: usize, z: usize, seed_hash: u64) {
    let trunk_h = 14 + (seed_hash % 7) as usize;
    for dy in 1..=trunk_h {
        set_tree_trunk(chunk, x as i32, height + dy, z as i32, Block::JUNGLE_LOG);
    }
    for dy in (trunk_h - 3)..=(trunk_h + 3) {
        let radius: i32 = if dy <= trunk_h { 4 } else { 2 };
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                if dx.abs() == radius && dz.abs() == radius {
                    continue;
                }
                if dy > trunk_h && dx.abs() + dz.abs() > radius {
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

// ── Dekoracje i sadzenie (wołane z generate_chunk) ────────────────────────

/// Sadzenie drzew + dekoracji powierzchniowych dla całej zawartości chunka.
pub fn decorate(chunk: &mut ChunkData, seed: u64) {
    for x in 0..W {
        for z in 0..D {
            let world_x = chunk.cx * W as i32 + x as i32;
            let world_z = chunk.cz * D as i32 + z as i32;
            let c = climate_at(seed, world_x, world_z);
            let height = c.height;
            if height <= SEA_LEVEL || height + 12 >= H || c.cont < 0.30 {
                continue;
            }
            if chunk.get(x as i32, height as i32 + 1, z as i32) != Block::AIR {
                continue;
            }
            let feat_hash = hash(world_x as i64, 0, world_z as i64, seed);
            let deco_hash = hash(world_x as i64, 1, world_z as i64, seed ^ 0xDEC0_1234);
            place_tree(chunk, &c, x, height, z, feat_hash);
            place_ground_deco(chunk, &c, x, height, z, feat_hash, deco_hash);
        }
    }
}

fn place_tree(
    chunk: &mut ChunkData,
    c: &Climate,
    x: usize,
    height: usize,
    z: usize,
    feat_hash: u64,
) {
    let big = (feat_hash >> 7) % 4 == 0;
    let crowded = has_nearby_tree(chunk, x, height, z);
    match c.biome {
        Biome::Forest => {
            if feat_hash % 47 == 0 && !crowded {
                if big {
                    place_big_oak(chunk, x, height, z, feat_hash);
                } else {
                    place_leaf_tree(chunk, x, height, z, Block::LOG, Block::LEAVES);
                }
            }
        }
        Biome::FlowerFields | Biome::Plains => {
            if feat_hash % 193 == 0 && !crowded {
                if big {
                    place_big_oak(chunk, x, height, z, feat_hash);
                } else {
                    place_leaf_tree(chunk, x, height, z, Block::LOG, Block::LEAVES);
                }
            }
        }
        Biome::BirchForest => {
            if feat_hash % 53 == 0 && !crowded {
                if big {
                    place_tall_birch(chunk, x, height, z, feat_hash);
                } else {
                    place_leaf_tree(chunk, x, height, z, Block::BIRCH_LOG, Block::BIRCH_LEAVES);
                }
            }
        }
        Biome::DarkForest => {
            if feat_hash % 33 == 0 && !crowded {
                place_dark_oak_tree(chunk, x, height, z);
            }
        }
        Biome::Taiga | Biome::SnowyTaiga => {
            if feat_hash % 53 == 0 && !crowded {
                if big {
                    place_giant_spruce(chunk, x, height, z, feat_hash);
                } else {
                    place_spruce_tree(chunk, x, height, z);
                }
            }
        }
        Biome::SnowyPlains | Biome::Tundra => {
            if feat_hash % 151 == 0 && !crowded {
                if big {
                    place_giant_spruce(chunk, x, height, z, feat_hash);
                } else {
                    place_spruce_tree(chunk, x, height, z);
                }
            }
        }
        Biome::AlpineMeadow | Biome::WindsweptHills => {
            if height < TREE_LINE_Y && feat_hash % 127 == 0 && !crowded {
                place_spruce_tree(chunk, x, height, z);
            }
        }
        Biome::Mountains | Biome::SnowyMountains => {
            if height < TREE_LINE_Y && feat_hash % 127 == 0 && !crowded {
                place_spruce_tree(chunk, x, height, z);
            }
        }
        Biome::IceSpikes => {
            if feat_hash % 61 == 0 && !crowded {
                place_ice_spike(chunk, x, height, z, feat_hash);
            }
        }
        Biome::CherryGrove => {
            if feat_hash % 59 == 0 && !crowded {
                place_cherry_tree(chunk, x, height, z);
            }
        }
        Biome::Savanna | Biome::Steppe => {
            if feat_hash % 83 == 0 && !crowded {
                place_acacia_tree(chunk, x, height, z, feat_hash);
            }
        }
        Biome::Jungle => {
            if feat_hash % 37 == 0 && !crowded {
                if big {
                    place_giant_jungle(chunk, x, height, z, feat_hash);
                } else {
                    place_jungle_tree(chunk, x, height, z, feat_hash);
                }
            }
        }
        Biome::SparseJungle => {
            if feat_hash % 71 == 0 && !crowded {
                place_jungle_tree(chunk, x, height, z, feat_hash);
            }
        }
        Biome::Swamp | Biome::Bog => {
            if feat_hash % 67 == 0 && !crowded {
                place_dark_oak_tree(chunk, x, height, z);
            }
        }
        Biome::Desert => {
            if feat_hash % 19 == 0 {
                let adjacent = [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)].into_iter().any(|(dx, dz)| {
                    (1..=3).any(|dy| {
                        chunk.get(x as i32 + dx, (height + dy) as i32, z as i32 + dz) == Block::CACTUS
                    })
                });
                if !adjacent {
                    let h = 2 + ((feat_hash >> 3) % 3) as usize;
                    for dy in 1..=h {
                        chunk.set(x, height + dy, z, Block::CACTUS);
                    }
                }
            }
        }
        Biome::Badlands | Biome::Canyon => {
            if feat_hash % 43 == 0 {
                let adjacent = [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)].into_iter().any(|(dx, dz)| {
                    (1..=3).any(|dy| {
                        chunk.get(x as i32 + dx, (height + dy) as i32, z as i32 + dz) == Block::CACTUS
                    })
                });
                if !adjacent {
                    let h = 2 + ((feat_hash >> 3) % 2) as usize;
                    for dy in 1..=h {
                        chunk.set(x, height + dy, z, Block::CACTUS);
                    }
                }
            }
        }
        _ => {}
    }
}

fn place_ground_deco(
    chunk: &mut ChunkData,
    c: &Climate,
    x: usize,
    height: usize,
    z: usize,
    feat_hash: u64,
    deco_hash: u64,
) {
    let dy = height + 1;
    if dy >= H {
        return;
    }
    let surface = chunk.get(x as i32, height as i32, z as i32);
    let grassy = matches!(
        surface,
        Block::GRASS | Block::MOSS_BLOCK | Block::PODZOL
    );
    let sandy = matches!(surface, Block::SAND | Block::RED_SAND | Block::SANDSTONE);
    let stony = surface.is_stone_like() || surface == GRAVEL;
    match c.biome {
        Biome::Plains => {
            if grassy {
                match deco_hash % 180 {
                    0..=28 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    29..=32 => chunk.set(x, dy, z, Block::FLOWER_RED),
                    33..=36 => chunk.set(x, dy, z, Block::FLOWER_YELLOW),
                    37 => chunk.set(x, dy, z, Block::PEBBLES),
                    38 => chunk.set(x, dy, z, PUMPKIN),
                    _ => {}
                }
            }
        }
        Biome::FlowerFields => {
            if grassy {
                match deco_hash % 120 {
                    0..=24 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    25..=34 => chunk.set(x, dy, z, Block::FLOWER_RED),
                    35..=44 => chunk.set(x, dy, z, Block::FLOWER_YELLOW),
                    45..=49 => chunk.set(x, dy, z, Block::PINK_TULIP),
                    50..=53 => chunk.set(x, dy, z, Block::BLUE_ORCHID),
                    _ => {}
                }
            }
        }
        Biome::Forest | Biome::BirchForest => {
            if grassy {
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
        Biome::DarkForest => {
            if grassy {
                match deco_hash % 160 {
                    0..=18 => chunk.set(x, dy, z, Block::FERN),
                    19..=22 => chunk.set(x, dy, z, Block::BUSH),
                    23..=26 => chunk.set(x, dy, z, BROWN_MUSHROOM),
                    27..=29 => chunk.set(x, dy, z, RED_MUSHROOM),
                    _ => {}
                }
            }
        }
        Biome::Taiga | Biome::SnowyTaiga => {
            if grassy {
                match deco_hash % 160 {
                    0..=16 => chunk.set(x, dy, z, Block::FERN),
                    17..=20 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    21 => chunk.set(x, dy, z, Block::PEBBLES),
                    _ => {}
                }
            }
        }
        Biome::AlpineMeadow => {
            if grassy {
                match deco_hash % 140 {
                    0..=24 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    25..=30 => chunk.set(x, dy, z, Block::FLOWER_YELLOW),
                    31..=34 => chunk.set(x, dy, z, Block::PINK_TULIP),
                    35..=37 => chunk.set(x, dy, z, Block::BLUE_ORCHID),
                    38..=41 => chunk.set(x, dy, z, Block::PEBBLES),
                    _ => {}
                }
            }
        }
        Biome::WindsweptHills => {
            if grassy || stony {
                match deco_hash % 150 {
                    0..=10 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    11..=17 => chunk.set(x, dy, z, Block::SMALL_ROCK),
                    18..=22 => chunk.set(x, dy, z, Block::PEBBLES),
                    _ => {}
                }
            }
        }
        Biome::Steppe => {
            if grassy {
                match deco_hash % 150 {
                    0..=8 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    9..=13 => chunk.set(x, dy, z, Block::DEAD_BUSH),
                    14..=18 => chunk.set(x, dy, z, Block::SMALL_ROCK),
                    19 => chunk.set(x, dy, z, Block::PEBBLES),
                    _ => {}
                }
            }
        }
        Biome::Savanna => {
            if grassy {
                match deco_hash % 140 {
                    0..=18 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    19..=23 => chunk.set(x, dy, z, Block::DEAD_BUSH),
                    _ => {}
                }
            }
        }
        Biome::Desert | Biome::Dunes => {
            if sandy {
                match deco_hash % 190 {
                    0..=3 => chunk.set(x, dy, z, Block::DEAD_BUSH),
                    4 => chunk.set(x, dy, z, Block::PEBBLES),
                    _ => {}
                }
            }
        }
        Biome::Badlands | Biome::Canyon => {
            if sandy || stony {
                match deco_hash % 160 {
                    0..=4 => chunk.set(x, dy, z, Block::DEAD_BUSH),
                    5..=7 => chunk.set(x, dy, z, Block::SMALL_ROCK),
                    _ => {}
                }
            }
        }
        Biome::Swamp | Biome::Bog => {
            if grassy {
                match deco_hash % 130 {
                    0..=12 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    13..=18 => chunk.set(x, dy, z, Block::FERN),
                    19..=22 => chunk.set(x, dy, z, BROWN_MUSHROOM),
                    23..=25 => chunk.set(x, dy, z, RED_MUSHROOM),
                    26..=28 => chunk.set(x, dy, z, Block::BLUE_ORCHID),
                    29 => chunk.set(x, dy, z, Block::BUSH),
                    _ => {}
                }
            }
        }
        Biome::Jungle | Biome::SparseJungle => {
            if grassy {
                match deco_hash % 140 {
                    0..=18 => chunk.set(x, dy, z, Block::FERN),
                    19..=22 => chunk.set(x, dy, z, Block::TALL_GRASS),
                    23..=25 => chunk.set(x, dy, z, Block::BUSH),
                    _ => {}
                }
            }
        }
        Biome::SnowyPlains | Biome::Tundra | Biome::IceSpikes => {
            if stony || grassy {
                match deco_hash % 170 {
                    0..=3 => chunk.set(x, dy, z, Block::SMALL_ROCK),
                    4 => chunk.set(x, dy, z, Block::PEBBLES),
                    _ => {}
                }
            }
        }
        Biome::Mountains | Biome::SnowyMountains | Biome::StonyPeaks => {
            if stony {
                match deco_hash % 170 {
                    0..=6 => chunk.set(x, dy, z, Block::SMALL_ROCK),
                    7..=10 => chunk.set(x, dy, z, Block::PEBBLES),
                    _ => {}
                }
            }
        }
        Biome::Volcanic => {
            // Im "dziwniejszy" teren, tym więcej gruzu.
            let extra = (c.weird * 24.0) as u64;
            match deco_hash % (170 - extra.min(40)) {
                0..=6 => chunk.set(x, dy, z, Block::PEBBLES),
                7..=10 => chunk.set(x, dy, z, Block::DEAD_BUSH),
                _ => {}
            }
        }
        _ => {}
    }
    // Wspólne: rzadkie krzaki na wilgotnej trawie.
    if grassy && feat_hash % 211 == 0 && c.moist > 0.35 {
        chunk.set(x, dy, z, Block::BUSH);
    }
    // Brzegi rzek: kwiaty i łąki.
    if grassy && c.river > 0.32 && deco_hash % 97 == 0 {
        chunk.set(x, dy, z, Block::BLUE_ORCHID);
    }
    // Kamienne grzbiety: więcej luźnych skał.
    if stony && c.ridge > 0.52 && deco_hash % 89 == 0 {
        chunk.set(x, dy, z, Block::SMALL_ROCK);
    }
    // Mroźne światy: mniej drobnych roślin, więcej kamieni.
    if c.temp < 0.22 && stony && deco_hash % 71 == 0 {
        chunk.set(x, dy, z, Block::PEBBLES);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snowy_plains_generate_full_sized_spruce_trees() {
        let mut chunk = ChunkData::new(0, 0);
        let climate = Climate {
            biome: Biome::SnowyPlains,
            height: 10,
            temp: 0.1,
            moist: 0.5,
            cont: 0.5,
            ridge: 0.0,
            weird: 0.0,
            river: 0.0,
        };

        place_tree(&mut chunk, &climate, 8, 10, 8, 151);

        assert_eq!(chunk.get(8, 16, 8), Block::SPRUCE_LOG);
        assert_eq!(chunk.get(8, 17, 8), Block::SPRUCE_LEAVES);
    }

    #[test]
    fn giant_spruce_has_a_leaf_cap_above_its_trunk() {
        let mut chunk = ChunkData::new(0, 0);
        chunk.set(8, 19, 8, Block::SPRUCE_LEAVES);

        place_giant_spruce(&mut chunk, 8, 10, 8, 0);

        assert_eq!(chunk.get(8, 19, 8), Block::SPRUCE_LEAVES);
        assert_eq!(chunk.get(8, 20, 8), Block::SPRUCE_LOG);
        assert_eq!(chunk.get(8, 21, 8), Block::SPRUCE_LEAVES);
    }

    #[test]
    fn all_biomes_have_names() {
        for biome in [
            Biome::SnowyPlains,
            Biome::Tundra,
            Biome::IceSpikes,
            Biome::SnowyTaiga,
            Biome::Taiga,
            Biome::Mountains,
            Biome::SnowyMountains,
            Biome::StonyPeaks,
            Biome::AlpineMeadow,
            Biome::WindsweptHills,
            Biome::Plains,
            Biome::FlowerFields,
            Biome::Forest,
            Biome::BirchForest,
            Biome::DarkForest,
            Biome::CherryGrove,
            Biome::Steppe,
            Biome::Savanna,
            Biome::Desert,
            Biome::Dunes,
            Biome::Badlands,
            Biome::Canyon,
            Biome::Volcanic,
            Biome::Swamp,
            Biome::Bog,
            Biome::Jungle,
            Biome::SparseJungle,
            Biome::Ocean,
            Biome::DeepOcean,
        ] {
            assert!(!biome.name().is_empty());
        }
    }

    #[test]
    fn mineshaft_is_deterministic() {
        // y=45 leży w paśmie kopalń (32..=104).
        let a = mineshaft_block(0xC0FFEE, 45, 45, 45);
        let b = mineshaft_block(0xC0FFEE, 45, 45, 45);
        match (a, b) {
            (Some(x), Some(y)) => assert_eq!(
                std::mem::discriminant(&x),
                std::mem::discriminant(&y)
            ),
            (None, None) => {}
            _ => panic!("mineshaft not deterministic"),
        }
    }

    #[test]
    fn cave_carve_stays_underground() {
        // Nad powierzchnią nigdy nie drążymy.
        assert!(matches!(
            carve(0xC0FFEE, 10, 130, 10, 129),
            Carve::None
        ));
    }
}
