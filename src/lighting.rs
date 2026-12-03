use crate::world::{Block, ChunkData, D, H, W};
use bevy::platform::collections::{HashMap, HashSet};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug)]
struct GlobalPos {
    cx: i32,
    cz: i32,
    x: usize,
    y: usize,
    z: usize,
}

const DIRS: [(i32, i32, i32); 6] = [
    (1, 0, 0),
    (-1, 0, 0),
    (0, 1, 0),
    (0, -1, 0),
    (0, 0, 1),
    (0, 0, -1),
];

#[inline]
fn is_foliage(b: Block) -> bool {
    b.is_leaves()
}

fn is_redstone_ore(b: Block) -> bool {
    b.generated_info()
        .is_some_and(|info| info.item_id.ends_with("redstone_ore"))
}

/// Vanilla block-light levels for luminous blocks (15 = brightest).
pub fn block_emission(b: Block) -> u8 {
    if b == Block::TORCH {
        14
    } else if b.is_lava() {
        15
    } else if is_redstone_ore(b) {
        // Redstone ore glows faintly in the vanilla game too.
        9
    } else if let Some(info) = b.generated_info() {
        match info.item_id {
            "glowstone" | "sea_lantern" | "shroomlight" | "jack_o_lantern" | "lantern"
            | "campfire" | "beacon" => 15,
            "end_rod" => 14,
            "soul_torch" | "soul_lantern" | "soul_campfire" | "crying_obsidian" => 10,
            "redstone_torch" => 7,
            "glow_lichen" => 7,
            "magma_block" => 3,
            id if id.ends_with("_froglight") => 15,
            id if id.ends_with("_lantern") => 15,
            _ => 0,
        }
    } else {
        0
    }
}

/// Light carried by an inventory item, using the same emission levels as placed blocks.
/// Filled lava buckets are the one light source that is not itself a placeable block.
pub fn held_light_profile(item_id: &str) -> Option<(u8, [f32; 3])> {
    let id = item_id.rsplit(':').next().unwrap_or(item_id);
    let block = Block::from_item_id(id).or_else(|| Block::from_bucket_item(id))?;
    let level = block_emission(block);
    if level == 0 {
        return None;
    }
    let color = match id {
        "soul_torch" | "soul_lantern" | "soul_campfire" => [0.22, 0.55, 1.0],
        "sea_lantern" | "beacon" | "verdant_froglight" => [0.45, 0.92, 0.82],
        "pearlescent_froglight" | "crying_obsidian" => [0.65, 0.35, 1.0],
        "glow_lichen" => [0.55, 0.85, 0.28],
        "redstone_torch" | "redstone_ore" | "deepslate_redstone_ore" => [1.0, 0.18, 0.08],
        "lava_bucket" | "magma_block" | "shroomlight" => [1.0, 0.42, 0.12],
        _ => [1.0, 0.73, 0.42],
    };
    Some((level, color))
}

#[inline]
fn light_through(b: Block, nl: u8) -> u8 {
    if b.is_opaque() {
        if is_foliage(b) || b.is_fluid() {
            nl.saturating_sub(1)
        } else {
            0
        }
    } else {
        nl
    }
}

fn seed_chunk_columns(
    chunk: &mut ChunkData,
    cx: i32,
    cz: i32,
    sky_q: &mut VecDeque<(GlobalPos, u8)>,
    blk_q: &mut VecDeque<(GlobalPos, u8)>,
) {
    // Powietrze powyżej najwyższego nie-powietrznego bloku ma sky=15 —
    // ustawiamy to wypełnieniem i skanujemy kolumny tylko do max_nonair_y
    // (oszczędność ~40% pętli przy H=384; wynik identyczny).
    chunk.sky.fill(15);
    chunk.block_light.fill(0);
    let scan_h = (chunk.max_nonair_y + 1).min(H);
    for z in 0..D {
        for x in 0..W {
            let mut light = 15u8;
            for y in (0..scan_h).rev() {
                let idx = ChunkData::idx(x, y, z);
                let b = chunk.blocks[idx];

                let emission = block_emission(b);
                if emission > 0 {
                    chunk.block_light[idx] = emission;
                    blk_q.push_back((GlobalPos { cx, cz, x, y, z }, emission));
                }

                if b.is_opaque() {
                    if is_foliage(b) || b.is_fluid() {
                        light = light.saturating_sub(2);
                    } else {
                        light = 0;
                    }
                } else if b.is_water() || b == Block::ICE {
                    light = light.saturating_sub(2);
                }

                chunk.sky[idx] = light;
                if light > 1 && (!b.is_opaque() || is_foliage(b) || b.is_fluid()) {
                    sky_q.push_back((GlobalPos { cx, cz, x, y, z }, light));
                }
            }
        }
    }
}

