use std::collections::HashSet;

use bevy::prelude::Resource;

use super::chunk::{can_fluid_displace, Block, FluidKind, VoxelWorld, H};

const FLUID_STEP_SECONDS: f32 = 0.20;
const MAX_HORIZONTAL_WATER_LEVEL: u8 = 7;
const MAX_HORIZONTAL_LAVA_LEVEL: u8 = 4;

/// Wall-clock accumulator and slower lava cadence for the world's fluid ticks.
#[derive(Resource, Default)]
pub struct FluidSimulationClock {
    elapsed: f32,
    ticks: u64,
}

impl FluidSimulationClock {
    /// Returns whether lava may advance on this step; water advances every step.
    pub fn advance(&mut self, delta_seconds: f32) -> Option<bool> {
        self.elapsed += delta_seconds.clamp(0.0, 0.5);
        if self.elapsed < FLUID_STEP_SECONDS {
            return None;
        }
        self.elapsed = (self.elapsed - FLUID_STEP_SECONDS).min(FLUID_STEP_SECONDS);
        self.ticks = self.ticks.wrapping_add(1);
        Some(self.ticks % 5 == 0)
    }
}

#[derive(Default)]
pub struct FluidTickResult {
    pub changed_positions: Vec<(i32, i32, i32)>,
    pub needs_light_recompute: bool,
}

/// Advances a bounded number of queued fluid cells. Lava is deferred on the
/// four water-only ticks between its slower Minecraft-like flow steps.
pub fn simulate_queued(
    world: &mut VoxelWorld,
    max_updates: usize,
    advance_lava: bool,
) -> FluidTickResult {
    let mut changed = HashSet::new();
    let mut inspected = 0usize;
    let mut updated = 0usize;
    let mut deferred_lava = Vec::new();
    let inspection_limit = world
        .pending_fluid_update_count()
        .min(max_updates.saturating_mul(4));

    while inspected < inspection_limit && updated < max_updates {
        let Some((x, y, z)) = world.pop_fluid_update() else {
            break;
        };
        inspected += 1;
        let block = world.block_at_world(x, y, z);
        let Some(kind) = block.fluid_kind() else {
            continue;
        };
        if kind == FluidKind::Lava && !advance_lava {
            deferred_lava.push((x, y, z));
            continue;
        }
        updated += 1;
        update_fluid_cell(world, (x, y, z), block, &mut changed);
    }
    for (x, y, z) in deferred_lava {
        world.enqueue_fluid_update(x, y, z);
    }

    let mut changed_positions: Vec<_> = changed.into_iter().collect();
    changed_positions.sort_unstable();
    FluidTickResult {
        needs_light_recompute: !changed_positions.is_empty(),
        changed_positions,
    }
}

fn update_fluid_cell(
    world: &mut VoxelWorld,
    pos: (i32, i32, i32),
    mut block: Block,
    changed: &mut HashSet<(i32, i32, i32)>,
) {
    let Some(kind) = block.fluid_kind() else {
        return;
    };

    if block.is_flowing_fluid() {
        match expected_flow_state(world, pos, block, kind) {
            Some(expected) if expected != block => {
                if !set_fluid_cell(world, pos, expected, changed) {
                    return;
                }
                block = expected;
            }
            Some(_) => {}
            None => {
                set_fluid_cell(world, pos, Block::AIR, changed);
                return;
            }
        }
    }

    spread_from(world, pos, block, changed);
}

