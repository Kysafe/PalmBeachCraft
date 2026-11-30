use crate::world::{Block, ChunkData};
use bevy::prelude::*;

#[derive(Clone, Copy, Debug)]
pub struct RayHit {
    pub block: IVec3,
    pub previous: IVec3,
    pub distance: f32,
}

pub fn voxel_raycast(
    origin: Vec3,
    direction: Vec3,
    max_distance: f32,
    sample: impl FnMut(IVec3) -> Block,
) -> Option<RayHit> {
    voxel_raycast_with_filter(origin, direction, max_distance, sample, |block| {
        block != Block::AIR && !block.is_fluid()
    })
}

/// DDA raycast with a caller-provided block selection rule. Bucket use can include fluids
/// without making ordinary block targeting stop on water or lava.
pub fn voxel_raycast_with_filter(
    origin: Vec3,
    direction: Vec3,
    max_distance: f32,
    mut sample: impl FnMut(IVec3) -> Block,
    mut accepts_block: impl FnMut(Block) -> bool,
) -> Option<RayHit> {
    let dir = direction.normalize_or_zero();
    if dir == Vec3::ZERO {
        return None;
    }
    let mut cell = origin.floor().as_ivec3();
    let step = IVec3::new(
        dir.x.signum() as i32,
        dir.y.signum() as i32,
        dir.z.signum() as i32,
    );
    let delta = Vec3::new(
        if dir.x == 0.0 {
            f32::INFINITY
        } else {
            (1.0 / dir.x).abs()
        },
        if dir.y == 0.0 {
            f32::INFINITY
        } else {
            (1.0 / dir.y).abs()
        },
        if dir.z == 0.0 {
            f32::INFINITY
        } else {
            (1.0 / dir.z).abs()
        },
    );
    let frac = origin - cell.as_vec3();
    let mut t = Vec3::new(
        if dir.x > 0.0 {
            (1.0 - frac.x) / dir.x
        } else if dir.x < 0.0 {
            -frac.x / dir.x
        } else {
            f32::INFINITY
        },
        if dir.y > 0.0 {
            (1.0 - frac.y) / dir.y
        } else if dir.y < 0.0 {
            -frac.y / dir.y
        } else {
            f32::INFINITY
        },
        if dir.z > 0.0 {
            (1.0 - frac.z) / dir.z
        } else if dir.z < 0.0 {
            -frac.z / dir.z
        } else {
            f32::INFINITY
        },
    );
    let mut prev = cell;
    let mut dist = 0.0;
    for _ in 0..1024 {
        let b = sample(cell);
        if accepts_block(b) {
            return Some(RayHit {
                block: cell,
                previous: prev,
                distance: dist,
            });
        }
        prev = cell;
        if t.x < t.y && t.x < t.z {
            dist = t.x;
            t.x += delta.x;
            cell.x += step.x;
        } else if t.y < t.z {
            dist = t.y;
            t.y += delta.y;
            cell.y += step.y;
        } else {
            dist = t.z;
            t.z += delta.z;
            cell.z += step.z;
        }
        if dist > max_distance {
            return None;
        }
    }
    None
}

pub fn chunk_block(c: &ChunkData, x: i32, y: i32, z: i32) -> Block {
    c.get(x, y, z)
}

/// Axis-aligned collision resolution against solid voxel cells. The
/// `collision_top_at` callback returns a cell's collision top within its own
/// cell in cell units (0..=1], or `None` when the cell does not collide.
/// Partial tops (slabs, closed trapdoors) are walkable surfaces: their sides
/// only block until the feet clear the top, and landing snaps the feet onto
/// the surface itself.
pub fn resolve_aabb(
    pos: Vec3,
    velocity: Vec3,
    half: Vec3,
    dt: f32,
    collision_top_at: impl Fn(IVec3) -> Option<f32>,
) -> (Vec3, Vec3) {
    let mut position = pos;
    let mut resolved_velocity = velocity;
    let epsilon = 0.0005;

    for axis in 0..3 {
        let step = resolved_velocity[axis] * dt;
        if step == 0.0 {
            continue;
        }
        let mut candidate = position;
        candidate[axis] += step;

        let min = (candidate - half + Vec3::splat(epsilon))
            .floor()
            .as_ivec3();
        let max = (candidate + half - Vec3::splat(epsilon))
            .floor()
            .as_ivec3();

        let feet = position.y - half.y + epsilon;
        let mut hit_coord: Option<i32> = None;
        let mut hit_surface: Option<f32> = None;
        for x in min.x..=max.x {
            for y in min.y..=max.y {
                for z in min.z..=max.z {
                    let cell = IVec3::new(x, y, z);
                    let Some(cell_top) = collision_top_at(cell) else {
                        continue;
                    };
                    let top = cell.y as f32 + cell_top;
                    // Walk over partial blocks whose top face is already at or
                    // below the feet (climbing onto slabs and trapdoors).
                    if axis != 1 && feet >= top - 0.01 {
                        continue;
                    }
                    // Ignore blocks we were already penetrating so the player cannot get trapped.
                    let tol = 0.01;
                    let leading_ok = if axis == 1 && step < 0.0 {
                        // Falling only lands on surfaces at or below the feet.
                        top <= feet + tol
                    } else if step > 0.0 {
                        cell[axis] as f32 >= position[axis] + half[axis] - tol
                    } else {
                        (cell[axis] + 1) as f32 <= position[axis] - half[axis] + tol
                    };
                    if !leading_ok {
                        continue;
                    }
                    if axis == 1 && step < 0.0 {
                        // Landing keeps the highest collision top so partial
                        // blocks (slabs, trapdoors) support the player.
                        hit_surface = Some(match hit_surface {
                            None => top,
                            Some(prev) => prev.max(top),
                        });
                    } else {
                        hit_coord = Some(match hit_coord {
                            None => cell[axis],
                            Some(prev) => {
                                if step > 0.0 {
                                    prev.min(cell[axis])
                                } else {
                                    prev.max(cell[axis])
                                }
                            }
                        });
                    }
                }
            }
        }

        if axis == 1 && step < 0.0 {
            if let Some(surface) = hit_surface {
                let snapped = surface + half.y + epsilon;
                if snapped < position.y {
                    position.y = snapped;
                }
                resolved_velocity.y = 0.0;
            } else {
                position = candidate;
            }
        } else if let Some(coord) = hit_coord {
            if step > 0.0 {
                let snapped = coord as f32 - half[axis] - epsilon;
                if snapped > position[axis] {
                    position[axis] = snapped;
                }
            } else {
                let snapped = (coord + 1) as f32 + half[axis] + epsilon;
                if snapped < position[axis] {
                    position[axis] = snapped;
                }
            }
            resolved_velocity[axis] = 0.0;
        } else {
            position = candidate;
        }
    }

    (position, resolved_velocity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_rays_skip_fluids_while_bucket_rays_can_select_them() {
        let origin = Vec3::new(0.2, 0.2, 0.2);
        let direction = Vec3::X;
        let sample = |cell: IVec3| match cell.x {
            1 => Block::WATER,
            2 => Block::LAVA,
            3 => Block::STONE,
            _ => Block::AIR,
        };

        let ordinary = voxel_raycast(origin, direction, 5.0, sample).unwrap();
        assert_eq!(ordinary.block, IVec3::new(3, 0, 0));
        let bucket = voxel_raycast_with_filter(origin, direction, 5.0, sample, |block| {
            block != Block::AIR
        })
        .unwrap();
        assert_eq!(bucket.block, IVec3::new(1, 0, 0));
    }
}