fn run_queues(
    loaded: &mut HashMap<(i32, i32), ChunkData>,
    sky_q: &mut VecDeque<(GlobalPos, u8)>,
    blk_q: &mut VecDeque<(GlobalPos, u8)>,
    allowed: Option<&HashSet<(i32, i32)>>,
    modified: &mut HashSet<(i32, i32)>,
) {
    while let Some((pos, l)) = sky_q.pop_front() {
        if l <= 1 {
            continue;
        }
        let nl = l - 1;
        for (dx, dy, dz) in DIRS {
            let target_x = pos.x as i32 + dx;
            let target_y = pos.y as i32 + dy;
            let target_z = pos.z as i32 + dz;
            if target_y < 0 || target_y >= H as i32 {
                continue;
            }
            let (mut t_cx, mut t_cz) = (pos.cx, pos.cz);
            let mut t_x = target_x;
            let mut t_z = target_z;
            if target_x < 0 {
                t_cx -= 1;
                t_x = W as i32 - 1;
            } else if target_x >= W as i32 {
                t_cx += 1;
                t_x = 0;
            }
            if target_z < 0 {
                t_cz -= 1;
                t_z = D as i32 - 1;
            } else if target_z >= D as i32 {
                t_cz += 1;
                t_z = 0;
            }
            if let Some(allow) = allowed {
                if !allow.contains(&(t_cx, t_cz)) {
                    continue;
                }
            }
            let (ux, uy, uz) = (t_x as usize, target_y as usize, t_z as usize);
            if let Some(target_chunk) = loaded.get_mut(&(t_cx, t_cz)) {
                let i = ChunkData::idx(ux, uy, uz);
                let step_light = light_through(target_chunk.blocks[i], nl);
                if step_light > 0 && target_chunk.sky[i] < step_light {
                    target_chunk.sky[i] = step_light;
                    modified.insert((t_cx, t_cz));
                    sky_q.push_back((
                        GlobalPos {
                            cx: t_cx,
                            cz: t_cz,
                            x: ux,
                            y: uy,
                            z: uz,
                        },
                        step_light,
                    ));
                }
            }
        }
    }

    while let Some((pos, l)) = blk_q.pop_front() {
        if l <= 1 {
            continue;
        }
        let nl = l - 1;
        for (dx, dy, dz) in DIRS {
            let target_x = pos.x as i32 + dx;
            let target_y = pos.y as i32 + dy;
            let target_z = pos.z as i32 + dz;
            if target_y < 0 || target_y >= H as i32 {
                continue;
            }
            let (mut t_cx, mut t_cz) = (pos.cx, pos.cz);
            let mut t_x = target_x;
            let mut t_z = target_z;
            if target_x < 0 {
                t_cx -= 1;
                t_x = W as i32 - 1;
            } else if target_x >= W as i32 {
                t_cx += 1;
                t_x = 0;
            }
            if target_z < 0 {
                t_cz -= 1;
                t_z = D as i32 - 1;
            } else if target_z >= D as i32 {
                t_cz += 1;
                t_z = 0;
            }
            if let Some(allow) = allowed {
                if !allow.contains(&(t_cx, t_cz)) {
                    continue;
                }
            }
            let (ux, uy, uz) = (t_x as usize, target_y as usize, t_z as usize);
            if let Some(target_chunk) = loaded.get_mut(&(t_cx, t_cz)) {
                let i = ChunkData::idx(ux, uy, uz);
                let step_light = light_through(target_chunk.blocks[i], nl);
                if step_light > 0 && target_chunk.block_light[i] < step_light {
                    target_chunk.block_light[i] = step_light;
                    modified.insert((t_cx, t_cz));
                    blk_q.push_back((
                        GlobalPos {
                            cx: t_cx,
                            cz: t_cz,
                            x: ux,
                            y: uy,
                            z: uz,
                        },
                        step_light,
                    ));
                }
            }
        }
    }
}