fn expected_flow_state(
    world: &VoxelWorld,
    pos: (i32, i32, i32),
    current: Block,
    kind: FluidKind,
) -> Option<Block> {
    let (x, y, z) = pos;
    if kind == FluidKind::Water && can_create_water_source(world, pos) {
        return Some(Block::WATER);
    }

    let above = world.block_at_world(x, y + 1, z);
    if above.fluid_kind() == Some(kind) {
        return Some(Block::flowing(kind, 1, true));
    }

    // At the storage boundary a stream can only arrive from above. Drain old
    // horizontal puddles saved by the former implicit stone floor.
    if y == 0 {
        return None;
    }

    // An unloaded horizontal neighbor is unknown, not empty. Hold the saved
    // state at chunk edges until streaming makes all four sides observable.
    if [(1, 0), (-1, 0), (0, 1), (0, -1)]
        .into_iter()
        .any(|(dx, dz)| !world.is_chunk_loaded(x + dx, z + dz))
    {
        return Some(current);
    }

    let mut best_level = u8::MAX;
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let neighbor = world.block_at_world(x + dx, y, z + dz);
        if neighbor.fluid_kind() != Some(kind) {
            continue;
        }
        let level = if neighbor.is_source_fluid() || neighbor.is_falling_fluid() {
            1
        } else {
            neighbor
                .fluid_level()
                .unwrap_or(MAX_HORIZONTAL_WATER_LEVEL)
                .saturating_add(1)
        };
        best_level = best_level.min(level);
    }

    if best_level <= max_horizontal_level(kind) {
        Some(Block::flowing(kind, best_level, false))
    } else {
        None
    }
}

fn spread_from(
    world: &mut VoxelWorld,
    pos: (i32, i32, i32),
    block: Block,
    changed: &mut HashSet<(i32, i32, i32)>,
) {
    let Some(kind) = block.fluid_kind() else {
        return;
    };
    let (x, y, z) = pos;

    // The last stored cell drains into the void. Do not enqueue cells below
    // the world or treat the storage boundary as a floor for sideways spreading.
    if y == 0 {
        return;
    }

    // Liquids prefer falling down. The falling state stays full-height until it
    // reaches a floor, where it can fan out horizontally.
    if y > 0 {
        let below = (x, y - 1, z);
        if world.is_chunk_loaded(below.0, below.2) {
            let below_block = world.block_at_world(below.0, below.1, below.2);
            if below_block.fluid_kind().is_some_and(|other| other != kind) {
                if let Some(product) = reaction_block(kind, below_block) {
                    set_fluid_cell(world, below, product, changed);
                }
            } else if can_fluid_displace(below_block) {
                flow_into(world, below, kind, 1, true, changed);
                return;
            } else if below_block.fluid_kind() == Some(kind)
                && (block.is_falling_fluid() || below_block.is_falling_fluid())
            {
                // A waterfall column must not fan sideways at each level.
                // Resume horizontal spreading only when it reaches solid ground.
                return;
            }
        } else {
            // Do not let fluids leak into chunks that are not loaded yet.
            return;
        }
    }

    let below = world.block_at_world(x, y - 1, z);
    let supported = below.solid() || below.is_source_fluid();
    if !supported {
        return;
    }

    let level = block.fluid_level().unwrap_or(0);
    let next_level = if block.is_source_fluid() || block.is_falling_fluid() {
        1
    } else {
        level.saturating_add(1)
    };
    if next_level > max_horizontal_level(kind) {
        return;
    }

    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let target = (x + dx, y, z + dz);
        if !world.is_chunk_loaded(target.0, target.2) {
            continue;
        }
        flow_into(world, target, kind, next_level, false, changed);
    }
}

fn flow_into(
    world: &mut VoxelWorld,
    target: (i32, i32, i32),
    kind: FluidKind,
    level: u8,
    falling: bool,
    changed: &mut HashSet<(i32, i32, i32)>,
) {
    if target.1 < 0 || target.1 >= H as i32 || !world.is_chunk_loaded(target.0, target.2) {
        return;
    }

    let existing = world.block_at_world(target.0, target.1, target.2);
    if let Some(existing_kind) = existing.fluid_kind() {
        if existing_kind != kind {
            if let Some(product) = reaction_block(kind, existing) {
                set_fluid_cell(world, target, product, changed);
            }
            return;
        }

        if kind == FluidKind::Water && can_create_water_source(world, target) {
            set_fluid_cell(world, target, Block::WATER, changed);
            return;
        }
        if existing.is_source_fluid() || existing.is_falling_fluid() {
            return;
        }
        if level < existing.fluid_level().unwrap_or(u8::MAX) {
            set_fluid_cell(world, target, Block::flowing(kind, level, falling), changed);
        }
        return;
    }

    if !can_fluid_displace(existing) {
        return;
    }
    if kind == FluidKind::Water && can_create_water_source(world, target) {
        set_fluid_cell(world, target, Block::WATER, changed);
    } else {
        set_fluid_cell(world, target, Block::flowing(kind, level, falling), changed);
    }
}

