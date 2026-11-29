use crate::world::{Block, ChunkData, D, H, W};
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Copy, Debug)]
struct GlobalPos {
    cx: i32,
    cz: i32,
    x: usize,
    y: usize,
    z: usize,
}

pub fn propagate_world(loaded: &mut HashMap<(i32, i32), ChunkData>) {
    let mut sky_q: VecDeque<(GlobalPos, u8)> = VecDeque::with_capacity(1024);
    let mut blk_q: VecDeque<(GlobalPos, u8)> = VecDeque::with_capacity(512);

    let keys: Vec<(i32, i32)> = loaded.keys().cloned().collect();

    for &(cx, cz) in &keys {
        if let Some(chunk) = loaded.get_mut(&(cx, cz)) {
            chunk.sky.fill(0);
            chunk.block_light.fill(0);
        }
    }

    for &(cx, cz) in &keys {
        for z in 0..D {
            for x in 0..W {
                let mut light = 15u8;
                for y in (0..H).rev() {
                    let idx = ChunkData::idx(x, y, z);
                    let chunk = loaded.get(&(cx, cz)).unwrap();
                    let b = chunk.blocks[idx];

                    if b == Block::TORCH {
                        let chunk_mut = loaded.get_mut(&(cx, cz)).unwrap();
                        chunk_mut.block_light[idx] = 14;
                        blk_q.push_back((GlobalPos { cx, cz, x, y, z }, 14));
                    }

                    if b.is_opaque() {
                        if matches!(
                            b,
                            Block::LEAVES | Block::SPRUCE_LEAVES | Block::BIRCH_LEAVES
                        ) {
                            light = light.saturating_sub(2);
                        } else {
                            light = 0;
                        }
                    } else if matches!(b, Block::WATER | Block::ICE) {
                        light = light.saturating_sub(2);
                    }

                    let chunk_mut = loaded.get_mut(&(cx, cz)).unwrap();
                    chunk_mut.sky[idx] = light;
                    if light > 1
                        && (!b.is_opaque()
                            || matches!(
                                b,
                                Block::LEAVES | Block::SPRUCE_LEAVES | Block::BIRCH_LEAVES
                            ))
                    {
                        sky_q.push_back((GlobalPos { cx, cz, x, y, z }, light));
                    }
                }
            }
        }
    }

    while let Some((pos, l)) = sky_q.pop_front() {
        if l <= 1 {
            continue;
        }
        let nl = l - 1;

        for (dx, dy, dz) in [
            (1i32, 0i32, 0i32),
            (-1, 0, 0),
            (0, 1, 0),
            (0, -1, 0),
            (0, 0, 1),
            (0, 0, -1),
        ] {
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

            let ux = t_x as usize;
            let uy = target_y as usize;
            let uz = t_z as usize;

            if let Some(target_chunk) = loaded.get(&(t_cx, t_cz)) {
                let i = ChunkData::idx(ux, uy, uz);
                let b = target_chunk.blocks[i];
                let step_light = if b.is_opaque() {
                    if matches!(
                        b,
                        Block::LEAVES | Block::SPRUCE_LEAVES | Block::BIRCH_LEAVES
                    ) {
                        nl.saturating_sub(1)
                    } else {
                        0
                    }
                } else {
                    nl
                };

                if step_light > 0 && target_chunk.sky[i] < step_light {
                    let mut_chunk = loaded.get_mut(&(t_cx, t_cz)).unwrap();
                    mut_chunk.sky[i] = step_light;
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

        for (dx, dy, dz) in [
            (1i32, 0i32, 0i32),
            (-1, 0, 0),
            (0, 1, 0),
            (0, -1, 0),
            (0, 0, 1),
            (0, 0, -1),
        ] {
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

            let ux = t_x as usize;
            let uy = target_y as usize;
            let uz = t_z as usize;

            if let Some(target_chunk) = loaded.get(&(t_cx, t_cz)) {
                let i = ChunkData::idx(ux, uy, uz);
                let b = target_chunk.blocks[i];
                let step_light = if b.is_opaque() {
                    if matches!(
                        b,
                        Block::LEAVES | Block::SPRUCE_LEAVES | Block::BIRCH_LEAVES
                    ) {
                        nl.saturating_sub(1)
                    } else {
                        0
                    }
                } else {
                    nl
                };
                if step_light > 0 && target_chunk.block_light[i] < step_light {
                    let mut_chunk = loaded.get_mut(&(t_cx, t_cz)).unwrap();
                    mut_chunk.block_light[i] = step_light;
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

pub fn day_factor(time_seconds: f32, day_length: f32) -> f32 {
    let phase = (time_seconds / day_length.max(1.0) * std::f32::consts::TAU)
        .rem_euclid(std::f32::consts::TAU);
    ((phase.sin() + 1.0) * 0.5).clamp(0.04, 1.0)
}
