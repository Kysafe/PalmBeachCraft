use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    mesh::{Indices, PrimitiveTopology},
};

use crate::resource_pack::ATLAS_COLS;

use super::chunk::{Block, ChunkData, D, H, W};

#[derive(Component)]
pub struct ChunkMesh {
    pub cx: i32,
    pub cz: i32,
}

#[derive(Component)]
pub struct ChunkWaterMesh {
    pub cx: i32,
    pub cz: i32,
}

pub struct BuiltMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub colors: Vec<[f32; 4]>,
    pub uvs: Vec<[f32; 2]>,
    pub light_uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

pub struct ChunkMeshes {
    pub opaque: BuiltMesh,
    pub water: BuiltMesh,
}

impl BuiltMesh {
    pub fn to_opaque_mesh(self) -> Mesh {
        if crate::render_engine::rt_active() { self.to_solari_mesh() } else { self.to_bevy_mesh() }
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Solari samples UVs directly at ray hits. Expand each greedy rectangle at
    /// block boundaries, baking the world-projected atlas mapping into UV_0.
    /// No COLOR / UV_1 attributes: Solari requires exactly POSITION/NORMAL/UV/TANGENT.
    fn to_solari_mesh(self) -> Mesh {
        let mut positions = Vec::<[f32; 3]>::new();
        let mut normals = Vec::<[f32; 3]>::new();
        let mut uvs = Vec::<[f32; 2]>::new();
        let mut indices = Vec::<u32>::new();
        for q in 0..self.positions.len() / 4 {
            let first = q * 4;
            let normal = Vec3::from_array(self.normals[first]);
            if self.uvs[first][0] < 5.0 {
                // Torches, plants and decorations already use conventional UVs.
                let base = positions.len() as u32;
                positions.extend_from_slice(&self.positions[first..first + 4]);
                normals.extend_from_slice(&self.normals[first..first + 4]);
                uvs.extend_from_slice(&self.uvs[first..first + 4]);
                indices.extend(self.indices[q * 6..q * 6 + 6].iter()
                    .map(|i| base + *i - first as u32));
                continue;
            }
            let p = Vec3::from_array(self.positions[first]);
            let edge_u = Vec3::from_array(self.positions[first + 1]) - p;
            let edge_v = Vec3::from_array(self.positions[first + 3]) - p;
            let nu = edge_u.length().round().max(1.0) as u32;
            let nv = edge_v.length().round().max(1.0) as u32;
            let du = edge_u / nu as f32;
            let dv = edge_v / nv as f32;
            let project = |p: Vec3| -> Vec2 {
                if normal.y.abs() > 0.5 { p.xz() }
                else if normal.x.abs() > 0.5 { Vec2::new(p.z, -p.y) }
                else { Vec2::new(p.x, -p.y) }
            };
            let tile = Vec2::from_array(self.uvs[first]) - Vec2::splat(10.0);
            // Matches the custom fragment shader's inset exactly.
            let inset = 0.004;
            let span = 1.0 / ATLAS_COLS as f32;
            for v in 0..nv {
                for u in 0..nu {
                    let origin = p + du * u as f32 + dv * v as f32;
                    let quad = [origin, origin + du, origin + du + dv, origin + dv];
                    let cell = project(origin + (du + dv) * 0.5).floor();
                    let base = positions.len() as u32;
                    for point in quad {
                        positions.push(point.to_array());
                        normals.push(normal.to_array());
                        let local = (project(point) - cell).clamp(Vec2::ZERO, Vec2::ONE);
                        uvs.push((tile * span + Vec2::splat(inset) + local * (span - 2.0 * inset)).to_array());
                    }
                    indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
                }
            }
        }
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
        mesh.insert_indices(Indices::U32(indices));
        if self.is_empty() {
            mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, Vec::<[f32; 4]>::new());
        } else {
            mesh.generate_tangents().expect("voxel quads must have non-degenerate atlas UVs");
        }
        mesh.enable_raytracing = true;
        mesh
    }

    /// Compact the raster vertex buffer after quad construction. Different
    /// normals, atlas coordinates, AO, or light data require separate vertices.
    fn share_raster_vertices(&mut self) {
        use bevy::platform::collections::HashMap;

        fn bits<const N: usize>(values: [f32; N]) -> [u32; N] {
            values.map(|value| if value == 0.0 { 0 } else { value.to_bits() })
        }

        let count = self.positions.len();
        let mut vertices = HashMap::with_capacity(count);
        let mut remap = Vec::with_capacity(count);
        let mut unique = 0;
        for old in 0..count {
            let key = (
                bits(self.positions[old]),
                bits(self.normals[old]),
                bits(self.colors[old]),
                bits(self.uvs[old]),
                bits(self.light_uvs[old]),
            );
            let index = *vertices.entry(key).or_insert_with(|| {
                let new = unique;
                unique += 1;
                self.positions[new] = self.positions[old];
                self.normals[new] = self.normals[old];
                self.colors[new] = self.colors[old];
                self.uvs[new] = self.uvs[old];
                self.light_uvs[new] = self.light_uvs[old];
                new as u32
            });
            remap.push(index);
        }

        self.positions.truncate(unique);
        self.normals.truncate(unique);
        self.colors.truncate(unique);
        self.uvs.truncate(unique);
        self.light_uvs.truncate(unique);
        for index in &mut self.indices {
            *index = remap[*index as usize];
        }
    }

    pub fn to_bevy_mesh(mut self) -> Mesh {
        self.share_raster_vertices();
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, self.light_uvs);
        mesh.insert_indices(Indices::U32(self.indices));
        mesh
    }
}