fn can_create_water_source(world: &VoxelWorld, pos: (i32, i32, i32)) -> bool {
    let (x, y, z) = pos;
    if y <= 0 || !world.is_chunk_loaded(x, z) {
        return false;
    }
    let below = world.block_at_world(x, y - 1, z);
    let supported = below.solid() || (below.is_water() && below.is_source_fluid());
    if !supported {
        return false;
    }

    let source_neighbors = [(1, 0), (-1, 0), (0, 1), (0, -1)]
        .into_iter()
        .filter(|&(dx, dz)| {
            let neighbor = world.block_at_world(x + dx, y, z + dz);
            neighbor.is_water() && neighbor.is_source_fluid()
        })
        .count();
    source_neighbors >= 2
}

fn max_horizontal_level(kind: FluidKind) -> u8 {
    match kind {
        FluidKind::Water => MAX_HORIZONTAL_WATER_LEVEL,
        FluidKind::Lava => MAX_HORIZONTAL_LAVA_LEVEL,
    }
}

/// The mover's direction matters: lava turns contacted water into smooth stone,
/// while water turns flowing lava into cobblestone and source lava into obsidian.
fn reaction_block(moving_kind: FluidKind, target: Block) -> Option<Block> {
    match (moving_kind, target.fluid_kind()) {
        (FluidKind::Lava, Some(FluidKind::Water)) => Some(
            Block::from_item_id("smooth_stone").expect("smooth stone exists in the block catalog"),
        ),
        (FluidKind::Water, Some(FluidKind::Lava)) if target.is_source_fluid() => {
            Some(Block::from_item_id("obsidian").expect("obsidian exists in the block catalog"))
        }
        (FluidKind::Water, Some(FluidKind::Lava)) => Some(Block::COBBLESTONE),
        _ => None,
    }
}

