//! Conservative rain exposure for RT puddles. Each column stores the top of
//! the highest rain-blocking voxel; unloaded or out-of-range columns stay dry.
use bevy::{prelude::*, render::{extract_component::ExtractComponent, render_resource::ShaderType}};

const SIDE: usize = 64;
const PACKED: usize = SIDE * SIDE / 4;
const UNKNOWN: f32 = crate::world::H as f32 + 2.0;

#[derive(Component, Clone, ExtractComponent, ShaderType)]
#[extract_app(bevy::render::RenderApp)]
pub struct RainExposure {
    /// World x/z of the lower-left column, followed by a validity flag.
    pub origin: Vec4,
    pub heights: [Vec4; PACKED],
}

impl Default for RainExposure {
    fn default() -> Self {
        Self { origin: Vec4::ZERO, heights: [Vec4::splat(UNKNOWN); PACKED] }
    }
}

fn top_rain_blocker(chunk: &crate::world::ChunkData, x: usize, z: usize) -> f32 {
    for y in (0..=chunk.max_nonair_y.min(crate::world::H - 1)).rev() {
        let block = chunk.blocks[crate::world::ChunkData::idx(x, y, z)];
        if (block.solid() || block.is_leaves()) && !block.is_decoration() {
            return y as f32 + 1.0;
        }
    }
    -1.0
}

fn build_exposure(world: &crate::world::VoxelWorld, origin_x: i32, origin_z: i32) -> RainExposure {
    let mut result = RainExposure::default();
    result.origin = Vec4::new(origin_x as f32, origin_z as f32, 1.0, 0.0);
    for z in 0..SIDE {
        for x in 0..SIDE {
            let wx = origin_x + x as i32;
            let wz = origin_z + z as i32;
            let cx = wx.div_euclid(crate::world::W as i32);
            let cz = wz.div_euclid(crate::world::D as i32);
            let Some(chunk) = world.loaded.get(&(cx, cz)) else { continue; };
            let lx = wx.rem_euclid(crate::world::W as i32) as usize;
            let lz = wz.rem_euclid(crate::world::D as i32) as usize;
            let index = z * SIDE + x;
            result.heights[index / 4][index % 4] = top_rain_blocker(chunk, lx, lz);
        }
    }
    result
}

pub fn update_rain_exposure(
    mut commands: Commands,
    time: Res<Time>,
    world: Res<crate::WorldState>,
    weather: Res<crate::weather::WeatherState>,
    mut cameras: Query<(Entity, &Transform, Option<&mut RainExposure>), With<crate::player::Player>>,
    mut next_update: Local<f32>,
) {
    let Ok((entity, transform, current)) = cameras.single_mut() else { return; };
    if current.is_none() {
        commands.entity(entity).insert(RainExposure::default());
        *next_update = 0.0;
        return;
    }
    if !super::rt_active() || weather.wetness() <= 0.01 { return; }
    let now = time.elapsed_secs();
    let ox = transform.translation.x.floor() as i32 - SIDE as i32 / 2;
    let oz = transform.translation.z.floor() as i32 - SIDE as i32 / 2;
    let mut current = current.unwrap();
    // Rebuild on a timer (including block edits/streaming) and immediately if
    // the player has moved well away from the center of the current map.
    let moved = (current.origin.x - ox as f32).abs() > 8.0
        || (current.origin.y - oz as f32).abs() > 8.0;
    if current.origin.z == 0.0 || moved || now >= *next_update {
        *current = build_exposure(&world.0, ox, oz);
        *next_update = now + 0.5;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn solid_and_glass_roofs_block_rain_but_flowers_do_not() {
        let mut chunk = crate::world::ChunkData::new(0, 0);
        chunk.set(2, 5, 2, crate::world::Block::STONE);
        assert_eq!(top_rain_blocker(&chunk, 2, 2), 6.0);
        chunk.set(2, 10, 2, crate::world::Block::from_item_id("glass").unwrap());
        assert_eq!(top_rain_blocker(&chunk, 2, 2), 11.0);
        chunk.set(2, 12, 2, crate::world::Block::FLOWER_RED);
        assert_eq!(top_rain_blocker(&chunk, 2, 2), 11.0);
        chunk.set(2, 10, 2, crate::world::Block::AIR);
        assert_eq!(top_rain_blocker(&chunk, 2, 2), 6.0);
    }
}