fn empty_built() -> BuiltMesh {
    BuiltMesh {
        positions: Vec::with_capacity(512),
        normals: Vec::with_capacity(512),
        colors: Vec::with_capacity(512),
        uvs: Vec::with_capacity(512),
        light_uvs: Vec::with_capacity(512),
        indices: Vec::with_capacity(768),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct MaskCell {
    slot: u16,
    is_translucent: bool,
    is_leaves: bool,
    lowered_water: bool,
    touches_water: bool,
    water_depth: u8,
    ao: [u8; 4],
    sky_corners: [u8; 4],
    block_corners: [u8; 4],
}

// box_quad corner indices in mask order: (0,0), (1,0), (0,1), (1,1).
const MASK_CORNERS: [[usize; 4]; 6] = [
    [0, 3, 1, 2], [3, 0, 2, 1], [0, 3, 1, 2],
    [1, 2, 0, 3], [3, 0, 2, 1], [0, 3, 1, 2],
];

impl MaskCell {
    fn can_extend(self, other: Self, corners: [usize; 4], du: usize, dv: usize) -> bool {
        if self.slot != other.slot || self.is_translucent != other.is_translucent
            || self.is_leaves != other.is_leaves || self.lowered_water != other.lowered_water
            || self.touches_water != other.touches_water || self.water_depth != other.water_depth
        {
            return false;
        }
        fn follows_plane(
            start: [u8; 4], next: [u8; 4], corners: [usize; 4],
            du: i32, dv: i32, tolerance: i32,
        ) -> bool {
            let [a, b, c, _] = corners.map(|i| i32::from(start[i]));
            let slope_u = b - a;
            let slope_v = c - a;
            for offset in 0..4 {
                let u = (offset & 1) as i32;
                let v = (offset >> 1) as i32;
                let expected = a + (du + u) * slope_u + (dv + v) * slope_v;
                if (i32::from(next[corners[offset]]) - expected).abs() > tolerance {
                    return false;
                }
            }
            true
        }
        let (du, dv) = (du as i32, dv as i32);
        follows_plane(self.ao, self.ao, corners, 0, 0, 0)
            && follows_plane(self.ao, other.ao, corners, du, dv, 0)
            && follows_plane(self.sky_corners, self.sky_corners, corners, 0, 0, 2)
            && follows_plane(self.sky_corners, other.sky_corners, corners, du, dv, 2)
            && follows_plane(self.block_corners, self.block_corners, corners, 0, 0, 2)
            && follows_plane(self.block_corners, other.block_corners, corners, du, dv, 2)
    }
}

#[derive(Clone)]
struct BorderSlice {
    blocks: Vec<Block>,
    sky: Vec<u8>,
    block_light: Vec<u8>,
}

#[derive(Clone)]
struct CornerColumn {
    blocks: Vec<Block>,
    sky: Vec<u8>,
    block_light: Vec<u8>,
}

impl BorderSlice {
    fn from_x(chunk: &ChunkData, x: usize) -> Self {
        let mut blocks = Vec::with_capacity(H * D);
        let mut sky = Vec::with_capacity(H * D);
        let mut block_light = Vec::with_capacity(H * D);
        for y in 0..H {
            for z in 0..D {
                let i = ChunkData::idx(x, y, z);
                blocks.push(chunk.blocks[i]);
                sky.push(chunk.sky[i]);
                block_light.push(chunk.block_light[i]);
            }
        }
        Self {
            blocks,
            sky,
            block_light,
        }
    }

    fn from_z(chunk: &ChunkData, z: usize) -> Self {
        let mut blocks = Vec::with_capacity(H * W);
        let mut sky = Vec::with_capacity(H * W);
        let mut block_light = Vec::with_capacity(H * W);
        for y in 0..H {
            for x in 0..W {
                let i = ChunkData::idx(x, y, z);
                blocks.push(chunk.blocks[i]);
                sky.push(chunk.sky[i]);
                block_light.push(chunk.block_light[i]);
            }
        }
        Self {
            blocks,
            sky,
            block_light,
        }
    }
}

#[derive(Clone)]
pub struct ChunkBorders {
    neg_x: Option<BorderSlice>,
    pos_x: Option<BorderSlice>,
    neg_z: Option<BorderSlice>,
    pos_z: Option<BorderSlice>,
    corners: [Option<CornerColumn>; 4],
}

impl ChunkBorders {
    pub fn from_world(world: &super::chunk::VoxelWorld, cx: i32, cz: i32) -> Self {
        let corner_col = |ncx: i32, ncz: i32, lx: usize, lz: usize| -> Option<CornerColumn> {
            world.loaded.get(&(ncx, ncz)).map(|c| {
                let mut blocks = Vec::with_capacity(H);
                let mut sky = Vec::with_capacity(H);
                let mut block_light = Vec::with_capacity(H);
                for y in 0..H {
                    let i = ChunkData::idx(lx, y, lz);
                    blocks.push(c.blocks[i]);
                    sky.push(c.sky[i]);
                    block_light.push(c.block_light[i]);
                }
                CornerColumn {
                    blocks,
                    sky,
                    block_light,
                }
            })
        };
        Self {
            neg_x: world
                .loaded
                .get(&(cx - 1, cz))
                .map(|c| BorderSlice::from_x(c, W - 1)),
            pos_x: world
                .loaded
                .get(&(cx + 1, cz))
                .map(|c| BorderSlice::from_x(c, 0)),
            neg_z: world
                .loaded
                .get(&(cx, cz - 1))
                .map(|c| BorderSlice::from_z(c, D - 1)),
            pos_z: world
                .loaded
                .get(&(cx, cz + 1))
                .map(|c| BorderSlice::from_z(c, 0)),
            corners: [
                corner_col(cx - 1, cz - 1, W - 1, D - 1),
                corner_col(cx + 1, cz - 1, 0, D - 1),
                corner_col(cx - 1, cz + 1, W - 1, 0),
                corner_col(cx + 1, cz + 1, 0, 0),
            ],
        }
    }
}

trait MeshVoxelSource {
    fn block_at(&self, chunk: &ChunkData, x: i32, y: i32, z: i32) -> Option<Block>;
    fn light_at(&self, chunk: &ChunkData, x: i32, y: i32, z: i32) -> (u8, u8);
}

impl MeshVoxelSource for super::chunk::VoxelWorld {
    #[inline]
    fn block_at(&self, chunk: &ChunkData, x: i32, y: i32, z: i32) -> Option<Block> {
        block_for_mesh(chunk, self, x, y, z)
    }

    #[inline]
    fn light_at(&self, chunk: &ChunkData, x: i32, y: i32, z: i32) -> (u8, u8) {
        light_for_mesh(chunk, self, x, y, z)
    }
}

impl MeshVoxelSource for ChunkBorders {
    #[inline]
    fn block_at(&self, chunk: &ChunkData, x: i32, y: i32, z: i32) -> Option<Block> {
        if y < 0 {
            return Some(Block::STONE);
        }
        if y >= H as i32 {
            return None;
        }
        let uy = y as usize;
        if (0..W as i32).contains(&x) && (0..D as i32).contains(&z) {
            return Some(chunk.blocks[ChunkData::idx(x as usize, uy, z as usize)]);
        }
        if x == -1 && (0..D as i32).contains(&z) {
            return self.neg_x.as_ref().map(|s| s.blocks[uy * D + z as usize]);
        }
        if x == W as i32 && (0..D as i32).contains(&z) {
            return self.pos_x.as_ref().map(|s| s.blocks[uy * D + z as usize]);
        }
        if z == -1 && (0..W as i32).contains(&x) {
            return self.neg_z.as_ref().map(|s| s.blocks[uy * W + x as usize]);
        }
        if z == D as i32 && (0..W as i32).contains(&x) {
            return self.pos_z.as_ref().map(|s| s.blocks[uy * W + x as usize]);
        }
        match (x, z) {
            (-1, -1) => self.corners[0].as_ref().map(|c| c.blocks[uy]),
            (x0, -1) if x0 == W as i32 => self.corners[1].as_ref().map(|c| c.blocks[uy]),
            (-1, z0) if z0 == D as i32 => self.corners[2].as_ref().map(|c| c.blocks[uy]),
            (x0, z0) if x0 == W as i32 && z0 == D as i32 => {
                self.corners[3].as_ref().map(|c| c.blocks[uy])
            }
            _ => None,
        }
    }

    #[inline]
    fn light_at(&self, chunk: &ChunkData, x: i32, y: i32, z: i32) -> (u8, u8) {
        if y < 0 {
            return (0, 0);
        }
        if y >= H as i32 {
            return (15, 0);
        }
        let uy = y as usize;
        if (0..W as i32).contains(&x) && (0..D as i32).contains(&z) {
            let i = ChunkData::idx(x as usize, uy, z as usize);
            return (chunk.sky[i], chunk.block_light[i]);
        }
        if x == -1 && (0..D as i32).contains(&z) {
            return self
                .neg_x
                .as_ref()
                .map(|s| {
                    let i = uy * D + z as usize;
                    (s.sky[i], s.block_light[i])
                })
                .unwrap_or((15, 0));
        }
        if x == W as i32 && (0..D as i32).contains(&z) {
            return self
                .pos_x
                .as_ref()
                .map(|s| {
                    let i = uy * D + z as usize;
                    (s.sky[i], s.block_light[i])
                })
                .unwrap_or((15, 0));
        }
        if z == -1 && (0..W as i32).contains(&x) {
            return self
                .neg_z
                .as_ref()
                .map(|s| {
                    let i = uy * W + x as usize;
                    (s.sky[i], s.block_light[i])
                })
                .unwrap_or((15, 0));
        }
        if z == D as i32 && (0..W as i32).contains(&x) {
            return self
                .pos_z
                .as_ref()
                .map(|s| {
                    let i = uy * W + x as usize;
                    (s.sky[i], s.block_light[i])
                })
                .unwrap_or((15, 0));
        }
        match (x, z) {
            (-1, -1) => self.corners[0]
                .as_ref()
                .map(|c| (c.sky[uy], c.block_light[uy]))
                .unwrap_or((15, 0)),
            (x0, -1) if x0 == W as i32 => self.corners[1]
                .as_ref()
                .map(|c| (c.sky[uy], c.block_light[uy]))
                .unwrap_or((15, 0)),
            (-1, z0) if z0 == D as i32 => self.corners[2]
                .as_ref()
                .map(|c| (c.sky[uy], c.block_light[uy]))
                .unwrap_or((15, 0)),
            (x0, z0) if x0 == W as i32 && z0 == D as i32 => self.corners[3]
                .as_ref()
                .map(|c| (c.sky[uy], c.block_light[uy]))
                .unwrap_or((15, 0)),
            _ => (15, 0),
        }
    }
}

#[inline]
fn solid_for_ao<S: MeshVoxelSource>(
    chunk: &ChunkData,
    source: &S,
    x: i32,
    y: i32,
    z: i32,
) -> bool {
    if y < 0 {
        return true;
    }
    if y >= H as i32 {
        return false;
    }
    match source.block_at(chunk, x, y, z) {
        Some(b) => b.is_opaque_for_culling(),
        None => true,
    }
}

#[inline]
fn light_for_mesh(
    chunk: &ChunkData,
    world: &super::chunk::VoxelWorld,
    x: i32,
    y: i32,
    z: i32,
) -> (u8, u8) {
    if y < 0 {
        return (0, 0);
    }
    if y >= H as i32 {
        return (15, 0);
    }
    if (0..W as i32).contains(&x) && (0..D as i32).contains(&z) {
        let i = ChunkData::idx(x as usize, y as usize, z as usize);
        return (chunk.sky[i], chunk.block_light[i]);
    }
    let world_x = chunk.cx * W as i32 + x;
    let world_z = chunk.cz * D as i32 + z;
    let neighbour_cx = world_x.div_euclid(W as i32);
    let neighbour_cz = world_z.div_euclid(D as i32);
    let local_x = world_x.rem_euclid(W as i32) as usize;
    let local_z = world_z.rem_euclid(D as i32) as usize;
    world
        .loaded
        .get(&(neighbour_cx, neighbour_cz))
        .map(|neighbour| {
            let i = ChunkData::idx(local_x, y as usize, local_z);
            (neighbour.sky[i], neighbour.block_light[i])
        })
        .unwrap_or((15, 0))
}

#[inline]
fn vertex_ao(side1: bool, side2: bool, corner: bool) -> u8 {
    if side1 && side2 {
        0
    } else {
        3u8.saturating_sub(side1 as u8 + side2 as u8 + corner as u8)
    }
}

fn compute_face_ao<S: MeshVoxelSource>(
    chunk: &ChunkData,
    source: &S,
    bx: i32,
    by: i32,
    bz: i32,
    face: usize,
) -> [u8; 4] {
    if bx > 0 && bx < W as i32 - 1 && by > 0 && by < H as i32 - 1 && bz > 0 && bz < D as i32 - 1 {
        let s = |dx: i32, dy: i32, dz: i32| -> bool {
            let idx = ChunkData::idx((bx + dx) as usize, (by + dy) as usize, (bz + dz) as usize);
            chunk.blocks[idx].is_opaque_for_culling()
        };
        return match face {
            0 => [
                vertex_ao(s(1, -1, 0), s(1, 0, -1), s(1, -1, -1)),
                vertex_ao(s(1, 1, 0), s(1, 0, -1), s(1, 1, -1)),
                vertex_ao(s(1, 1, 0), s(1, 0, 1), s(1, 1, 1)),
                vertex_ao(s(1, -1, 0), s(1, 0, 1), s(1, -1, 1)),
            ],
            1 => [
                vertex_ao(s(-1, -1, 0), s(-1, 0, 1), s(-1, -1, 1)),
                vertex_ao(s(-1, 1, 0), s(-1, 0, 1), s(-1, 1, 1)),
                vertex_ao(s(-1, 1, 0), s(-1, 0, -1), s(-1, 1, -1)),
                vertex_ao(s(-1, -1, 0), s(-1, 0, -1), s(-1, -1, -1)),
            ],
            2 => [
                vertex_ao(s(-1, 1, 0), s(0, 1, -1), s(-1, 1, -1)),
                vertex_ao(s(-1, 1, 0), s(0, 1, 1), s(-1, 1, 1)),
                vertex_ao(s(1, 1, 0), s(0, 1, 1), s(1, 1, 1)),
                vertex_ao(s(1, 1, 0), s(0, 1, -1), s(1, 1, -1)),
            ],
            3 => [
                vertex_ao(s(-1, -1, 0), s(0, -1, 1), s(-1, -1, 1)),
                vertex_ao(s(-1, -1, 0), s(0, -1, -1), s(-1, -1, -1)),
                vertex_ao(s(1, -1, 0), s(0, -1, -1), s(1, -1, -1)),
                vertex_ao(s(1, -1, 0), s(0, -1, 1), s(1, -1, 1)),
            ],
            4 => [
                vertex_ao(s(1, 0, 1), s(0, -1, 1), s(1, -1, 1)),
                vertex_ao(s(1, 0, 1), s(0, 1, 1), s(1, 1, 1)),
                vertex_ao(s(-1, 0, 1), s(0, 1, 1), s(-1, 1, 1)),
                vertex_ao(s(-1, 0, 1), s(0, -1, 1), s(-1, -1, 1)),
            ],
            _ => [
                vertex_ao(s(-1, 0, -1), s(0, -1, -1), s(-1, -1, -1)),
                vertex_ao(s(-1, 0, -1), s(0, 1, -1), s(-1, 1, -1)),
                vertex_ao(s(1, 0, -1), s(0, 1, -1), s(1, 1, -1)),
                vertex_ao(s(1, 0, -1), s(0, -1, -1), s(1, -1, -1)),
            ],
        };
    }

    let s = |dx: i32, dy: i32, dz: i32| -> bool {
        solid_for_ao(chunk, source, bx + dx, by + dy, bz + dz)
    };

    match face {
        0 => [
            vertex_ao(s(1, -1, 0), s(1, 0, -1), s(1, -1, -1)),
            vertex_ao(s(1, 1, 0), s(1, 0, -1), s(1, 1, -1)),
            vertex_ao(s(1, 1, 0), s(1, 0, 1), s(1, 1, 1)),
            vertex_ao(s(1, -1, 0), s(1, 0, 1), s(1, -1, 1)),
        ],
        1 => [
            vertex_ao(s(-1, -1, 0), s(-1, 0, 1), s(-1, -1, 1)),
            vertex_ao(s(-1, 1, 0), s(-1, 0, 1), s(-1, 1, 1)),
            vertex_ao(s(-1, 1, 0), s(-1, 0, -1), s(-1, 1, -1)),
            vertex_ao(s(-1, -1, 0), s(-1, 0, -1), s(-1, -1, -1)),
        ],
        2 => [
            vertex_ao(s(-1, 1, 0), s(0, 1, -1), s(-1, 1, -1)),
            vertex_ao(s(-1, 1, 0), s(0, 1, 1), s(-1, 1, 1)),
            vertex_ao(s(1, 1, 0), s(0, 1, 1), s(1, 1, 1)),
            vertex_ao(s(1, 1, 0), s(0, 1, -1), s(1, 1, -1)),
        ],
        3 => [
            vertex_ao(s(-1, -1, 0), s(0, -1, 1), s(-1, -1, 1)),
            vertex_ao(s(-1, -1, 0), s(0, -1, -1), s(-1, -1, -1)),
            vertex_ao(s(1, -1, 0), s(0, -1, -1), s(1, -1, -1)),
            vertex_ao(s(1, -1, 0), s(0, -1, 1), s(1, -1, 1)),
        ],
        4 => [
            vertex_ao(s(1, 0, 1), s(0, -1, 1), s(1, -1, 1)),
            vertex_ao(s(1, 0, 1), s(0, 1, 1), s(1, 1, 1)),
            vertex_ao(s(-1, 0, 1), s(0, 1, 1), s(-1, 1, 1)),
            vertex_ao(s(-1, 0, 1), s(0, -1, 1), s(-1, -1, 1)),
        ],
        _ => [
            vertex_ao(s(-1, 0, -1), s(0, -1, -1), s(-1, -1, -1)),
            vertex_ao(s(-1, 0, -1), s(0, 1, -1), s(-1, 1, -1)),
            vertex_ao(s(1, 0, -1), s(0, 1, -1), s(1, 1, -1)),
            vertex_ao(s(1, 0, -1), s(0, -1, -1), s(1, -1, -1)),
        ],
    }
}

fn vertex_smooth_light(
    center: (u8, u8),
    o1: bool,
    l1: (u8, u8),
    o2: bool,
    l2: (u8, u8),
    oc: bool,
    lc: (u8, u8),
) -> (u8, u8) {
    if o1 && o2 {
        return (
            (center.0 as u16 * 4).min(60) as u8,
            (center.1 as u16 * 4).min(60) as u8,
        );
    }
    let mut sum_s = center.0 as u16;
    let mut sum_b = center.1 as u16;
    let mut count = 1u16;
    if !o1 {
        sum_s += l1.0 as u16;
        sum_b += l1.1 as u16;
        count += 1;
    }
    if !o2 {
        sum_s += l2.0 as u16;
        sum_b += l2.1 as u16;
        count += 1;
    }
    if !oc {
        sum_s += lc.0 as u16;
        sum_b += lc.1 as u16;
        count += 1;
    }
    let s = ((sum_s * 4 + count / 2) / count).min(60) as u8;
    let b = ((sum_b * 4 + count / 2) / count).min(60) as u8;
    (s, b)
}

fn compute_face_smooth_light<S: MeshVoxelSource>(
    chunk: &ChunkData,
    source: &S,
    bx: i32,
    by: i32,
    bz: i32,
    face: usize,
) -> ([u8; 4], [u8; 4]) {
    let (fx, fy, fz) = match face {
        0 => (bx + 1, by, bz),
        1 => (bx - 1, by, bz),
        2 => (bx, by + 1, bz),
        3 => (bx, by - 1, bz),
        4 => (bx, by, bz + 1),
        _ => (bx, by, bz - 1),
    };

    if bx > 1
        && bx < W as i32 - 2
        && by > 1
        && by < H as i32 - 2
        && bz > 1
        && bz < D as i32 - 2
    {
        let center_idx = ChunkData::idx(fx as usize, fy as usize, fz as usize);
        let center = (chunk.sky[center_idx], chunk.block_light[center_idx]);
        let tap = |dx: i32, dy: i32, dz: i32| -> (bool, (u8, u8)) {
            let idx = ChunkData::idx((fx + dx) as usize, (fy + dy) as usize, (fz + dz) as usize);
            (
                chunk.blocks[idx].is_opaque_for_culling(),
                (chunk.sky[idx], chunk.block_light[idx]),
            )
        };
        let corner = |u: (i32, i32, i32), v: (i32, i32, i32)| -> (u8, u8) {
            let (o1, l1) = tap(u.0, u.1, u.2);
            let (o2, l2) = tap(v.0, v.1, v.2);
            let (oc, lc) = tap(u.0 + v.0, u.1 + v.1, u.2 + v.2);
            vertex_smooth_light(center, o1, l1, o2, l2, oc, lc)
        };
        let c = match face {
            0 => [
                corner((0, -1, 0), (0, 0, -1)),
                corner((0, 1, 0), (0, 0, -1)),
                corner((0, 1, 0), (0, 0, 1)),
                corner((0, -1, 0), (0, 0, 1)),
            ],
            1 => [
                corner((0, -1, 0), (0, 0, 1)),
                corner((0, 1, 0), (0, 0, 1)),
                corner((0, 1, 0), (0, 0, -1)),
                corner((0, -1, 0), (0, 0, -1)),
            ],
            2 => [
                corner((-1, 0, 0), (0, 0, -1)),
                corner((-1, 0, 0), (0, 0, 1)),
                corner((1, 0, 0), (0, 0, 1)),
                corner((1, 0, 0), (0, 0, -1)),
            ],
            3 => [
                corner((-1, 0, 0), (0, 0, 1)),
                corner((-1, 0, 0), (0, 0, -1)),
                corner((1, 0, 0), (0, 0, -1)),
                corner((1, 0, 0), (0, 0, 1)),
            ],
            4 => [
                corner((1, 0, 0), (0, -1, 0)),
                corner((1, 0, 0), (0, 1, 0)),
                corner((-1, 0, 0), (0, 1, 0)),
                corner((-1, 0, 0), (0, -1, 0)),
            ],
            _ => [
                corner((-1, 0, 0), (0, -1, 0)),
                corner((-1, 0, 0), (0, 1, 0)),
                corner((1, 0, 0), (0, 1, 0)),
                corner((1, 0, 0), (0, -1, 0)),
            ],
        };
        return (
            [c[0].0, c[1].0, c[2].0, c[3].0],
            [c[0].1, c[1].1, c[2].1, c[3].1],
        );
    }

    let center = source.light_at(chunk, fx, fy, fz);
    let tap = |dx: i32, dy: i32, dz: i32| -> (bool, (u8, u8)) {
        let px = fx + dx;
        let py = fy + dy;
        let pz = fz + dz;
        let occ = solid_for_ao(chunk, source, px, py, pz);
        let l = if occ { (0, 0) } else { source.light_at(chunk, px, py, pz) };
        (occ, l)
    };
    let corner = |u: (i32, i32, i32), v: (i32, i32, i32)| -> (u8, u8) {
        let (o1, l1) = tap(u.0, u.1, u.2);
        let (o2, l2) = tap(v.0, v.1, v.2);
        let (oc, lc) = tap(u.0 + v.0, u.1 + v.1, u.2 + v.2);
        vertex_smooth_light(center, o1, l1, o2, l2, oc, lc)
    };
    let c = match face {
        0 => [
            corner((0, -1, 0), (0, 0, -1)),
            corner((0, 1, 0), (0, 0, -1)),
            corner((0, 1, 0), (0, 0, 1)),
            corner((0, -1, 0), (0, 0, 1)),
        ],
        1 => [
            corner((0, -1, 0), (0, 0, 1)),
            corner((0, 1, 0), (0, 0, 1)),
            corner((0, 1, 0), (0, 0, -1)),
            corner((0, -1, 0), (0, 0, -1)),
        ],
        2 => [
            corner((-1, 0, 0), (0, 0, -1)),
            corner((-1, 0, 0), (0, 0, 1)),
            corner((1, 0, 0), (0, 0, 1)),
            corner((1, 0, 0), (0, 0, -1)),
        ],
        3 => [
            corner((-1, 0, 0), (0, 0, 1)),
            corner((-1, 0, 0), (0, 0, -1)),
            corner((1, 0, 0), (0, 0, -1)),
            corner((1, 0, 0), (0, 0, 1)),
        ],
        4 => [
            corner((1, 0, 0), (0, -1, 0)),
            corner((1, 0, 0), (0, 1, 0)),
            corner((-1, 0, 0), (0, 1, 0)),
            corner((-1, 0, 0), (0, -1, 0)),
        ],
        _ => [
            corner((-1, 0, 0), (0, -1, 0)),
            corner((-1, 0, 0), (0, 1, 0)),
            corner((1, 0, 0), (0, 1, 0)),
            corner((1, 0, 0), (0, -1, 0)),
        ],
    };
    (
        [c[0].0, c[1].0, c[2].0, c[3].0],
        [c[0].1, c[1].1, c[2].1, c[3].1],
    )
}

#[inline]
fn ao_factor(ao: u8) -> f32 {
    0.74 + ao as f32 * (0.26 / 3.0)
}

#[inline]
fn face_color(face: usize, ao: u8) -> [f32; 4] {
    let v = face_shade_value(face) * ao_factor(ao);
    [v, v, v, 1.0]
}

fn face_colors_ao(face: usize, ao: [u8; 4]) -> [[f32; 4]; 4] {
    [
        face_color(face, ao[0]),
        face_color(face, ao[1]),
        face_color(face, ao[2]),
        face_color(face, ao[3]),
    ]
}

pub fn build_chunk_mesh(
    chunk: &ChunkData,
    world: &super::chunk::VoxelWorld,
    tile_size: u32,
) -> ChunkMeshes {
    build_chunk_mesh_impl(chunk, world, tile_size)
}

pub fn build_chunk_mesh_with_borders(
    chunk: &ChunkData,
    borders: &ChunkBorders,
    tile_size: u32,
) -> ChunkMeshes {
    build_chunk_mesh_impl(chunk, borders, tile_size)
}

fn build_chunk_mesh_impl<S: MeshVoxelSource>(
    chunk: &ChunkData,
    source: &S,
    tile_size: u32,
) -> ChunkMeshes {
    let mut opaque = empty_built();
    let mut water = empty_built();

    let mut max_non_air_y: Option<usize> = None;
    let mut has_special = false;
    let slab = W * D;
    for y in (0..H).rev() {
        let row = &chunk.blocks[y * slab..(y + 1) * slab];
        for &b in row {
            if b != Block::AIR {
                if max_non_air_y.is_none() {
                    max_non_air_y = Some(y);
                }
                if b == Block::TORCH || b == Block::CACTUS || b.is_decoration() {
                    has_special = true;
                }
            }
        }
        if max_non_air_y.is_some() && has_special {
            break;
        }
    }
    let Some(max_y) = max_non_air_y else {
        return ChunkMeshes { opaque, water };
    };
    let active_h = (max_y + 1).min(H);

    let dirs = [
        (1, 0, 0),
        (-1, 0, 0),
        (0, 1, 0),
        (0, -1, 0),
        (0, 0, 1),
        (0, 0, -1),
    ];
    let face_normals = [
        [1., 0., 0.],
        [-1., 0., 0.],
        [0., 1., 0.],
        [0., -1., 0.],
        [0., 0., 1.],
        [0., 0., -1.],
    ];

    if has_special {
        for y in 0..active_h as i32 {
            for z in 0..D as i32 {
                for x in 0..W as i32 {
                    let block = chunk.get(x, y, z);
                    if block == Block::TALL_GRASS
                        || block == Block::FLOWER_RED
                        || block == Block::FLOWER_YELLOW
                        || block == Block::BUSH
                        || block == Block::FERN
                        || block == Block::PINK_TULIP
                        || block == Block::BLUE_ORCHID
                        || block == Block::DEAD_BUSH
                    {
                        let (sky, blk) = source.light_at(chunk, x, y, z);
                        emit_cross_quad(
                            &mut opaque,
                            block,
                            x as f32,
                            y as f32,
                            z as f32,
                            tile_size,
                            sky,
                            blk,
                        );
                        continue;
                    }
                    if block == Block::PEBBLES || block == Block::SMALL_ROCK {
                        let (sky, blk) = source.light_at(chunk, x, y, z);
                        emit_flat_deco(
                            &mut opaque,
                            block,
                            x as f32,
                            y as f32,
                            z as f32,
                            tile_size,
                            &face_normals,
                            sky,
                            blk,
                        );
                        continue;
                    }
                    if block != Block::TORCH && block != Block::CACTUS {
                        continue;
                    }
                    let fx = x as f32;
                    let fy = y as f32;
                    let fz = z as f32;

                    if block == Block::TORCH {
                        let min_xz = 7.0 / 16.0;
                        let max_xz = 9.0 / 16.0;
                        let max_y = 10.0 / 16.0;
                        let (sky, _) = source.light_at(chunk, x, y, z);
                        let sky_f = sky as f32 / 15.0;
                        let luv_top = [sky_f, 1.0];
                        let luv_bot = [sky_f, 0.56];
                        let col_top = [1.0, 0.96, 0.86, 1.0];
                        let col_bot = [0.78, 0.72, 0.64, 1.0];
                        for face in 0..6 {
                            let base = opaque.positions.len() as u32;
                            opaque.positions.extend(box_quad(
                                fx + min_xz,
                                fy,
                                fz + min_xz,
                                fx + max_xz,
                                fy + max_y,
                                fz + max_xz,
                                face,
                            ));
                            opaque.normals.extend([face_normals[face]; 4]);
                            let (cols, luvs) = match face {
                                2 => ([col_top; 4], [luv_top; 4]),
                                3 => ([col_bot; 4], [luv_bot; 4]),
                                _ => (
                                    [col_bot, col_top, col_top, col_bot],
                                    [luv_bot, luv_top, luv_top, luv_bot],
                                ),
                            };
                            opaque.colors.extend(cols);
                            opaque.uvs.extend(torch_uv_quad(24, face, tile_size));
                            opaque.light_uvs.extend(luvs);
                            opaque
                                .indices
                                .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
                        }
                        continue;
                    }

                    let inset = 1.0 / 16.0;
                    for (face, (dx, dy, dz)) in dirs.iter().enumerate() {
                        let neighbour = source.block_at(chunk, x + dx, y + dy, z + dz);
                        if neighbour
                            .is_some_and(|other| other.is_opaque_for_culling() || other == Block::CACTUS)
                        {
                            continue;
                        }
                        let (sky, blk) = source.light_at(chunk, x + dx, y + dy, z + dz);
                        let luv = [sky as f32 / 15.0, blk as f32 / 15.0];
                        let (x0, z0, x1, z1) = match face {
                            0 | 1 => (fx + inset, fz, fx + 1.0 - inset, fz + 1.0),
                            4 | 5 => (fx, fz + inset, fx + 1.0, fz + 1.0 - inset),
                            _ => (fx, fz, fx + 1.0, fz + 1.0),
                        };
                        let positions = box_quad(x0, fy, z0, x1, fy + 1.0, z1, face);
                        let base = opaque.positions.len() as u32;
                        opaque.positions.extend(positions);
                        opaque.normals.extend([face_normals[face]; 4]);
                        opaque.colors.extend([face_color(face, 3); 4]);
                        opaque.uvs.extend(uv_quad(texture_slot(block, face), tile_size));
                        opaque.light_uvs.extend([luv; 4]);
                        opaque
                            .indices
                            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);

                        if face != 2 && face != 3 {
                            let back_base = opaque.positions.len() as u32;
                            opaque.positions.extend(positions);
                            let back_normal = [
                                -face_normals[face][0],
                                -face_normals[face][1],
                                -face_normals[face][2],
                            ];
                            opaque.normals.extend([back_normal; 4]);
                            opaque.colors.extend([face_color(face, 3); 4]);
                            opaque.uvs.extend(uv_quad(texture_slot(block, face), tile_size));
                            opaque.light_uvs.extend([luv; 4]);
                            opaque.indices.extend([
                                back_base + 2,
                                back_base + 1,
                                back_base,
                                back_base + 3,
                                back_base + 2,
                                back_base,
                            ]);
                        }
                    }
                }
            }
        }
    }

    let mut mask: Vec<Option<MaskCell>> = vec![None; D * active_h];
    for (face, &(dx, dy, dz)) in dirs.iter().enumerate() {
        let (slice_len, u_len, v_len) = match face {
            0 | 1 => (W as i32, D, active_h),
            2 | 3 => (active_h as i32, W, D),
            _ => (D as i32, W, active_h),
        };
        mask.resize(u_len * v_len, None);

        for s in 0..slice_len {
            mask.fill(None);
            let mut has_any = false;
            for v in 0..v_len {
                for u in 0..u_len {
                    let (x, y, z) = match face {
                        0 | 1 => (s, v as i32, u as i32),
                        2 | 3 => (u as i32, s, v as i32),
                        _ => (u as i32, v as i32, s),
                    };
                    let block = chunk.get(x, y, z);
                    if block == Block::AIR
                        || block == Block::TORCH
                        || block == Block::CACTUS
                        || block.is_decoration()
                    {
                        continue;
                    }
                    let is_trans = block.is_translucent();
                    let is_leaves = block.is_leaves();
                    let neighbour = source.block_at(chunk, x + dx, y + dy, z + dz);
                    let should_cull = if is_trans {
                        neighbour
                            .is_some_and(|other| other.is_opaque_for_culling() || other == block)
                    } else {
                        neighbour.is_some_and(|other| other.is_opaque_for_culling())
                    };
                    if should_cull {
                        continue;
                    }
                    let lowered_water = block == Block::WATER
                        && face != 3
                        && source.block_at(chunk, x, y + 1, z) == Some(Block::AIR);

                    let ao = if is_trans {
                        [3u8; 4]
                    } else {
                        compute_face_ao(chunk, source, x, y, z, face)
                    };
                    let (sky_corners, block_corners) =
                        compute_face_smooth_light(chunk, source, x, y, z, face);

                    // Count water below each face, capped at the fully deep shading range.
                    let water_depth = if block == Block::WATER {
                        1 + (1..10).take_while(|&drop| {
                            source.block_at(chunk, x, y - drop, z) == Some(Block::WATER)
                        }).count() as u8
                    } else {
                        0
                    };
                    mask[v * u_len + u] = Some(MaskCell {
                        slot: texture_slot(block, face) as u16,
                        is_translucent: is_trans,
                        is_leaves,
                        lowered_water,
                        touches_water: neighbour == Some(Block::WATER),
                        water_depth,
                        ao,
                        sky_corners,
                        block_corners,
                    });
                    has_any = true;
                }
            }
            if !has_any {
                continue;
            }

            for v0 in 0..v_len {
                let mut u0 = 0;
                while u0 < u_len {
                    let Some(cell) = mask[v0 * u_len + u0] else {
                        u0 += 1;
                        continue;
                    };

                    let corners = MASK_CORNERS[face];
                    let mut w = 1;
                    while u0 + w < u_len && mask[v0 * u_len + u0 + w]
                        .is_some_and(|next| cell.can_extend(next, corners, w, 0))
                    {
                        w += 1;
                    }

                    let mut h = 1;
                    let can_merge_v = !(cell.lowered_water
                        && (face == 0 || face == 1 || face == 4 || face == 5));
                    if can_merge_v {
                        'outer: while v0 + h < v_len {
                            for du in 0..w {
                                if !mask[(v0 + h) * u_len + u0 + du]
                                    .is_some_and(|next| cell.can_extend(next, corners, du, h))
                                {
                                    break 'outer;
                                }
                            }
                            h += 1;
                        }
                    }

                    // Preserve the actual values at the outer corners of the merged face.
                    let mut cell = cell;
                    for (corner, (du, dv)) in corners.into_iter()
                        .zip([(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)])
                    {
                        let outer = mask[(v0 + dv) * u_len + u0 + du].unwrap();
                        cell.ao[corner] = outer.ao[corner];
                        cell.sky_corners[corner] = outer.sky_corners[corner];
                        cell.block_corners[corner] = outer.block_corners[corner];
                    }
                    for dv in 0..h {
                        for du in 0..w {
                            mask[(v0 + dv) * u_len + (u0 + du)] = None;
                        }
                    }

                    let (x0, y0, z0, x1, y1, z1) = match face {
                        0 | 1 => (
                            s as f32,
                            v0 as f32,
                            u0 as f32,
                            (s + 1) as f32,
                            if cell.lowered_water {
                                v0 as f32 + 0.88
                            } else {
                                (v0 + h) as f32
                            },
                            (u0 + w) as f32,
                        ),
                        2 | 3 => (
                            u0 as f32,
                            s as f32,
                            v0 as f32,
                            (u0 + w) as f32,
                            if cell.lowered_water {
                                s as f32 + 0.88
                            } else {
                                (s + 1) as f32
                            },
                            (v0 + h) as f32,
                        ),
                        _ => (
                            u0 as f32,
                            v0 as f32,
                            s as f32,
                            (u0 + w) as f32,
                            if cell.lowered_water {
                                v0 as f32 + 0.88
                            } else {
                                (v0 + h) as f32
                            },
                            (s + 1) as f32,
                        ),
                    };

                    let target = if cell.is_translucent {
                        &mut water
                    } else {
                        &mut opaque
                    };
                    let base = target.positions.len() as u32;
                    let quad_verts = box_quad(x0, y0, z0, x1, y1, z1, face);
                    target.positions.extend(quad_verts);
                    target.normals.extend([face_normals[face]; 4]);
                    target.colors.extend(face_colors_ao(face, cell.ao));
                    target.uvs.extend(greedy_uv_quad(cell.slot as usize));
                    let veg_offset = if cell.is_leaves { 4.0 } else { 0.0 };
                    let water_offset = if cell.water_depth > 0 {
                        // Preserve the fractional sky-light channel and the separate wet-face flag.
                        2.0 + 2.0 * f32::from(cell.water_depth)
                    } else if cell.touches_water {
                        2.0
                    } else {
                        0.0
                    };
                    let luvs = [
                        [
                            water_offset + cell.sky_corners[0] as f32 / 60.0,
                            veg_offset + cell.block_corners[0] as f32 / 60.0,
                        ],
                        [
                            water_offset + cell.sky_corners[1] as f32 / 60.0,
                            veg_offset + cell.block_corners[1] as f32 / 60.0,
                        ],
                        [
                            water_offset + cell.sky_corners[2] as f32 / 60.0,
                            veg_offset + cell.block_corners[2] as f32 / 60.0,
                        ],
                        [
                            water_offset + cell.sky_corners[3] as f32 / 60.0,
                            veg_offset + cell.block_corners[3] as f32 / 60.0,
                        ],
                    ];
                    target.light_uvs.extend(luvs);

                    let ao = cell.ao;
                    let diag02 = ao[0] as u16 * 16
                        + cell.block_corners[0] as u16
                        + cell.sky_corners[0] as u16
                        + ao[2] as u16 * 16
                        + cell.block_corners[2] as u16
                        + cell.sky_corners[2] as u16;
                    let diag13 = ao[1] as u16 * 16
                        + cell.block_corners[1] as u16
                        + cell.sky_corners[1] as u16
                        + ao[3] as u16 * 16
                        + cell.block_corners[3] as u16
                        + cell.sky_corners[3] as u16;
                    let flip = diag02 < diag13;
                    if flip {
                        target
                            .indices
                            .extend([base + 1, base + 2, base + 3, base + 1, base + 3, base]);
                    } else {
                        target
                            .indices
                            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
                    }

                    u0 += w;
                }
            }
        }
    }

    ChunkMeshes { opaque, water }
}