/// Fast single-chunk sky + emissive block-light propagation suitable for worker threads.
pub fn compute_chunk_light(chunk: &mut ChunkData) {
    let mut sky_q: VecDeque<(usize, usize, usize, u8)> = VecDeque::with_capacity(512);
    let mut blk_q: VecDeque<(usize, usize, usize, u8)> = VecDeque::with_capacity(128);
    // Jak w seed_chunk_columns: sky=15 powyżej max_nonair_y z wypełnienia,
    // skanujemy tylko rzeczywisty teren.
    chunk.sky.fill(15);
    chunk.block_light.fill(0);
    let scan_h = (chunk.max_nonair_y + 1).min(H);

    for z in 0..D {
        for x in 0..W {
            let mut light = 15u8;
            for y in (0..scan_h).rev() {
                let idx = ChunkData::idx(x, y, z);
                let b = chunk.blocks[idx];

                let emission = block_emission(b);
                if emission > 0 {
                    chunk.block_light[idx] = emission;
                    blk_q.push_back((x, y, z, emission));
                }

                if b.is_opaque() {
                    if is_foliage(b) || b.is_fluid() {
                        light = light.saturating_sub(2);
                    } else {
                        light = 0;
                    }
                } else if b.is_water() || b == Block::ICE {
                    light = light.saturating_sub(2);
                }

                chunk.sky[idx] = light;
                if light > 1 && (!b.is_opaque() || is_foliage(b) || b.is_fluid()) {
                    sky_q.push_back((x, y, z, light));
                }
            }
        }
    }

    while let Some((x, y, z, l)) = sky_q.pop_front() {
        if l <= 1 {
            continue;
        }
        let nl = l - 1;
        for (dx, dy, dz) in DIRS {
            let nx = x as i32 + dx;
            let ny = y as i32 + dy;
            let nz = z as i32 + dz;
            if nx < 0 || ny < 0 || nz < 0 || nx >= W as i32 || ny >= H as i32 || nz >= D as i32 {
                continue;
            }
            let (ux, uy, uz) = (nx as usize, ny as usize, nz as usize);
            let i = ChunkData::idx(ux, uy, uz);
            let step_light = light_through(chunk.blocks[i], nl);
            if step_light > 0 && chunk.sky[i] < step_light {
                chunk.sky[i] = step_light;
                sky_q.push_back((ux, uy, uz, step_light));
            }
        }
    }

    while let Some((x, y, z, l)) = blk_q.pop_front() {
        if l <= 1 {
            continue;
        }
        let nl = l - 1;
        for (dx, dy, dz) in DIRS {
            let nx = x as i32 + dx;
            let ny = y as i32 + dy;
            let nz = z as i32 + dz;
            if nx < 0 || ny < 0 || nz < 0 || nx >= W as i32 || ny >= H as i32 || nz >= D as i32 {
                continue;
            }
            let (ux, uy, uz) = (nx as usize, ny as usize, nz as usize);
            let i = ChunkData::idx(ux, uy, uz);
            let step_light = light_through(chunk.blocks[i], nl);
            if step_light > 0 && chunk.block_light[i] < step_light {
                chunk.block_light[i] = step_light;
                blk_q.push_back((ux, uy, uz, step_light));
            }
        }
    }
}

