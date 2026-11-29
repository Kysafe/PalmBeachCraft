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
    mut sample: impl FnMut(IVec3) -> Block,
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
        if b != Block::AIR && b != Block::WATER {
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

pub fn resolve_aabb(
    pos: Vec3,
    velocity: Vec3,
    half: Vec3,
    dt: f32,
    solid: impl Fn(IVec3) -> bool,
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

        let mut hit_coord: Option<i32> = None;
        for x in min.x..=max.x {
            for y in min.y..=max.y {
                for z in min.z..=max.z {
                    let cell = IVec3::new(x, y, z);
                    if !solid(cell) {
                        continue;
                    }
                    // Ignore blocks we were already penetrating so the player cannot get trapped.
                    let tol = 0.01;
                    let leading_ok = if step > 0.0 {
                        cell[axis] as f32 >= position[axis] + half[axis] - tol
                    } else {
                        (cell[axis] + 1) as f32 <= position[axis] - half[axis] + tol
                    };
                    if !leading_ok {
                        continue;
                    }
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

        if let Some(coord) = hit_coord {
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