#[allow(clippy::too_many_arguments)]
fn emit_cross_quad(
    mesh: &mut BuiltMesh,
    block: Block,
    fx: f32,
    fy: f32,
    fz: f32,
    tile_size: u32,
    sky: u8,
    blk: u8,
) {
    let slot = texture_slot(block, 2);
    let uvs = uv_quad(slot, tile_size);
    let normal_a = [0.707f32, 0.0, 0.707];
    let normal_b = [-0.707f32, 0.0, 0.707];

    let col_top = [1.0f32, 1.0, 1.0, 1.0];
    let col_bot = [0.85f32, 0.85, 0.85, 1.0];
    let luv_veg = [sky as f32 / 15.0, 2.0 + blk as f32 / 15.0];

    let h = match block {
        Block::TALL_GRASS | Block::FERN => 0.92,
        Block::BUSH => 0.95,
        Block::DEAD_BUSH => 0.86,
        _ => 0.82,
    };

    emit_cross_plane(mesh, fx, fy, fz, h, true, &uvs, normal_a, col_top, col_bot, luv_veg);
    emit_cross_plane(mesh, fx, fy, fz, h, false, &uvs, normal_b, col_top, col_bot, luv_veg);
}

#[allow(clippy::too_many_arguments)]
fn emit_cross_plane(
    mesh: &mut BuiltMesh,
    fx: f32,
    fy: f32,
    fz: f32,
    height: f32,
    diag_a: bool,
    uvs: &[[f32; 2]; 4],
    normal: [f32; 3],
    col_top: [f32; 4],
    col_bot: [f32; 4],
    luv_veg: [f32; 2],
) {
    let (x0, z0, x1, z1) = if diag_a {
        (fx + 0.12, fz + 0.12, fx + 0.88, fz + 0.88)
    } else {
        (fx + 0.88, fz + 0.12, fx + 0.12, fz + 0.88)
    };

    // Tiny micro-offset separates front and back faces along the plane normal to prevent
    // shadow-map and depth-buffer z-fighting / flicker, while upward normals give soft,
    // uniform foliage shading without a black backface.
    let eps = 0.0012_f32;
    let ox = normal[0] * eps;
    let oz = normal[2] * eps;
    let foliage_normal = [0.0f32, 1.0, 0.0];

    let front_positions = [
        [x0 + ox, fy, z0 + oz],
        [x0 + ox, fy + height, z0 + oz],
        [x1 + ox, fy + height, z1 + oz],
        [x1 + ox, fy, z1 + oz],
    ];
    let back_positions = [
        [x1 - ox, fy, z1 - oz],
        [x1 - ox, fy + height, z1 - oz],
        [x0 - ox, fy + height, z0 - oz],
        [x0 - ox, fy, z0 - oz],
    ];
    let back_uvs = [uvs[3], uvs[2], uvs[1], uvs[0]];

    let base_front = mesh.positions.len() as u32;
    mesh.positions.extend(front_positions);
    mesh.normals.extend([foliage_normal; 4]);
    mesh.colors.extend([col_bot, col_top, col_top, col_bot]);
    mesh.uvs.extend(uvs);
    mesh.light_uvs.extend([luv_veg; 4]);
    mesh.indices.extend([
        base_front,
        base_front + 1,
        base_front + 2,
        base_front,
        base_front + 2,
        base_front + 3,
    ]);

    let base_back = mesh.positions.len() as u32;
    mesh.positions.extend(back_positions);
    mesh.normals.extend([foliage_normal; 4]);
    mesh.colors.extend([col_bot, col_top, col_top, col_bot]);
    mesh.uvs.extend(back_uvs);
    mesh.light_uvs.extend([luv_veg; 4]);
    mesh.indices.extend([
        base_back,
        base_back + 1,
        base_back + 2,
        base_back,
        base_back + 2,
        base_back + 3,
    ]);
}