/// Full propagation across all currently loaded chunks (used for initial 3x3 spawn area).
pub fn propagate_world(loaded: &mut HashMap<(i32, i32), ChunkData>) {
    let _cpu_span = crate::cpu_profile::span("propagate_world");
    let mut sky_q: VecDeque<(GlobalPos, u8)> = VecDeque::with_capacity(1024);
    let mut blk_q: VecDeque<(GlobalPos, u8)> = VecDeque::with_capacity(512);
    let keys: Vec<(i32, i32)> = loaded.keys().copied().collect();

    for &(cx, cz) in &keys {
        if let Some(chunk) = loaded.get_mut(&(cx, cz)) {
            seed_chunk_columns(chunk, cx, cz, &mut sky_q, &mut blk_q);
        }
    }

    let mut modified = HashSet::new();
    run_queues(loaded, &mut sky_q, &mut blk_q, None, &mut modified);
}

/// Incremental border light propagation when a newly streamed chunk `(cx, cz)` enters `loaded`.
/// Returns any chunk coordinates whose light values changed.
pub fn propagate_border_for_chunk(
    loaded: &mut HashMap<(i32, i32), ChunkData>,
    cx: i32,
    cz: i32,
) -> Vec<(i32, i32)> {
    let mut sky_q: VecDeque<(GlobalPos, u8)> = VecDeque::with_capacity(256);
    let mut blk_q: VecDeque<(GlobalPos, u8)> = VecDeque::with_capacity(128);

    let Some(center) = loaded.get(&(cx, cz)) else {
        return Vec::new();
    };

    // Each streamed chunk already has local lighting. The only new paths are
    // across faces shared with loaded neighbours. Seed donors only if the
    // cell across the seam can actually gain light, then let the existing BFS
    // propagate normally (including into other neighbours).
    for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
        let neighbour_key = (cx + dx, cz + dz);
        let Some(neighbour) = loaded.get(&neighbour_key) else {
            continue;
        };
        let edge_len = if dx != 0 { D } else { W };
        for offset in 0..edge_len {
            let (x, z, nx, nz) = match (dx, dz) {
                (-1, _) => (0, offset, W - 1, offset),
                (1, _) => (W - 1, offset, 0, offset),
                (_, -1) => (offset, 0, offset, D - 1),
                _ => (offset, D - 1, offset, 0),
            };
            for y in 0..H {
                let i = ChunkData::idx(x, y, z);
                let j = ChunkData::idx(nx, y, nz);
                let center_pos = GlobalPos { cx, cz, x, y, z };
                let neighbour_pos = GlobalPos {
                    cx: neighbour_key.0,
                    cz: neighbour_key.1,
                    x: nx,
                    y,
                    z: nz,
                };
                let sky = center.sky[i];
                let near_sky = neighbour.sky[j];
                let block = center.block_light[i];
                let near_block = neighbour.block_light[j];
                let can_cross = |level: u8, target: u8, target_block: Block| {
                    let next = level.saturating_sub(1);
                    next > target && light_through(target_block, next) > target
                };
                if can_cross(sky, near_sky, neighbour.blocks[j]) {
                    sky_q.push_back((center_pos, sky));
                } else if can_cross(near_sky, sky, center.blocks[i]) {
                    sky_q.push_back((neighbour_pos, near_sky));
                }
                if can_cross(block, near_block, neighbour.blocks[j]) {
                    blk_q.push_back((center_pos, block));
                } else if can_cross(near_block, block, center.blocks[i]) {
                    blk_q.push_back((neighbour_pos, near_block));
                }
            }
        }
    }

    let mut modified = HashSet::new();
    run_queues(loaded, &mut sky_q, &mut blk_q, None, &mut modified);
    modified.into_iter().collect()
}