fn set_fluid_cell(
    world: &mut VoxelWorld,
    pos: (i32, i32, i32),
    block: Block,
    changed: &mut HashSet<(i32, i32, i32)>,
) -> bool {
    if world.block_at_world(pos.0, pos.1, pos.2) == block {
        return false;
    }
    if !world.set_block_world(pos.0, pos.1, pos.2, block) {
        return false;
    }
    changed.insert(pos);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{ChunkData, W};
    use std::collections::BTreeMap;

    fn flat_test_world() -> VoxelWorld {
        let mut world = VoxelWorld::new(1, BTreeMap::new());
        let mut chunk = ChunkData::new(0, 0);
        for x in 0..W {
            for z in 0..W {
                chunk.set(x, 5, z, Block::STONE);
            }
        }
        world.loaded.insert((0, 0), chunk);
        world
    }

    fn drain_updates(world: &mut VoxelWorld) {
        for _ in 0..256 {
            if world.pending_fluid_update_count() == 0 {
                break;
            }
            simulate_queued(world, 512, true);
        }
        assert_eq!(
            world.pending_fluid_update_count(),
            0,
            "fluid queue did not settle"
        );
    }

    #[test]
    fn water_can_enter_a_previously_sparse_empty_area() {
        let mut world = VoxelWorld::new(super::super::chunk::SKYBLOCK_SEED, BTreeMap::new());
        for cx in 20..24 {
            let data = world.generate_chunk(cx, 20);
            assert!(!world.insert_streamed_chunk(data, true));
        }
        let x = 21 * W as i32 + 8;
        let z = 20 * W as i32 + 8;
        assert!(world.set_block_world(x, 3, z, Block::WATER));
        drain_updates(&mut world);
        assert!(world.block_at_world(x, 0, z).is_falling_fluid());
        assert_eq!(world.block_at_world(x + 1, 0, z), Block::AIR);
        assert!(world.known_empty.contains(&(23, 20)));
    }

    #[test]
    fn waterfalls_drain_at_world_bottom_without_a_horizontal_puddle() {
        for source in [Block::WATER, Block::LAVA] {
            let mut world = VoxelWorld::new(super::super::chunk::SKYBLOCK_SEED, BTreeMap::new());
            world.loaded.insert((0, 0), ChunkData::new(0, 0));
            assert!(world.set_block_world(8, 4, 8, source));
            drain_updates(&mut world);
            assert!(world.block_at_world(8, 0, 8).is_falling_fluid());
            for (x, z) in [(7, 8), (9, 8), (8, 7), (8, 9)] {
                assert_eq!(world.block_at_world(x, 0, z), Block::AIR);
            }
            assert_eq!(world.block_at_world(8, -1, 8), Block::AIR);
            // A legacy puddle with no inlet above must disappear on its next tick.
            world.set_block_world(9, 0, 8, Block::flowing(source.fluid_kind().unwrap(), 1, false));
            drain_updates(&mut world);
            assert_eq!(world.block_at_world(9, 0, 8), Block::AIR);
            world.set_block_world(8, 4, 8, Block::AIR);
            drain_updates(&mut world);
            assert_eq!(world.block_at_world(8, 0, 8), Block::AIR);
        }
    }

    #[test]
    fn reaction_products_match_the_directional_water_lava_rules() {
        let smooth_stone = Block::from_item_id("smooth_stone").unwrap();
        let obsidian = Block::from_item_id("obsidian").unwrap();
        let flowing_water = Block::flowing_water(3, false);
        let flowing_lava = Block::flowing_lava(3, false);

        assert_eq!(
            reaction_block(FluidKind::Lava, flowing_water),
            Some(smooth_stone)
        );
        assert_eq!(
            reaction_block(FluidKind::Lava, Block::WATER),
            Some(smooth_stone)
        );
        assert_eq!(
            reaction_block(FluidKind::Water, flowing_lava),
            Some(Block::COBBLESTONE)
        );
        assert_eq!(
            reaction_block(FluidKind::Water, Block::LAVA),
            Some(obsidian)
        );
    }

    #[test]
    fn moving_fluids_replace_the_contacting_cell_with_the_directional_product() {
        let mut world = flat_test_world();
        let contacts = [
            (
                (2, 6, 2),
                FluidKind::Lava,
                Block::flowing_water(2, false),
                Block::from_item_id("smooth_stone").unwrap(),
            ),
            (
                (5, 6, 2),
                FluidKind::Lava,
                Block::WATER,
                Block::from_item_id("smooth_stone").unwrap(),
            ),
            (
                (8, 6, 2),
                FluidKind::Water,
                Block::flowing_lava(2, false),
                Block::COBBLESTONE,
            ),
            (
                (11, 6, 2),
                FluidKind::Water,
                Block::LAVA,
                Block::from_item_id("obsidian").unwrap(),
            ),
        ];

        for (pos, moving_kind, target, expected) in contacts {
            assert!(world.set_block_world(pos.0, pos.1, pos.2, target));
            let mut changed = std::collections::HashSet::new();
            flow_into(&mut world, pos, moving_kind, 1, false, &mut changed);
            assert_eq!(world.block_at_world(pos.0, pos.1, pos.2), expected);
            assert!(changed.contains(&pos));
        }
    }

    #[test]
    fn water_flows_outward_with_decreasing_levels_and_stops_after_seven_blocks() {
        let mut world = flat_test_world();
        assert!(world.set_block_world(8, 6, 8, Block::WATER));
        drain_updates(&mut world);

        assert_eq!(
            world.block_at_world(9, 6, 8),
            Block::flowing_water(1, false)
        );
        assert_eq!(
            world.block_at_world(14, 6, 8),
            Block::flowing_water(6, false)
        );
        assert_eq!(
            world.block_at_world(15, 6, 8),
            Block::flowing_water(7, false)
        );
        assert_eq!(world.block_at_world(8, 6, 8), Block::WATER);
        assert_eq!(
            world.block_at_world(8, 6, 9),
            Block::flowing_water(1, false)
        );
    }

    #[test]
    fn removing_a_source_retracts_unsupported_flowing_water() {
        let mut world = flat_test_world();
        assert!(world.set_block_world(8, 6, 8, Block::WATER));
        drain_updates(&mut world);
        assert!(world.set_block_world(8, 6, 8, Block::AIR));
        drain_updates(&mut world);

        assert_eq!(world.block_at_world(8, 6, 8), Block::AIR);
        assert_eq!(world.block_at_world(9, 6, 8), Block::AIR);
        assert_eq!(world.block_at_world(14, 6, 8), Block::AIR);
    }

    #[test]
    fn three_other_sources_refill_a_missing_corner_of_the_four_block_water_square() {
        let mut world = flat_test_world();
        // Fence the 2x2 pool so this test only exercises source formation.
        for y in 6..=6 {
            for offset in 7..=10 {
                for (x, z) in [(offset, 7), (offset, 10), (7, offset), (10, offset)] {
                    world.set_block_world(x, y, z, Block::STONE);
                }
            }
        }
        for (x, z) in [(8, 8), (9, 8), (8, 9), (9, 9)] {
            world.set_block_world(x, 6, z, Block::WATER);
        }
        drain_updates(&mut world);

        assert!(world.set_block_world(9, 6, 9, Block::AIR));
        drain_updates(&mut world);
        assert_eq!(world.block_at_world(9, 6, 9), Block::WATER);
    }

    #[test]
    fn lava_moves_downward_as_full_height_falling_fluid() {
        let mut world = flat_test_world();
        assert!(world.set_block_world(8, 9, 8, Block::LAVA));
        drain_updates(&mut world);

        assert_eq!(world.block_at_world(8, 8, 8), Block::flowing_lava(1, true));
        assert_eq!(world.block_at_world(8, 7, 8), Block::flowing_lava(1, true));
        assert_eq!(world.block_at_world(8, 6, 8), Block::flowing_lava(1, true));
        assert_eq!(world.block_at_world(9, 6, 8), Block::flowing_lava(1, false));
    }

    #[test]
    fn cascading_fluid_resets_horizontal_spread_after_ledge_and_retracts_cleanly() {
        let mut world = flat_test_world();
        for x in 4..=6 {
            for z in 7..=9 {
                assert!(world.set_block_world(x, 6, z, Block::STONE));
            }
        }
        assert!(world.set_block_world(4, 7, 8, Block::LAVA));
        drain_updates(&mut world);

        assert_eq!(world.block_at_world(6, 7, 8), Block::flowing_lava(2, false));
        assert_eq!(world.block_at_world(7, 7, 8), Block::flowing_lava(3, false));
        assert_eq!(world.block_at_world(7, 6, 8), Block::flowing_lava(1, true));
        assert_eq!(world.block_at_world(8, 6, 8), Block::flowing_lava(1, false));
        assert_eq!(
            world.block_at_world(11, 6, 8),
            Block::flowing_lava(4, false)
        );

        assert!(world.set_block_world(4, 7, 8, Block::AIR));
        drain_updates(&mut world);
        assert_eq!(world.block_at_world(7, 6, 8), Block::AIR);
        assert_eq!(world.block_at_world(8, 6, 8), Block::AIR);
        assert_eq!(world.block_at_world(11, 6, 8), Block::AIR);
    }

    #[test]
    fn water_at_a_ledge_forms_a_falling_column() {
        let mut world = flat_test_world();
        assert!(world.set_block_world(9, 5, 8, Block::AIR));
        assert!(world.set_block_world(8, 6, 8, Block::WATER));
        drain_updates(&mut world);

        assert_eq!(
            world.block_at_world(9, 6, 8),
            Block::flowing_water(1, false)
        );
        assert_eq!(world.block_at_world(9, 5, 8), Block::flowing_water(1, true));
    }

    #[test]
    fn water_does_not_fan_out_over_an_existing_falling_column() {
        let mut world = flat_test_world();
        assert!(world.set_block_world(9, 5, 8, Block::flowing_water(1, true)));
        assert!(world.set_block_world(9, 6, 8, Block::flowing_water(1, false)));

        let mut changed = HashSet::new();
        spread_from(
            &mut world,
            (9, 6, 8),
            Block::flowing_water(1, false),
            &mut changed,
        );

        assert_eq!(world.block_at_world(10, 6, 8), Block::AIR);
        assert!(changed.is_empty());
    }
}