#[allow(clippy::too_many_arguments)]
fn emit_flat_deco(
    mesh: &mut BuiltMesh,
    block: Block,
    fx: f32,
    fy: f32,
    fz: f32,
    tile_size: u32,
    face_normals: &[[f32; 3]; 6],
    sky: u8,
    blk: u8,
) {
    let slot = texture_slot(block, 2);
    let uvs = uv_quad(slot, tile_size);
    let h_val = ((fx as i32).wrapping_mul(73856093) ^ (fz as i32).wrapping_mul(19349663)).unsigned_abs();
    let jx = ((h_val % 5) as f32 - 2.0) * 0.03;
    let jz = (((h_val >> 3) % 5) as f32 - 2.0) * 0.03;

    let (w, h, ox, oz) = match block {
        Block::PEBBLES => (5.0 / 16.0, 2.0 / 16.0, 5.5 / 16.0 + jx, 5.5 / 16.0 + jz),
        Block::SMALL_ROCK => (10.0 / 16.0, 4.0 / 16.0, 3.0 / 16.0 + jx, 3.0 / 16.0 + jz),
        _ => (0.5, 0.15, 0.25, 0.25),
    };

    let x0 = (fx + ox).clamp(fx + 0.05, fx + 0.95 - w);
    let z0 = (fz + oz).clamp(fz + 0.05, fz + 0.95 - w);
    let x1 = x0 + w;
    let z1 = z0 + w;
    let y1 = fy + h;
    let luv = [sky as f32 / 15.0, blk as f32 / 15.0];

    for face in [0usize, 1, 2, 4, 5] {
        let base = mesh.positions.len() as u32;
        mesh.positions.extend(box_quad(x0, fy, z0, x1, y1, z1, face));
        mesh.normals.extend([face_normals[face]; 4]);
        mesh.colors.extend([face_color(face, 3); 4]);
        mesh.uvs.extend(uvs);
        mesh.light_uvs.extend([luv; 4]);
        mesh.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

fn face_shade_value(face: usize) -> f32 {
    match face {
        2 => 1.0,
        4 | 5 => 0.94,
        0 | 1 => 0.90,
        _ => 0.85,
    }
}

#[allow(dead_code)]
fn face_shade(face: usize) -> [f32; 4] {
    let s = face_shade_value(face);
    [s, s, s, 1.0]
}

fn block_for_mesh(
    chunk: &ChunkData,
    world: &super::chunk::VoxelWorld,
    x: i32,
    y: i32,
    z: i32,
) -> Option<Block> {
    if y < 0 {
        return Some(Block::STONE);
    }
    if y >= H as i32 {
        return None;
    }
    if (0..W as i32).contains(&x) && (0..D as i32).contains(&z) {
        return Some(chunk.get(x, y, z));
    }
    let world_x = chunk.cx * W as i32 + x;
    let world_z = chunk.cz * D as i32 + z;
    let neighbour_cx = world_x.div_euclid(W as i32);
    let neighbour_cz = world_z.div_euclid(D as i32);
    let local_x = world_x.rem_euclid(W as i32);
    let local_z = world_z.rem_euclid(D as i32);
    world
        .loaded
        .get(&(neighbour_cx, neighbour_cz))
        .map(|neighbour| neighbour.get(local_x, y, local_z))
}

fn texture_slot(block: Block, face: usize) -> usize {
    match block {
        Block::GRASS if face == 2 => 0,
        Block::GRASS if face == 3 => 2,
        Block::GRASS => 1,
        Block::DIRT => 2,
        Block::STONE => 3,
        Block::LOG if face == 2 || face == 3 => 7,
        Block::LOG => 4,
        Block::LEAVES => 5,
        Block::WATER => 6,
        Block::SAND => 8,
        Block::SANDSTONE => 9,
        Block::SNOW => 10,
        Block::ICE => 11,
        Block::SPRUCE_LOG if face == 2 || face == 3 => 7,
        Block::SPRUCE_LOG => 12,
        Block::SPRUCE_LEAVES => 13,
        Block::BIRCH_LOG if face == 2 || face == 3 => 7,
        Block::BIRCH_LOG => 14,
        Block::BIRCH_LEAVES => 15,
        Block::CACTUS if face == 2 || face == 3 => 17,
        Block::CACTUS => 16,
        Block::COAL_ORE => 18,
        Block::IRON_ORE => 19,
        Block::DIAMOND_ORE => 25,
        Block::COBBLESTONE => 20,
        Block::OAK_PLANKS => 21,
        Block::CRAFTING_TABLE if face == 2 => 22,
        Block::CRAFTING_TABLE if face == 3 => 21,
        Block::CRAFTING_TABLE => 23,
        Block::TORCH => 24,
        Block::TALL_GRASS => 26,
        Block::FLOWER_RED => 27,
        Block::FLOWER_YELLOW => 28,
        Block::BUSH => 29,
        Block::PEBBLES => 30,
        Block::SMALL_ROCK => 31,
        Block::RED_SAND => 32,
        Block::TERRACOTTA => 33,
        Block::RED_TERRACOTTA => 34,
        Block::ORANGE_TERRACOTTA => 35,
        Block::ACACIA_LOG if face == 2 || face == 3 => 37,
        Block::ACACIA_LOG => 36,
        Block::ACACIA_LEAVES => 38,
        Block::JUNGLE_LOG if face == 2 || face == 3 => 40,
        Block::JUNGLE_LOG => 39,
        Block::JUNGLE_LEAVES => 41,
        Block::CHERRY_LOG if face == 2 || face == 3 => 43,
        Block::CHERRY_LOG => 42,
        Block::CHERRY_LEAVES => 44,
        Block::DARK_OAK_LOG if face == 2 || face == 3 => 46,
        Block::DARK_OAK_LOG => 45,
        Block::DARK_OAK_LEAVES => 47,
        Block::MUD => 48,
        Block::CLAY => 49,
        Block::PACKED_ICE => 50,
        Block::BLUE_ICE => 51,
        Block::PODZOL if face == 2 => 52,
        Block::PODZOL if face == 3 => 2,
        Block::PODZOL => 53,
        Block::MOSS_BLOCK => 54,
        Block::FERN => 55,
        Block::PINK_TULIP => 56,
        Block::BLUE_ORCHID => 57,
        Block::DEAD_BUSH => 58,
        _ => 3,
    }
}

fn uv_quad(slot: usize, tile_size: u32) -> [[f32; 2]; 4] {
    let cols = ATLAS_COLS as f32;
    let atlas_size = (tile_size * ATLAS_COLS) as f32;
    let inset = 1.5 / atlas_size;
    let col = (slot % ATLAS_COLS as usize) as f32;
    let row = (slot / ATLAS_COLS as usize) as f32;
    let u0 = col / cols + inset;
    let v0 = row / cols + inset;
    let u1 = (col + 1.0) / cols - inset;
    let v1 = (row + 1.0) / cols - inset;
    [[u0, v1], [u0, v0], [u1, v0], [u1, v1]]
}

fn greedy_uv_quad(slot: usize) -> [[f32; 2]; 4] {
    let col = (slot % ATLAS_COLS as usize) as f32 + 10.0;
    let row = (slot / ATLAS_COLS as usize) as f32 + 10.0;
    [[col, row]; 4]
}

fn torch_uv_quad(slot: usize, face: usize, tile_size: u32) -> [[f32; 2]; 4] {
    let cols = ATLAS_COLS as f32;
    let atlas_size = (tile_size * ATLAS_COLS) as f32;
    let inset = 0.5 / atlas_size;
    let col = (slot % ATLAS_COLS as usize) as f32;
    let row = (slot / ATLAS_COLS as usize) as f32;
    let u0 = col / cols + (7.0 / 16.0) / cols + inset;
    let u1 = col / cols + (9.0 / 16.0) / cols - inset;
    let (v0, v1) = if face == 2 {
        (
            row / cols + (6.0 / 16.0) / cols + inset,
            row / cols + (8.0 / 16.0) / cols - inset,
        )
    } else {
        (
            row / cols + (6.0 / 16.0) / cols + inset,
            (row + 1.0) / cols - inset,
        )
    };
    [[u0, v1], [u0, v0], [u1, v0], [u1, v1]]
}

fn box_quad(
    x0: f32,
    y0: f32,
    z0: f32,
    x1: f32,
    y1: f32,
    z1: f32,
    face: usize,
) -> [[f32; 3]; 4] {
    match face {
        0 => [[x1, y0, z0], [x1, y1, z0], [x1, y1, z1], [x1, y0, z1]],
        1 => [[x0, y0, z1], [x0, y1, z1], [x0, y1, z0], [x0, y0, z0]],
        2 => [[x0, y1, z0], [x0, y1, z1], [x1, y1, z1], [x1, y1, z0]],
        3 => [[x0, y0, z1], [x0, y0, z0], [x1, y0, z0], [x1, y0, z1]],
        4 => [[x1, y0, z1], [x1, y1, z1], [x0, y1, z1], [x0, y0, z1]],
        _ => [[x0, y0, z0], [x0, y1, z0], [x1, y1, z0], [x1, y0, z0]],
    }
}

#[cfg(test)]
mod rt_tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    #[test]
    fn solari_tiles_preserve_area_winding_and_atlas_bounds_on_all_faces() {
        let normals = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z];
        for (face, normal) in normals.into_iter().enumerate() {
            let mut source = empty_built();
            source.positions.extend(box_quad(-3.0, -2.0, -4.0, 0.0, 0.0, 1.0, face));
            source.normals.extend([normal.to_array(); 4]);
            source.uvs.extend(greedy_uv_quad(14));
            source.indices.extend([0, 1, 2, 0, 2, 3]);
            let mesh = source.to_solari_mesh();
            let Some(VertexAttributeValues::Float32x3(p)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!() };
            let Some(VertexAttributeValues::Float32x2(uv)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0) else { panic!() };
            let Some(Indices::U32(indices)) = mesh.indices() else { panic!() };
            let expected_area = [10.0, 10.0, 15.0, 15.0, 6.0, 6.0][face];
            let mut area = 0.0;
            for tri in indices.chunks_exact(3) {
                let a = Vec3::from_array(p[tri[0] as usize]);
                let b = Vec3::from_array(p[tri[1] as usize]);
                let c = Vec3::from_array(p[tri[2] as usize]);
                let cross = (b - a).cross(c - a);
                assert!(cross.dot(normal) > 0.0, "wrong winding on face {face}");
                area += cross.length() * 0.5;
            }
            assert!((area - expected_area).abs() < 1e-5);
            assert_eq!(p.len(), expected_area as usize * 4);
            let cols = ATLAS_COLS as f32;
            let expected_col = (14 % ATLAS_COLS as usize) as f32;
            let expected_row = (14 / ATLAS_COLS as usize) as f32;
            for quad in uv.chunks_exact(4) {
                for (axis, cell_idx) in [(0, expected_col), (1, expected_row)] {
                    let min = quad.iter().map(|p| p[axis]).fold(f32::INFINITY, f32::min);
                    let max = quad.iter().map(|p| p[axis]).fold(f32::NEG_INFINITY, f32::max);
                    assert!((min - (cell_idx / cols + 0.004)).abs() < 1e-5);
                    assert!((max - ((cell_idx + 1.0) / cols - 0.004)).abs() < 1e-5);
                }
            }
            assert_eq!(mesh.attributes().count(), 4);
            assert!(mesh.enable_raytracing);
        }
    }

    #[test]
    fn empty_solari_mesh_is_valid_and_has_no_triangles() {
        let mesh = empty_built().to_solari_mesh();
        assert_eq!(mesh.count_vertices(), 0);
        assert!(matches!(mesh.indices(), Some(Indices::U32(i)) if i.is_empty()));
        assert_eq!(mesh.attributes().count(), 4);
    }

    #[test]
    fn raster_shares_vertices_without_changing_indexed_triangle_attributes() {
        let mut mesh = empty_built();
        for (i, uv) in [[10.0, 10.0], [10.0, 10.0], [11.0, 10.0]].into_iter().enumerate() {
            mesh.positions.extend(box_quad(i as f32, 0.0, 0.0, i as f32 + 1.0, 1.0, 1.0, 2));
            mesh.normals.extend([[0.0, 1.0, 0.0]; 4]);
            mesh.colors.extend([[1.0; 4]; 4]);
            mesh.uvs.extend([uv; 4]);
            mesh.light_uvs.extend([[1.0, 0.0]; 4]);
            mesh.indices.extend([0, 1, 2, 0, 2, 3].map(|v| v + 4 * i as u32));
        }
        let corners = |mesh: &BuiltMesh| {
            mesh.indices.iter().map(|&index| {
                let i = index as usize;
                (mesh.positions[i], mesh.normals[i], mesh.colors[i], mesh.uvs[i], mesh.light_uvs[i])
            }).collect::<Vec<_>>()
        };
        let before = corners(&mesh);
        mesh.share_raster_vertices();
        assert_eq!(mesh.positions.len(), 10);
        assert_eq!(corners(&mesh), before);
    }

    #[test]
    fn greedy_face_accepts_linear_light_gradient_but_rejects_material_seams() {
        let start = MaskCell {
            slot: 1, is_translucent: false, is_leaves: false, lowered_water: false,
            touches_water: false, water_depth: 0, ao: [3; 4],
            sky_corners: [50, 50, 51, 51], block_corners: [8, 8, 10, 10],
        };
        let neighbour = MaskCell {
            sky_corners: [51, 51, 52, 52], block_corners: [10, 10, 12, 12],
            ..start
        };
        assert_ne!(start.block_corners, neighbour.block_corners);
        assert!(start.can_extend(neighbour, MASK_CORNERS[2], 1, 0));
        assert!(!start.can_extend(MaskCell { slot: 2, ..neighbour }, MASK_CORNERS[2], 1, 0));
        assert!(!start.can_extend(MaskCell { ao: [0, 3, 3, 3], ..neighbour }, MASK_CORNERS[2], 1, 0));
    }

    #[test]
    fn borders_mesh_matches_world_mesh() {
        let mut world = super::super::chunk::VoxelWorld::new(0xC0FFEE, std::collections::BTreeMap::new());
        for cz in -1..=1 {
            for cx in -1..=1 {
                let c = world.generate_chunk(cx, cz);
                world.loaded.insert((cx, cz), c);
            }
        }
        crate::lighting::propagate_world(&mut world.loaded);
        let center = world.loaded.get(&(0, 0)).unwrap();
        let m_world = build_chunk_mesh(center, &world, 64);
        let borders = ChunkBorders::from_world(&world, 0, 0);
        let m_borders = build_chunk_mesh_with_borders(center, &borders, 64);
        assert_eq!(m_world.opaque.positions, m_borders.opaque.positions);
        assert_eq!(m_world.opaque.light_uvs, m_borders.opaque.light_uvs);
        assert_eq!(m_world.water.positions, m_borders.water.positions);
    }
}