/// Recomputes lighting in the 3x3 chunk neighborhood around `(center_cx, center_cz)` after
/// a block edit, preserving light entering from the outer ring of chunks.
/// Returns chunk coordinates within the 3x3 region whose light arrays changed.
pub fn propagate_local(
    loaded: &mut HashMap<(i32, i32), ChunkData>,
    center_cx: i32,
    center_cz: i32,
) -> Vec<(i32, i32)> {
    let _cpu_span = crate::cpu_profile::span("propagate_local");
    let mut region_keys = Vec::with_capacity(9);
    let mut region_set = HashSet::new();
    for dz in -1..=1 {
        for dx in -1..=1 {
            let key = (center_cx + dx, center_cz + dz);
            if loaded.contains_key(&key) {
                region_keys.push(key);
                region_set.insert(key);
            }
        }
    }

    let mut snapshots: Vec<((i32, i32), Vec<u8>, Vec<u8>)> = Vec::with_capacity(region_keys.len());
    for &key in &region_keys {
        if let Some(chunk) = loaded.get(&key) {
            snapshots.push((key, chunk.sky.clone(), chunk.block_light.clone()));
        }
    }

    let mut sky_q: VecDeque<(GlobalPos, u8)> = VecDeque::with_capacity(1024);
    let mut blk_q: VecDeque<(GlobalPos, u8)> = VecDeque::with_capacity(512);

    for &(cx, cz) in &region_keys {
        if let Some(chunk) = loaded.get_mut(&(cx, cz)) {
            seed_chunk_columns(chunk, cx, cz, &mut sky_q, &mut blk_q);
        }
    }

    // Seed light entering the 3x3 box from the outer ring of chunks.
    let seed_outer_edge = |loaded: &HashMap<(i32, i32), ChunkData>,
                           ocx: i32,
                           ocz: i32,
                           fx: Option<usize>,
                           fz: Option<usize>,
                           sky_q: &mut VecDeque<(GlobalPos, u8)>,
                           blk_q: &mut VecDeque<(GlobalPos, u8)>| {
        let Some(chunk) = loaded.get(&(ocx, ocz)) else {
            return;
        };
        let xs = fx.map(|x| x..=x).unwrap_or(0..=W - 1);
        for x in xs {
            let zs = fz.map(|z| z..=z).unwrap_or(0..=D - 1);
            for z in zs {
                for y in 0..H {
                    let i = ChunkData::idx(x, y, z);
                    if chunk.sky[i] > 1 {
                        sky_q.push_back((
                            GlobalPos {
                                cx: ocx,
                                cz: ocz,
                                x,
                                y,
                                z,
                            },
                            chunk.sky[i],
                        ));
                    }
                    if chunk.block_light[i] > 1 {
                        blk_q.push_back((
                            GlobalPos {
                                cx: ocx,
                                cz: ocz,
                                x,
                                y,
                                z,
                            },
                            chunk.block_light[i],
                        ));
                    }
                }
            }
        }
    };

    for d in -1..=1 {
        seed_outer_edge(
            loaded,
            center_cx - 2,
            center_cz + d,
            Some(W - 1),
            None,
            &mut sky_q,
            &mut blk_q,
        );
        seed_outer_edge(
            loaded,
            center_cx + 2,
            center_cz + d,
            Some(0),
            None,
            &mut sky_q,
            &mut blk_q,
        );
        seed_outer_edge(
            loaded,
            center_cx + d,
            center_cz - 2,
            None,
            Some(D - 1),
            &mut sky_q,
            &mut blk_q,
        );
        seed_outer_edge(
            loaded,
            center_cx + d,
            center_cz + 2,
            None,
            Some(0),
            &mut sky_q,
            &mut blk_q,
        );
    }

    let mut modified = HashSet::new();
    run_queues(
        loaded,
        &mut sky_q,
        &mut blk_q,
        Some(&region_set),
        &mut modified,
    );

    let mut changed = Vec::new();
    for (key, old_sky, old_blk) in snapshots {
        if let Some(chunk) = loaded.get(&key) {
            if chunk.sky != old_sky || chunk.block_light != old_blk {
                changed.push(key);
            }
        }
    }
    changed
}

pub const DAY_LENGTH_SECS: f32 = 1440.0;

pub fn day_factor(time_seconds: f32, day_length: f32) -> f32 {
    let phase = (time_seconds / day_length.max(1.0) * std::f32::consts::TAU)
        .rem_euclid(std::f32::consts::TAU);
    ((phase.sin() + 1.0) * 0.5).clamp(0.04, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_sources_follow_block_emission_and_non_sources_are_dark() {
        for id in ["torch", "minecraft:glowstone", "sea_lantern", "soul_torch", "redstone_torch", "magma_block", "lava_bucket"] {
            assert!(held_light_profile(id).is_some(), "{id} should emit light");
        }
        assert_eq!(held_light_profile("lava_bucket").unwrap().0, 15);
        assert_eq!(held_light_profile("soul_torch").unwrap().0, 10);
        assert_eq!(held_light_profile("redstone_torch").unwrap().0, 7);
        assert!(held_light_profile("stone").is_none());
        assert!(held_light_profile("water_bucket").is_none());
        for info in crate::world::GENERATED_BLOCKS.iter() {
            if let Some(block) = Block::from_item_id(info.item_id) {
                let level = block_emission(block);
                if level > 0 {
                    assert_eq!(held_light_profile(info.item_id).unwrap().0, level, "{}", info.item_id);
                }
            }
        }
    }

    #[test]
    fn streaming_border_light_propagates_across_both_directions() {
        for (source_x, source_lx, target_x, target_lx) in [(0, W - 1, 1, 0), (1, 0, 0, W - 1)] {
            let mut source = ChunkData::new(source_x, 0);
            source.set(source_lx, 8, 8, Block::LAVA);
            compute_chunk_light(&mut source);
            let mut target = ChunkData::new(target_x, 0);
            compute_chunk_light(&mut target);
            let mut loaded = HashMap::from([((source_x, 0), source), ((target_x, 0), target)]);
            let changed = propagate_border_for_chunk(&mut loaded, 0, 0);
            assert!(changed.contains(&(target_x, 0)));
            assert_eq!(loaded[&(target_x, 0)].block_light[ChunkData::idx(target_lx, 8, 8)], 14);
            assert!(propagate_border_for_chunk(&mut loaded, 0, 0).is_empty());
        }
    }

    #[test]
    fn lava_emits_maximum_block_light() {
        let mut chunk = ChunkData::new(0, 0);
        chunk.set(8, 8, 8, Block::LAVA);
        chunk.set(4, 8, 4, Block::flowing_lava(1, false));
        compute_chunk_light(&mut chunk);
        assert_eq!(chunk.block_light[ChunkData::idx(8, 8, 8)], 15);
        assert_eq!(chunk.block_light[ChunkData::idx(9, 8, 8)], 14);
        assert_eq!(chunk.block_light[ChunkData::idx(4, 8, 4)], 15);
        assert_eq!(chunk.block_light[ChunkData::idx(5, 8, 4)], 14);
    }

    #[test]
    fn luminous_generated_blocks_emit_vanilla_light_levels() {
        let find = |id: &str| {
            crate::world::PLACEABLE_BLOCK_ITEMS
                .iter()
                .find(|(item, _)| *item == id)
                .map(|(_, b)| *b)
                .unwrap_or_else(|| panic!("{id} should be placeable"))
        };
        for (id, level) in [
            ("glowstone", 15u8),
            ("sea_lantern", 15),
            ("shroomlight", 15),
            ("jack_o_lantern", 15),
            ("magma_block", 3),
            ("glow_lichen", 7),
        ] {
            let mut chunk = ChunkData::new(0, 0);
            chunk.set(8, 8, 8, find(id));
            compute_chunk_light(&mut chunk);
            assert_eq!(chunk.block_light[ChunkData::idx(8, 8, 8)], level, "{id}");
            assert_eq!(
                chunk.block_light[ChunkData::idx(9, 8, 8)],
                level.saturating_sub(1),
                "{id} falloff"
            );
        }
    }
}
