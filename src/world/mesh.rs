use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};

use crate::resource_pack::ATLAS_COLS;

use super::chunk::{Block, ChunkData, FluidKind, D, GENERATED_BLOCKS, H, W, Y_BANDS, Y_BAND_H};
use super::visuals::generated_block_index;
use super::{BlockTextureLayout, LAVA_TEXTURE_SLOT, LEGACY_TEXTURE_COUNT};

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

/// Optional raytracing-compatible (`POSITION/NORMAL/UV_0/TANGENT`) mesh handle
/// used as the BLAS source for Solari chunks and the raster-invisible water
/// BVH proxies.
#[derive(Component, Clone)]
pub struct ChunkRtSourceMesh(pub Handle<Mesh>);

pub struct PreparedChunkMesh {
    pub primary: Mesh,
    pub rt_proxy: Option<Mesh>,
}

pub struct BuiltMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub colors: Vec<[f32; 4]>,
    pub uvs: Vec<[f32; 2]>,
    pub light_uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    /// Sorted quad indices hidden from ray tracing: transparent blocks such as
    /// glass must not block sun shadows or GI/reflection rays.
    pub rt_hidden_quads: Vec<u32>,
}

pub struct ChunkMeshes {
    pub opaque: BuiltMesh,
    pub water: BuiltMesh,
}

impl BuiltMesh {
    pub fn prepare_opaque(self) -> PreparedChunkMesh {
        self.prepare_opaque_for(crate::render_engine::rt_active(), crate::render_engine::rt_bvh_active())
    }

    pub(crate) fn prepare_opaque_for(self, solari: bool, rt_bvh: bool) -> PreparedChunkMesh {
        if solari {
            // Keep vegetation visible in the raster mesh, but omit thin crossed
            // plant cards from the opaque ray-tracing acceleration structure.
            let mut primary = self.to_solari_mesh(false);
            let rt_proxy = if self.rt_hidden_quads.is_empty() {
                None
            } else {
                let filtered = self.to_solari_mesh(true);
                // Bevy builds a BLAS for every enabled asset. The visible mesh
                // only needs one when it also supplies the geometry for rays.
                if filtered.enable_raytracing {
                    primary.enable_raytracing = false;
                    Some(filtered)
                } else {
                    None
                }
            };
            PreparedChunkMesh { primary, rt_proxy }
        } else if rt_bvh {
            let rt_proxy = (!self.is_empty()).then(|| self.to_solari_mesh(true));
            PreparedChunkMesh {
                primary: self.to_bevy_mesh(),
                rt_proxy,
            }
        } else {
            PreparedChunkMesh {
                primary: self.to_bevy_mesh(),
                rt_proxy: None,
            }
        }
    }

    pub fn prepare_water(self) -> PreparedChunkMesh {
        self.prepare_water_for(crate::render_engine::rt_bvh_active())
    }

    pub(crate) fn prepare_water_for(self, rt_bvh: bool) -> PreparedChunkMesh {
        let rt_proxy = if rt_bvh && !self.is_empty() {
            // Stained glass is composited by the voxel transmission shader. Keep its
            // surfaces out of Solari's opaque TLAS so they don't stop GI/light rays.
            let proxy = self.to_solari_mesh(true);
            proxy.enable_raytracing.then_some(proxy)
        } else {
            None
        };
        PreparedChunkMesh {
            primary: self.to_bevy_mesh(),
            rt_proxy,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Solari samples UVs directly at ray hits. Expand each greedy rectangle at
    /// block boundaries, baking the world-projected atlas mapping into UV_0.
    /// No COLOR / UV_1 attributes: Solari requires exactly POSITION/NORMAL/UV/TANGENT.
    pub fn to_solari_mesh(&self, skip_rt_hidden: bool) -> Mesh {
        let mut positions = Vec::<[f32; 3]>::new();
        let mut normals = Vec::<[f32; 3]>::new();
        let mut uvs = Vec::<[f32; 2]>::new();
        let mut indices = Vec::<u32>::new();
        for q in 0..self.positions.len() / 4 {
            if skip_rt_hidden && self.rt_hidden_quads.binary_search(&(q as u32)).is_ok() {
                continue;
            }
            let first = q * 4;
            let normal = Vec3::from_array(self.normals[first]);
            if self.uvs[first][0] < 5.0 {
                // Torches, plants and decorations already use conventional UVs.
                let base = positions.len() as u32;
                positions.extend_from_slice(&self.positions[first..first + 4]);
                normals.extend_from_slice(&self.normals[first..first + 4]);
                uvs.extend_from_slice(&self.uvs[first..first + 4]);
                indices.extend(
                    self.indices[q * 6..q * 6 + 6]
                        .iter()
                        .map(|i| base + *i - first as u32),
                );
                continue;
            }
            let quad_uvs = &self.uvs[first..first + 4];
            let uv_varies = quad_uvs.iter().skip(1).any(|uv| {
                (uv[0] - quad_uvs[0][0]).abs() > 1e-5 || (uv[1] - quad_uvs[0][1]).abs() > 1e-5
            });
            let span = 1.0 / ATLAS_COLS as f32;
            // Keep a 2% gutter inside each atlas tile to prevent neighboring tiles bleeding.
            let inset = span * 0.02;
            if uv_varies {
                let min_uv = Vec2::new(
                    quad_uvs
                        .iter()
                        .map(|uv| uv[0])
                        .fold(f32::INFINITY, f32::min),
                    quad_uvs
                        .iter()
                        .map(|uv| uv[1])
                        .fold(f32::INFINITY, f32::min),
                );
                let tile = (min_uv - Vec2::splat(10.0)).floor();
                let base = positions.len() as u32;
                positions.extend_from_slice(&self.positions[first..first + 4]);
                normals.extend_from_slice(&self.normals[first..first + 4]);
                for uv in quad_uvs {
                    let local = (Vec2::from_array(*uv) - Vec2::splat(10.0) - tile)
                        .clamp(Vec2::ZERO, Vec2::ONE);
                    uvs.push(
                        (tile * span + Vec2::splat(inset) + local * (span - 2.0 * inset))
                            .to_array(),
                    );
                }
                indices.extend(
                    self.indices[q * 6..q * 6 + 6]
                        .iter()
                        .map(|i| base + *i - first as u32),
                );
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
                if normal.y.abs() > 0.5 {
                    p.xz()
                } else if normal.x.abs() > 0.5 {
                    Vec2::new(p.z, -p.y)
                } else {
                    Vec2::new(p.x, -p.y)
                }
            };
            let tile = Vec2::from_array(self.uvs[first]) - Vec2::splat(10.0);
            let span = 1.0 / ATLAS_COLS as f32;
            // Keep a 2% gutter inside each atlas tile to prevent neighboring tiles bleeding.
            let inset = span * 0.02;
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
                        uvs.push(
                            (tile * span + Vec2::splat(inset) + local * (span - 2.0 * inset))
                                .to_array(),
                        );
                    }
                    indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
                }
            }
        }
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
        let has_raytracing_geometry = !indices.is_empty();
        mesh.insert_indices(Indices::U32(indices));
        if !has_raytracing_geometry {
            mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, Vec::<[f32; 4]>::new());
        } else {
            mesh.generate_tangents()
                .expect("voxel quads must have non-degenerate atlas UVs");
        }
        mesh.enable_raytracing = has_raytracing_geometry;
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
        rt_hidden_quads: Vec::new(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct MaskCell {
    slot: u16,
    is_translucent: bool,
    is_glass: bool,
    is_leaves: bool,
    is_ice: bool,
    rt_hidden: bool,
    touches_water: bool,
    water_depth: u8,
    ao: [u8; 4],
    sky_corners: [u8; 4],
    block_corners: [u8; 4],
}

// box_quad corner indices in mask order: (0,0), (1,0), (0,1), (1,1).
const MASK_CORNERS: [[usize; 4]; 6] = [
    [0, 3, 1, 2],
    [3, 0, 2, 1],
    [0, 3, 1, 2],
    [1, 2, 0, 3],
    [3, 0, 2, 1],
    [0, 3, 1, 2],
];

impl MaskCell {
    fn can_extend(self, other: Self, corners: [usize; 4], du: usize, dv: usize) -> bool {
        if self.slot != other.slot
            || self.is_translucent != other.is_translucent
            || self.is_glass != other.is_glass
            || self.is_leaves != other.is_leaves
            || self.is_ice != other.is_ice
            || self.rt_hidden != other.rt_hidden
            || self.touches_water != other.touches_water
            || self.water_depth != other.water_depth
        {
            return false;
        }
        fn follows_plane(
            start: [u8; 4],
            next: [u8; 4],
            corners: [usize; 4],
            du: i32,
            dv: i32,
            tolerance: i32,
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
            // X is contiguous in ChunkData. Copy each row in bulk instead of
            // performing three indexed pushes per voxel on the game thread.
            let start = ChunkData::idx(0, y, z);
            let row = start..start + W;
            blocks.extend_from_slice(&chunk.blocks[row.clone()]);
            sky.extend_from_slice(&chunk.sky[row.clone()]);
            block_light.extend_from_slice(&chunk.block_light[row]);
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
            return Some(Block::AIR);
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
fn solid_for_ao<S: MeshVoxelSource>(chunk: &ChunkData, source: &S, x: i32, y: i32, z: i32) -> bool {
    if y < 0 {
        return false;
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

    if bx > 1 && bx < W as i32 - 2 && by > 1 && by < H as i32 - 2 && bz > 1 && bz < D as i32 - 2 {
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
        let l = if occ {
            (0, 0)
        } else {
            source.light_at(chunk, px, py, pz)
        };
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
    if crate::render_engine::rt_active() {
        // In Solari modes the chunk raster mesh feeds `StandardMaterial`, which
        // multiplies vertex colors into albedo. Baked AO + face shading would
        // stack on top of the ray-traced lighting and tar the block edges —
        // hand pure albedo to the renderer instead.
        return [1.0, 1.0, 1.0, 1.0];
    }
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
    texture_layout: &BlockTextureLayout,
) -> ChunkMeshes {
    build_chunk_mesh_impl(chunk, world, tile_size, texture_layout, false)
}

pub(crate) fn build_stream_chunk_mesh(
    chunk: &ChunkData,
    world: &super::chunk::VoxelWorld,
    tile_size: u32,
    texture_layout: &BlockTextureLayout,
    simplified: bool,
) -> ChunkMeshes {
    build_chunk_mesh_impl(chunk, world, tile_size, texture_layout, simplified)
}

pub fn build_chunk_mesh_with_borders(
    chunk: &ChunkData,
    borders: &ChunkBorders,
    tile_size: u32,
    texture_layout: &BlockTextureLayout,
    simplified: bool,
) -> ChunkMeshes {
    build_chunk_mesh_impl(chunk, borders, tile_size, texture_layout, simplified)
}

fn build_chunk_mesh_impl<S: MeshVoxelSource>(
    chunk: &ChunkData,
    source: &S,
    tile_size: u32,
    texture_layout: &BlockTextureLayout,
    simplified: bool,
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
                if b.is_fluid()
                    || b == Block::TORCH
                    || b == Block::CACTUS
                    || (!simplified && b.is_decoration())
                    || generated_geometry(b).is_some()
                {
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
        let mut water_depths = bevy::platform::collections::HashMap::new();
        for y in 0..active_h as i32 {
            for z in 0..D as i32 {
                for x in 0..W as i32 {
                    let block = chunk.get(x, y, z);
                    if block.is_fluid() {
                        emit_fluid_cell(
                            if block.is_translucent() {
                                &mut water
                            } else {
                                &mut opaque
                            },
                            block,
                            x,
                            y,
                            z,
                            chunk,
                            source,
                            &face_normals,
                            texture_layout,
                            &mut water_depths,
                        );
                        continue;
                    }
                    if let Some(shape) = generated_geometry(block) {
                        let (sky, blk) = source.light_at(chunk, x, y, z);
                        emit_generated_shape(
                            &mut opaque,
                            block,
                            shape,
                            x as f32,
                            y as f32,
                            z as f32,
                            tile_size,
                            sky,
                            blk,
                            chunk,
                            source,
                            texture_layout,
                        );
                        continue;
                    }
                    if block.is_decoration() {
                        if simplified {
                            continue;
                        }
                        let (sky, blk) = source.light_at(chunk, x, y, z);
                        if block == Block::PEBBLES || block == Block::SMALL_ROCK {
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
                                texture_layout,
                            );
                        } else {
                            let first_quad = (opaque.positions.len() / 4) as u32;
                            emit_cross_quad(
                                &mut opaque,
                                block,
                                x as f32,
                                y as f32,
                                z as f32,
                                tile_size,
                                sky,
                                blk,
                                texture_layout,
                            );
                            // Thin alpha-cutout cards otherwise produce disproportionately
                            // dark, hard ray-traced shadows at grazing sun angles.
                            opaque.rt_hidden_quads.extend(first_quad..(opaque.positions.len() / 4) as u32);
                        }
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
                            opaque.indices.extend([
                                base,
                                base + 1,
                                base + 2,
                                base,
                                base + 2,
                                base + 3,
                            ]);
                        }
                        continue;
                    }

                    let inset = 1.0 / 16.0;
                    for (face, (dx, dy, dz)) in dirs.iter().enumerate() {
                        let neighbour = source.block_at(chunk, x + dx, y + dy, z + dz);
                        if neighbour.is_some_and(|other| {
                            other.is_opaque_for_culling() || other == Block::CACTUS
                        }) {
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
                        opaque.uvs.extend(uv_quad(
                            texture_slot(block, face, texture_layout),
                            tile_size,
                        ));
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
                            opaque.uvs.extend(uv_quad(
                                texture_slot(block, face, texture_layout),
                                tile_size,
                            ));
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

        let is_side_face = matches!(face, 0 | 1 | 4 | 5);
        for s in 0..slice_len {
            mask.fill(None);
            let mut has_any = false;
            let mut band_skip = [false; Y_BANDS];
            let s_idx = s as usize;
            if is_side_face {
                // Pasma 16 y zasłonięte po OBU stronach płaszczyzny (pełne
                // kolumny `occludes_full_face`) nie mają żadnych ścian —
                // pomijamy je bez skanowania komórek maski.
                let nplane = match face {
                    0 => s_idx.checked_add(1).filter(|&n| n < W),
                    1 => s_idx.checked_sub(1),
                    4 => s_idx.checked_add(1).filter(|&n| n < D),
                    _ => s_idx.checked_sub(1),
                };
                if let Some(n) = nplane {
                    let (limit, x_face) = if matches!(face, 0 | 1) {
                        (D, true)
                    } else {
                        (W, false)
                    };
                    for b in 0..Y_BANDS {
                        let mut all = true;
                        for t in 0..limit {
                            let (ax, az, bx, bz) = if x_face {
                                (s_idx, t, n, t)
                            } else {
                                (t, s_idx, t, n)
                            };
                            let ca = chunk.col_band_opaque[(az * W + ax) * Y_BANDS + b];
                            let cb = chunk.col_band_opaque[(bz * W + bx) * Y_BANDS + b];
                            if ca < Y_BAND_H as u8 || cb < Y_BAND_H as u8 {
                                all = false;
                                break;
                            }
                        }
                        band_skip[b] = all;
                    }
                }
            } else {
                // Poziom y zasłonięty w całości u góry i u dołu (256/256) —
                // zero ścian w obie strony.
                let nb = if face == 2 {
                    s_idx.checked_add(1).filter(|&n| n < H)
                } else {
                    s_idx.checked_sub(1)
                };
                if chunk.layer_opaque[s_idx] == (W * D) as u16
                    && nb.is_some_and(|n| chunk.layer_opaque[n] == (W * D) as u16)
                {
                    continue;
                }
            }
            for v in 0..v_len {
                if is_side_face && band_skip[v / Y_BAND_H] {
                    continue;
                }
                for u in 0..u_len {
                    let (x, y, z) = match face {
                        0 | 1 => (s, v as i32, u as i32),
                        2 | 3 => (u as i32, s, v as i32),
                        _ => (u as i32, v as i32, s),
                    };
                    let block = chunk.get(x, y, z);
                    if block == Block::AIR
                        || block.is_fluid()
                        || block == Block::TORCH
                        || block == Block::CACTUS
                        || block.is_decoration()
                        || generated_geometry(block).is_some()
                    {
                        continue;
                    }
                    let is_trans = block.is_translucent();
                    let is_leaves = block.is_leaves();
                    let neighbour = source.block_at(chunk, x + dx, y + dy, z + dz);
                    let neighbour_occludes = neighbour.is_some_and(occludes_full_cube_face);
                    let should_cull = if is_trans || !block.is_opaque() {
                        neighbour_occludes || neighbour.is_some_and(|other| other == block)
                    } else {
                        neighbour_occludes
                    };
                    if should_cull {
                        continue;
                    }

                    let ao = if is_trans {
                        [3u8; 4]
                    } else {
                        compute_face_ao(chunk, source, x, y, z, face)
                    };
                    // Geometry LOD must not change the baked appearance of shared faces.
                    // Smooth sky/block light and AO stay consistent across the LOD seam.
                    let (sky_corners, block_corners) =
                        compute_face_smooth_light(chunk, source, x, y, z, face);

                    mask[v * u_len + u] = Some(MaskCell {
                        slot: texture_slot(block, face, texture_layout) as u16,
                        is_translucent: is_trans,
                        is_glass: block.is_glass(),
                        is_leaves,
                        is_ice: matches!(block, Block::ICE | Block::PACKED_ICE | Block::BLUE_ICE),
                        rt_hidden: !block.casts_ray_shadow(),
                        touches_water: neighbour.is_some_and(Block::is_water),
                        water_depth: 0,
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
                    while u0 + w < u_len
                        && mask[v0 * u_len + u0 + w]
                            .is_some_and(|next| cell.can_extend(next, corners, w, 0))
                    {
                        w += 1;
                    }

                    let mut h = 1;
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

                    // Preserve the actual values at the outer corners of the merged face.
                    let mut cell = cell;
                    for (corner, (du, dv)) in
                        corners
                            .into_iter()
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
                            (v0 + h) as f32,
                            (u0 + w) as f32,
                        ),
                        2 | 3 => (
                            u0 as f32,
                            s as f32,
                            v0 as f32,
                            (u0 + w) as f32,
                            (s + 1) as f32,
                            (v0 + h) as f32,
                        ),
                        _ => (
                            u0 as f32,
                            v0 as f32,
                            s as f32,
                            (u0 + w) as f32,
                            (v0 + h) as f32,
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
                    if cell.rt_hidden {
                        target.rt_hidden_quads.push(base / 4);
                    }
                    target.normals.extend([face_normals[face]; 4]);
                    target.colors.extend(face_colors_ao(face, cell.ao));
                    target.uvs.extend(greedy_uv_quad(cell.slot as usize));
                    // UV1.y bands: block light [0, 1], foliage +4, ice +8.
                    let material_offset = if cell.is_glass {
                        12.0
                    } else if cell.is_ice {
                        8.0
                    } else if cell.is_leaves {
                        4.0
                    } else {
                        0.0
                    };
                    let water_offset = if cell.water_depth > 0 {
                        2.0 + 2.0 * f32::from(cell.water_depth)
                    } else if cell.touches_water {
                        2.0
                    } else {
                        0.0
                    };
                    let luvs = [
                        [
                            water_offset + cell.sky_corners[0] as f32 / 60.0,
                            material_offset + cell.block_corners[0] as f32 / 60.0,
                        ],
                        [
                            water_offset + cell.sky_corners[1] as f32 / 60.0,
                            material_offset + cell.block_corners[1] as f32 / 60.0,
                        ],
                        [
                            water_offset + cell.sky_corners[2] as f32 / 60.0,
                            material_offset + cell.block_corners[2] as f32 / 60.0,
                        ],
                        [
                            water_offset + cell.sky_corners[3] as f32 / 60.0,
                            material_offset + cell.block_corners[3] as f32 / 60.0,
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
                        target.indices.extend([
                            base + 1,
                            base + 2,
                            base + 3,
                            base + 1,
                            base + 3,
                            base,
                        ]);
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
    texture_layout: &BlockTextureLayout,
) {
    let id = generated_item_id(block).unwrap_or("");
    let normal_a = [0.707f32, 0.0, 0.707];
    let normal_b = [-0.707f32, 0.0, 0.707];
    let col_top = [1.0f32, 1.0, 1.0, 1.0];
    let col_bot = [0.85f32, 0.85, 0.85, 1.0];
    let luv_veg = [sky as f32 / 15.0, 2.0 + blk as f32 / 15.0];

    let top_slot = texture_slot(block, 2, texture_layout);
    let bottom_slot = texture_slot(block, 3, texture_layout);
    if is_two_block_plant(id) && top_slot != bottom_slot {
        let lower_front = bottom_slot;
        let lower_back = bottom_slot;
        let upper_front = top_slot;
        let upper_back = top_slot;
        let lower_front_uv = uv_quad(lower_front, tile_size);
        let lower_back_uv = uv_quad(lower_back, tile_size);
        let upper_front_uv = uv_quad(upper_front, tile_size);
        let upper_back_uv = uv_quad(upper_back, tile_size);
        for base_y in [fy, fy + 1.0] {
            let (front_uv, back_uv) = if base_y == fy {
                (&lower_front_uv, &lower_back_uv)
            } else {
                (&upper_front_uv, &upper_back_uv)
            };
            emit_cross_plane(
                mesh, fx, base_y, fz, 1.0, 0.76, true, front_uv, back_uv, normal_a, col_top,
                col_bot, luv_veg,
            );
            emit_cross_plane(
                mesh, fx, base_y, fz, 1.0, 0.76, false, front_uv, back_uv, normal_b, col_top,
                col_bot, luv_veg,
            );
        }
        if id == "sunflower" {
            let front_uv = uv_quad(top_slot, tile_size);
            let back_uv = uv_quad(top_slot, tile_size);
            emit_cross_plane(
                mesh,
                fx,
                fy + 1.28,
                fz,
                0.58,
                0.50,
                true,
                &front_uv,
                &back_uv,
                normal_a,
                col_top,
                col_bot,
                luv_veg,
            );
            emit_cross_plane(
                mesh,
                fx,
                fy + 1.28,
                fz,
                0.58,
                0.50,
                false,
                &front_uv,
                &back_uv,
                normal_b,
                col_top,
                col_bot,
                luv_veg,
            );
        }
        return;
    }

    let front_slot = texture_slot(block, 4, texture_layout);
    let back_slot = texture_slot(block, 5, texture_layout);
    let front_uvs = uv_quad(front_slot, tile_size);
    let back_uvs = uv_quad(back_slot, tile_size);
    let h = match block {
        Block::TALL_GRASS | Block::FERN => 0.92,
        Block::BUSH => 0.95,
        Block::DEAD_BUSH => 0.86,
        _ => 0.82,
    };

    emit_cross_plane(
        mesh, fx, fy, fz, h, 0.76, true, &front_uvs, &back_uvs, normal_a, col_top, col_bot, luv_veg,
    );
    emit_cross_plane(
        mesh, fx, fy, fz, h, 0.76, false, &front_uvs, &back_uvs, normal_b, col_top, col_bot,
        luv_veg,
    );
}

fn is_two_block_plant(id: &str) -> bool {
    matches!(
        id,
        "large_fern"
            | "lilac"
            | "peony"
            | "rose_bush"
            | "sunflower"
            | "pitcher_plant"
            | "tall_grass"
            | "tall_dry_grass"
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_cross_plane(
    mesh: &mut BuiltMesh,
    fx: f32,
    fy: f32,
    fz: f32,
    height: f32,
    width: f32,
    diag_a: bool,
    front_uvs: &[[f32; 2]; 4],
    back_texture_uvs: &[[f32; 2]; 4],
    normal: [f32; 3],
    col_top: [f32; 4],
    col_bot: [f32; 4],
    luv_veg: [f32; 2],
) {
    let margin = (1.0 - width) * 0.5;
    let (x0, z0, x1, z1) = if diag_a {
        (
            fx + margin,
            fz + margin,
            fx + 1.0 - margin,
            fz + 1.0 - margin,
        )
    } else {
        (
            fx + 1.0 - margin,
            fz + margin,
            fx + margin,
            fz + 1.0 - margin,
        )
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
    let back_uvs = [
        back_texture_uvs[3],
        back_texture_uvs[2],
        back_texture_uvs[1],
        back_texture_uvs[0],
    ];

    let base_front = mesh.positions.len() as u32;
    mesh.positions.extend(front_positions);
    mesh.normals.extend([foliage_normal; 4]);
    mesh.colors.extend([col_bot, col_top, col_top, col_bot]);
    mesh.uvs.extend(front_uvs);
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
    texture_layout: &BlockTextureLayout,
) {
    let slot = texture_slot(block, 2, texture_layout);
    let uvs = uv_quad(slot, tile_size);
    let h_val =
        ((fx as i32).wrapping_mul(73856093) ^ (fz as i32).wrapping_mul(19349663)).unsigned_abs();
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
        mesh.positions
            .extend(box_quad(x0, fy, z0, x1, y1, z1, face));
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
        return Some(Block::AIR);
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

fn generated_item_id(block: Block) -> Option<&'static str> {
    generated_block_index(block.0)
        .and_then(|index| GENERATED_BLOCKS.get(index).map(|info| info.item_id))
}

fn texture_slot(block: Block, face: usize, texture_layout: &BlockTextureLayout) -> usize {
    if block.is_water() {
        return 6;
    }
    if block.is_lava() {
        return LAVA_TEXTURE_SLOT;
    }
    if let Some(index) = generated_block_index(block.0) {
        return texture_layout
            .generated_face_slot(index, face)
            .unwrap_or(LEGACY_TEXTURE_COUNT + index);
    }

    match block {
        Block::GRASS if face == 2 => 0,
        Block::GRASS if face == 3 => 2,
        Block::GRASS => 1,
        Block::DIRT => 2,
        Block::STONE => 3,
        Block::LOG if face == 2 || face == 3 => 7,
        Block::LOG => 4,
        Block::LEAVES => 5,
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

pub(crate) fn build_emissive_block_mesh(
    block: Block,
    size: f32,
    texture_layout: &BlockTextureLayout,
) -> Mesh {
    let normals = [
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    let half = size * 0.5;
    let mut built = BuiltMesh {
        positions: Vec::with_capacity(24),
        normals: Vec::with_capacity(24),
        colors: Vec::new(),
        uvs: Vec::with_capacity(24),
        light_uvs: Vec::new(),
        indices: Vec::with_capacity(36),
        rt_hidden_quads: Vec::new(),
    };

    for (face, normal) in normals.iter().enumerate() {
        let base = built.positions.len() as u32;
        built
            .positions
            .extend(box_quad(-half, -half, -half, half, half, half, face));
        built.normals.extend([*normal; 4]);
        built
            .uvs
            .extend(uv_quad(texture_slot(block, face, texture_layout), 64));
        built
            .indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    built.to_solari_mesh(false)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GeneratedGeometry {
    EnchantingTable,
    Slab,
    Stairs,
    PressurePlate,
    Trapdoor,
    TrapdoorOpen,
    Door,
    DoorOpen,
    Beacon,
    Cauldron,
    Banner,
    DaylightDetector,
    Button,
    Rail,
    Fence,
    FenceGate,
    Wall,
    Pane,
    Sign,
    HangingSign,
    Carpet,
    Bed,
    Cake,
    Farmland,
    Anvil,
}

fn generated_geometry(block: Block) -> Option<GeneratedGeometry> {
    if block.is_open_variant() {
        let id = block.generated_info()?.item_id;
        return Some(if id.ends_with("_trapdoor") {
            GeneratedGeometry::TrapdoorOpen
        } else {
            GeneratedGeometry::DoorOpen
        });
    }
    let id = generated_item_id(block)?;
    Some(if id == "enchanting_table" {
        GeneratedGeometry::EnchantingTable
    } else if id == "beacon" {
        GeneratedGeometry::Beacon
    } else if id == "cauldron" {
        GeneratedGeometry::Cauldron
    } else if id == "daylight_detector" {
        GeneratedGeometry::DaylightDetector
    } else if id.ends_with("_banner") {
        GeneratedGeometry::Banner
    } else if id.ends_with("_slab") {
        GeneratedGeometry::Slab
    } else if id.ends_with("_stairs") {
        GeneratedGeometry::Stairs
    } else if id.ends_with("_pressure_plate") {
        GeneratedGeometry::PressurePlate
    } else if id.ends_with("_trapdoor") {
        GeneratedGeometry::Trapdoor
    } else if id.ends_with("_door") {
        GeneratedGeometry::Door
    } else if id.ends_with("_button") {
        GeneratedGeometry::Button
    } else if id == "rail" || id.ends_with("_rail") {
        GeneratedGeometry::Rail
    } else if id.ends_with("_fence_gate") {
        GeneratedGeometry::FenceGate
    } else if id.ends_with("_fence") {
        GeneratedGeometry::Fence
    } else if id.ends_with("_wall") {
        GeneratedGeometry::Wall
    } else if id == "iron_bars" || id.ends_with("_pane") {
        GeneratedGeometry::Pane
    } else if id.ends_with("_hanging_sign") {
        GeneratedGeometry::HangingSign
    } else if id.ends_with("_sign") {
        GeneratedGeometry::Sign
    } else if id.ends_with("_carpet") {
        GeneratedGeometry::Carpet
    } else if id.ends_with("_bed") {
        GeneratedGeometry::Bed
    } else if id == "cake" {
        GeneratedGeometry::Cake
    } else if id == "farmland" || id == "dirt_path" {
        GeneratedGeometry::Farmland
    } else if id == "anvil" || id.ends_with("_anvil") {
        GeneratedGeometry::Anvil
    } else {
        return None;
    })
}

fn occludes_full_cube_face(block: Block) -> bool {
    // Pojedyncza definicja predykatu cullingu — używana też przez liczniki
    // `col_band_opaque`/`layer_opaque` w ChunkData (skipy poniżej).
    block.occludes_full_face()
}

/// Collision box top of `block` within its own cell, in cell units (0..=1],
/// or `None` when the block does not collide (air, fluids, decorations).
/// Partial blocks such as slabs and closed trapdoors report their visual top
/// so the player can stand and walk on their actual top face.
pub fn collision_top(block: Block) -> Option<f32> {
    if !block.solid() {
        return None;
    }
    Some(match generated_geometry(block) {
        Some(
            GeneratedGeometry::Slab | GeneratedGeometry::Cake | GeneratedGeometry::DaylightDetector,
        ) => 0.5,
        Some(GeneratedGeometry::Trapdoor) => 0.1875,
        // Open doors and trapdoors must let the player walk through — that is
        // the whole point of opening them.
        Some(GeneratedGeometry::DoorOpen | GeneratedGeometry::TrapdoorOpen) => return None,
        Some(GeneratedGeometry::Farmland) => 0.9375,
        _ => 1.0,
    })
}

#[allow(clippy::too_many_arguments)]
fn emit_generated_shape<S: MeshVoxelSource>(
    mesh: &mut BuiltMesh,
    block: Block,
    shape: GeneratedGeometry,
    fx: f32,
    fy: f32,
    fz: f32,
    tile_size: u32,
    sky: u8,
    blk: u8,
    chunk: &ChunkData,
    source: &S,
    texture_layout: &BlockTextureLayout,
) {
    let normals = [
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    let light = [sky as f32 / 15.0, blk as f32 / 15.0];
    let (ix, iy, iz) = (fx as i32, fy as i32, fz as i32);
    macro_rules! add_box {
        ($x0:expr, $y0:expr, $z0:expr, $x1:expr, $y1:expr, $z1:expr) => {
            emit_shape_box(
                mesh,
                block,
                fx,
                fy,
                fz,
                $x0,
                $y0,
                $z0,
                $x1,
                $y1,
                $z1,
                tile_size,
                ix,
                iy,
                iz,
                light,
                chunk,
                source,
                texture_layout,
                &normals,
                None,
            )
        };
    }
    macro_rules! add_box_tex {
        ($slot:expr, $x0:expr, $y0:expr, $z0:expr, $x1:expr, $y1:expr, $z1:expr) => {
            emit_shape_box(
                mesh,
                block,
                fx,
                fy,
                fz,
                $x0,
                $y0,
                $z0,
                $x1,
                $y1,
                $z1,
                tile_size,
                ix,
                iy,
                iz,
                light,
                chunk,
                source,
                texture_layout,
                &normals,
                Some($slot),
            )
        };
    }

    match shape {
        GeneratedGeometry::EnchantingTable => {
            add_box!(0.0, 0.0, 0.0, 1.0, 0.625, 1.0);
            emit_enchanting_table_book(
                mesh,
                fx,
                fy,
                fz,
                texture_layout.enchanting_table_book_slot(),
                light,
                &normals,
                tile_size,
            );
        }
        GeneratedGeometry::Slab => add_box!(0.0, 0.0, 0.0, 1.0, 0.5, 1.0),
        GeneratedGeometry::Stairs => {
            // A default-facing stair: a lower half-block plus a raised rear half.
            add_box!(0.0, 0.0, 0.0, 1.0, 0.5, 1.0);
            add_box!(0.0, 0.5, 0.0, 1.0, 1.0, 0.5);
        }
        GeneratedGeometry::PressurePlate => {
            add_box!(0.0625, 0.0, 0.0625, 0.9375, 0.0625, 0.9375)
        }
        GeneratedGeometry::Trapdoor => add_box!(0.0, 0.0, 0.0, 1.0, 0.1875, 1.0),
        GeneratedGeometry::TrapdoorOpen => {
            // Open trapdoors stand as a thin vertical panel along the +z edge
            // of the cell, mirroring the closed plate's footprint edge.
            add_box!(0.0, 0.0, 0.8125, 1.0, 1.0, 1.0)
        }
        // Closed doors hang on the +z edge (like Minecraft); open doors swing
        // flat against the -x wall of the cell so the doorway stays passable.
        GeneratedGeometry::Door => add_box!(0.0, 0.0, 0.8125, 1.0, 2.0, 1.0),
        GeneratedGeometry::DoorOpen => add_box!(0.0, 0.0, 0.0, 0.1875, 2.0, 1.0),
        GeneratedGeometry::Beacon => {
            // Glass shell (face slots carry block/glass) around the beacon
            // core texture, matching the Minecraft look.
            add_box!(0.0, 0.0, 0.0, 1.0, 1.0, 1.0);
            let core_slot = generated_block_index(block.0)
                .map(|index| LEGACY_TEXTURE_COUNT + index)
                .unwrap_or(0);
            add_box_tex!(core_slot, 0.25, 0.25, 0.25, 0.75, 0.75, 0.75);
        }
        GeneratedGeometry::Cauldron => {
            // Hollow bowl: outer walls plus a raised inner floor so the
            // interior walls are visible from inside, like Minecraft.
            add_box!(0.0, 0.0, 0.0, 0.125, 0.75, 1.0);
            add_box!(0.875, 0.0, 0.0, 1.0, 0.75, 1.0);
            add_box!(0.125, 0.0, 0.0, 0.875, 0.75, 0.125);
            add_box!(0.125, 0.0, 0.875, 0.875, 0.75, 1.0);
            add_box!(0.125, 0.0, 0.125, 0.875, 0.25, 0.875);
        }
        GeneratedGeometry::Banner => {
            // Two-block-tall flag: thin pole with a hanging cloth panel.
            add_box!(0.4375, 0.0, 0.4375, 0.5625, 2.0, 0.5625);
            add_box!(0.25, 0.875, 0.375, 0.75, 1.9375, 0.625);
        }
        GeneratedGeometry::DaylightDetector => {
            add_box!(0.0, 0.0, 0.0, 1.0, 0.5, 1.0)
        }
        GeneratedGeometry::Button => {
            add_box!(0.3125, 0.3125, 0.8125, 0.6875, 0.6875, 0.9375)
        }
        GeneratedGeometry::Rail => {
            // Rails render as a flat sprite on the ground like Minecraft: a
            // paper-thin plate shows the rail texture on top without building
            // a raised 3D model with sleepers and side rails.
            add_box!(0.0, 0.0, 0.0, 1.0, 0.02, 1.0);
        }
        GeneratedGeometry::Fence => {
            add_box!(0.375, 0.0, 0.375, 0.625, 1.0, 0.625);
            add_box!(0.0, 0.35, 0.40, 1.0, 0.48, 0.60);
            add_box!(0.0, 0.72, 0.40, 1.0, 0.85, 0.60);
            add_box!(0.40, 0.35, 0.0, 0.60, 0.48, 1.0);
            add_box!(0.40, 0.72, 0.0, 0.60, 0.85, 1.0);
        }
        GeneratedGeometry::FenceGate => {
            add_box!(0.06, 0.0, 0.375, 0.20, 1.0, 0.625);
            add_box!(0.80, 0.0, 0.375, 0.94, 1.0, 0.625);
            add_box!(0.20, 0.30, 0.40, 0.80, 0.43, 0.60);
            add_box!(0.20, 0.67, 0.40, 0.80, 0.80, 0.60);
        }
        GeneratedGeometry::Wall => {
            add_box!(0.25, 0.0, 0.25, 0.75, 0.875, 0.75);
            add_box!(0.0, 0.0, 0.40, 1.0, 0.75, 0.60);
            add_box!(0.40, 0.0, 0.0, 0.60, 0.75, 1.0);
        }
        GeneratedGeometry::Pane => {
            add_box!(0.4375, 0.0, 0.0, 0.5625, 1.0, 1.0);
            add_box!(0.0, 0.0, 0.4375, 1.0, 1.0, 0.5625);
        }
        GeneratedGeometry::Sign => {
            add_box!(0.10, 0.30, 0.4375, 0.90, 0.90, 0.5625);
            add_box!(0.4375, 0.0, 0.4375, 0.5625, 0.34, 0.5625);
        }
        GeneratedGeometry::HangingSign => {
            // Two thin chains carrying a flat sign board.
            add_box!(0.25, 0.85, 0.46875, 0.3125, 1.0, 0.53125);
            add_box!(0.6875, 0.85, 0.46875, 0.75, 1.0, 0.53125);
            add_box!(0.0625, 0.35, 0.4375, 0.9375, 0.85, 0.5625);
        }
        GeneratedGeometry::Carpet => add_box!(0.0, 0.0, 0.0, 1.0, 0.0625, 1.0),
        GeneratedGeometry::Bed => {
            add_box!(0.0, 0.0, 0.0, 1.0, 0.5, 1.0);
            add_box!(0.0, 0.5, 0.0, 0.5, 0.625, 0.35);
        }
        GeneratedGeometry::Cake => add_box!(0.0625, 0.0, 0.0625, 0.9375, 0.5, 0.9375),
        GeneratedGeometry::Farmland => add_box!(0.0, 0.0, 0.0, 1.0, 0.9375, 1.0),
        GeneratedGeometry::Anvil => {
            add_box!(0.25, 0.0, 0.25, 0.75, 0.125, 0.75);
            add_box!(0.3125, 0.125, 0.3125, 0.6875, 0.625, 0.6875);
            add_box!(0.125, 0.625, 0.1875, 0.875, 0.8125, 0.8125);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_shape_box<S: MeshVoxelSource>(
    mesh: &mut BuiltMesh,
    block: Block,
    fx: f32,
    fy: f32,
    fz: f32,
    x0: f32,
    y0: f32,
    z0: f32,
    x1: f32,
    y1: f32,
    z1: f32,
    tile_size: u32,
    ix: i32,
    iy: i32,
    iz: i32,
    light: [f32; 2],
    chunk: &ChunkData,
    source: &S,
    texture_layout: &BlockTextureLayout,
    normals: &[[f32; 3]; 6],
    slot_override: Option<usize>,
) {
    if x1 <= x0 || y1 <= y0 || z1 <= z0 {
        return;
    }
    let directions = [
        (1, 0, 0),
        (-1, 0, 0),
        (0, 1, 0),
        (0, -1, 0),
        (0, 0, 1),
        (0, 0, -1),
    ];
    for face in 0..6 {
        let touches_cell_border = match face {
            0 => x1 >= 1.0,
            1 => x0 <= 0.0,
            2 => y1 >= 1.0,
            3 => y0 <= 0.0,
            4 => z1 >= 1.0,
            _ => z0 <= 0.0,
        };
        let (dx, dy, dz) = directions[face];
        let neighbour = source.block_at(chunk, ix + dx, iy + dy, iz + dz);
        if touches_cell_border && neighbour.is_some_and(occludes_full_cube_face) {
            continue;
        }
        let face_light = if neighbour.is_some_and(Block::is_water) {
            [2.0 + light[0], light[1]]
        } else {
            light
        };
        let positions = box_quad(fx + x0, fy + y0, fz + z0, fx + x1, fy + y1, fz + z1, face);
        let base = mesh.positions.len() as u32;
        mesh.positions.extend(positions);
        mesh.normals.extend([normals[face]; 4]);
        mesh.colors.extend([face_color(face, 3); 4]);
        let slot = slot_override.unwrap_or_else(|| texture_slot(block, face, texture_layout));
        mesh.uvs.extend(uv_quad(slot, tile_size));
        mesh.light_uvs.extend([face_light; 4]);
        mesh.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        if !block.casts_ray_shadow() {
            mesh.rt_hidden_quads
                .push((mesh.positions.len() / 4 - 1) as u32);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_enchanting_table_book(
    mesh: &mut BuiltMesh,
    fx: f32,
    fy: f32,
    fz: f32,
    texture_slot: usize,
    light: [f32; 2],
    normals: &[[f32; 3]; 6],
    tile_size: u32,
) {
    // A small raised spine and two pitched page leaves give the block its recognizable
    // floating open-book silhouette without changing its persisted block representation.
    emit_uniform_box(
        mesh,
        texture_slot,
        fx + 0.465,
        fy + 0.79,
        fz + 0.25,
        fx + 0.535,
        fy + 1.02,
        fz + 0.75,
        light,
        normals,
        tile_size,
    );
    let left = [
        [fx + 0.18, fy + 0.87, fz + 0.25],
        [fx + 0.18, fy + 0.87, fz + 0.75],
        [fx + 0.50, fy + 1.04, fz + 0.75],
        [fx + 0.50, fy + 1.04, fz + 0.25],
    ];
    let right = [
        [fx + 0.50, fy + 1.04, fz + 0.25],
        [fx + 0.50, fy + 1.04, fz + 0.75],
        [fx + 0.82, fy + 0.87, fz + 0.75],
        [fx + 0.82, fy + 0.87, fz + 0.25],
    ];
    emit_double_sided_panel(mesh, left, texture_slot, light, tile_size);
    emit_double_sided_panel(mesh, right, texture_slot, light, tile_size);
}

fn emit_uniform_box(
    mesh: &mut BuiltMesh,
    texture_slot: usize,
    x0: f32,
    y0: f32,
    z0: f32,
    x1: f32,
    y1: f32,
    z1: f32,
    light: [f32; 2],
    normals: &[[f32; 3]; 6],
    tile_size: u32,
) {
    for face in 0..6 {
        let base = mesh.positions.len() as u32;
        mesh.positions
            .extend(box_quad(x0, y0, z0, x1, y1, z1, face));
        mesh.normals.extend([normals[face]; 4]);
        mesh.colors.extend([face_color(face, 3); 4]);
        mesh.uvs.extend(uv_quad(texture_slot, tile_size));
        mesh.light_uvs.extend([light; 4]);
        mesh.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

fn emit_double_sided_panel(
    mesh: &mut BuiltMesh,
    positions: [[f32; 3]; 4],
    texture_slot: usize,
    light: [f32; 2],
    tile_size: u32,
) {
    let edge_a = Vec3::from_array(positions[1]) - Vec3::from_array(positions[0]);
    let edge_b = Vec3::from_array(positions[3]) - Vec3::from_array(positions[0]);
    let normal = edge_a.cross(edge_b).normalize_or_zero();
    let uvs = uv_quad(texture_slot, tile_size);
    let front = mesh.positions.len() as u32;
    mesh.positions.extend(positions);
    mesh.normals.extend([normal.to_array(); 4]);
    mesh.colors.extend([[1.0, 1.0, 1.0, 1.0]; 4]);
    mesh.uvs.extend(uvs);
    mesh.light_uvs.extend([light; 4]);
    mesh.indices
        .extend([front, front + 1, front + 2, front, front + 2, front + 3]);

    let back_positions = [positions[0], positions[3], positions[2], positions[1]];
    let back_uvs = [uvs[0], uvs[3], uvs[2], uvs[1]];
    let back = mesh.positions.len() as u32;
    mesh.positions.extend(back_positions);
    mesh.normals.extend([(-normal).to_array(); 4]);
    mesh.colors.extend([[1.0, 1.0, 1.0, 1.0]; 4]);
    mesh.uvs.extend(back_uvs);
    mesh.light_uvs.extend([light; 4]);
    mesh.indices
        .extend([back, back + 1, back + 2, back, back + 2, back + 3]);
}

const MIN_FLUID_CORNER_HEIGHT: f32 = 1.0 / 36.0;

fn raw_fluid_height(block: Block) -> Option<f32> {
    let kind = block.fluid_kind()?;
    if block.is_falling_fluid() {
        return Some(1.0);
    }
    let level = block.fluid_level().unwrap_or(0);
    if level == 0 {
        return Some(8.0 / 9.0);
    }
    let h = match kind {
        FluidKind::Water => (8.0 - level.min(7) as f32) / 9.0,
        FluidKind::Lava => (8.0 - level.min(4) as f32 * 1.75) / 9.0,
    };
    Some(h.max(1.0 / 9.0))
}

/// Computes the shared Minecraft-style corner height at grid vertex `(cx, y, cz)`,
/// blending the 2x2 neighborhood `(cx - 1..=cx, cz - 1..=cz)` while preventing
/// dry air diagonally behind two solid walls from depressing an interior corner.
fn fluid_corner_height<S: MeshVoxelSource>(
    chunk: &ChunkData,
    source: &S,
    cx: i32,
    y: i32,
    cz: i32,
    kind: FluidKind,
    fallback_h: f32,
) -> f32 {
    let offsets = [(-1, -1), (-1, 0), (0, -1), (0, 0)];
    let mut cells = [None; 4];
    for (i, (ox, oz)) in offsets.into_iter().enumerate() {
        let bx = cx + ox;
        let bz = cz + oz;
        if source
            .block_at(chunk, bx, y + 1, bz)
            .is_some_and(|above| above.fluid_kind() == Some(kind))
        {
            return 1.0;
        }
        cells[i] = source.block_at(chunk, bx, y, bz);
    }

    let is_wall = |idx: usize| -> bool {
        cells[idx].is_some_and(|b| b.fluid_kind() != Some(kind) && b.solid())
    };
    let fluid_mask: [bool; 4] =
        std::array::from_fn(|idx| cells[idx].is_some_and(|b| b.fluid_kind() == Some(kind)));
    // Edges around the 2x2 quad: 0=(-1,-1), 1=(-1,0), 2=(0,-1), 3=(0,0).
    let card_neighbors: [[usize; 2]; 4] = [[1, 2], [0, 3], [0, 3], [1, 2]];

    let mut total_h = 0.0_f32;
    let mut total_w = 0.0_f32;
    for idx in 0..4 {
        let Some(b) = cells[idx] else {
            // Unloaded neighbor chunk: ignore rather than pulling the seam down to 0.
            continue;
        };
        if b.fluid_kind() == Some(kind) {
            let h = raw_fluid_height(b).unwrap_or(fallback_h);
            let weight = if b.is_source_fluid() || b.is_falling_fluid() {
                11.0
            } else {
                1.0
            };
            total_h += h * weight;
            total_w += weight;
        } else if !b.solid() {
            let [n0, n1] = card_neighbors[idx];
            let reachable = fluid_mask[n0]
                || fluid_mask[n1]
                || (!is_wall(n0) && (fluid_mask[3 - idx]))
                || (!is_wall(n1) && (fluid_mask[3 - idx]));
            if reachable {
                total_w += 1.0;
            }
        }
    }

    if total_w > 0.0 {
        (total_h / total_w).clamp(MIN_FLUID_CORNER_HEIGHT, 1.0)
    } else {
        fallback_h.clamp(MIN_FLUID_CORNER_HEIGHT, 1.0)
    }
}

fn fluid_corner_light<S: MeshVoxelSource>(
    chunk: &ChunkData,
    source: &S,
    cx: i32,
    y: i32,
    cz: i32,
) -> [f32; 2] {
    let mut sky_sum = 0u16;
    let mut blk_sum = 0u16;
    for (ox, oz) in [(-1, -1), (-1, 0), (0, -1), (0, 0)] {
        let bx = cx + ox;
        let bz = cz + oz;
        let (s0, b0) = source.light_at(chunk, bx, y, bz);
        let (s1, b1) = source.light_at(chunk, bx, y + 1, bz);
        sky_sum += s0.max(s1) as u16;
        blk_sum += b0.max(b1) as u16;
    }
    [sky_sum as f32 / 60.0, blk_sum as f32 / 60.0]
}

fn fluid_effective_decay<S: MeshVoxelSource>(
    chunk: &ChunkData,
    source: &S,
    x: i32,
    y: i32,
    z: i32,
    kind: FluidKind,
) -> Option<i32> {
    let b = source.block_at(chunk, x, y, z)?;
    if b.fluid_kind() != Some(kind) {
        return None;
    }
    if b.is_source_fluid() {
        return Some(0);
    }
    if b.is_falling_fluid()
        || source
            .block_at(chunk, x, y + 1, z)
            .is_some_and(|above| above.fluid_kind() == Some(kind))
    {
        return Some(0);
    }
    Some(b.fluid_level().unwrap_or(1) as i32)
}

fn fluid_flow_vector<S: MeshVoxelSource>(
    chunk: &ChunkData,
    source: &S,
    x: i32,
    y: i32,
    z: i32,
    block: Block,
    kind: FluidKind,
) -> Vec2 {
    let self_decay = if block.is_source_fluid() || block.is_falling_fluid() {
        0
    } else {
        block.fluid_level().unwrap_or(0) as i32
    };
    let mut flow = Vec2::ZERO;
    let card_dirs = [(1, 0), (-1, 0), (0, 1), (0, -1)];

    for (dx, dz) in card_dirs {
        let nx = x + dx;
        let nz = z + dz;
        let dir = Vec2::new(dx as f32, dz as f32);
        if let Some(nd) = fluid_effective_decay(chunk, source, nx, y, nz, kind) {
            let diff = nd - self_decay;
            if diff != 0 {
                flow += dir * (diff as f32);
            }
        } else if let Some(nb) = source.block_at(chunk, nx, y, nz) {
            if !nb.solid() {
                if let Some(below_d) = fluid_effective_decay(chunk, source, nx, y - 1, nz, kind) {
                    let diff = (below_d + 8) - self_decay;
                    if diff > 0 {
                        flow += dir * (diff as f32);
                    }
                }
            }
        }
    }

    if block.is_falling_fluid() {
        for (dx, dz) in card_dirs {
            let near_wall = source
                .block_at(chunk, x + dx, y, z + dz)
                .is_some_and(Block::solid)
                || source
                    .block_at(chunk, x + dx, y + 1, z + dz)
                    .is_some_and(Block::solid);
            if near_wall {
                flow += Vec2::new(dx as f32, dz as f32) * 6.0;
            }
        }
    }

    flow
}

fn fluid_still_uv_quad(slot: usize) -> [[f32; 2]; 4] {
    let col = (slot % ATLAS_COLS as usize) as f32 + 10.0;
    let row = (slot / ATLAS_COLS as usize) as f32 + 10.0;
    let lo = 0.001_f32;
    let hi = 0.999_f32;
    [
        [col + lo, row + hi],
        [col + lo, row + lo],
        [col + hi, row + lo],
        [col + hi, row + hi],
    ]
}

fn fluid_flowing_top_uv_quad(slot: usize, dir: Vec2) -> [[f32; 2]; 4] {
    let col = (slot % ATLAS_COLS as usize) as f32 + 10.0;
    let row = (slot / ATLAS_COLS as usize) as f32 + 10.0;
    let map_corner = |px: f32, pz: f32| -> [f32; 2] {
        // Flow tiles contain a 2x2 repeat and scroll toward +V in the shader, so
        // aligning +V with -dir makes streaks visibly travel downstream along +dir.
        let u = (0.5 + 0.5 * (px * dir.y - pz * dir.x)).clamp(0.01, 0.99);
        let v = (0.5 + 0.5 * (px * dir.x + pz * dir.y)).clamp(0.01, 0.99);
        [col + u, row + v]
    };
    [
        map_corner(-0.5, -0.5),
        map_corner(-0.5, 0.5),
        map_corner(0.5, 0.5),
        map_corner(0.5, -0.5),
    ]
}

fn fluid_side_uv_quad(slot: usize, h_left: f32, h_right: f32) -> [[f32; 2]; 4] {
    let col = (slot % ATLAS_COLS as usize) as f32 + 10.0;
    let row = (slot / ATLAS_COLS as usize) as f32 + 10.0;
    let u0 = 0.001_f32;
    let u1 = 0.499_f32;
    let v_bot = 0.499_f32;
    let v_top_l = ((1.0 - h_left.clamp(0.0, 1.0)) * 0.498 + 0.001).clamp(0.001, 0.490);
    let v_top_r = ((1.0 - h_right.clamp(0.0, 1.0)) * 0.498 + 0.001).clamp(0.001, 0.490);
    [
        [col + u0, row + v_bot],
        [col + u0, row + v_top_l],
        [col + u1, row + v_top_r],
        [col + u1, row + v_bot],
    ]
}

#[allow(clippy::too_many_arguments)]
fn emit_fluid_cell<S: MeshVoxelSource>(
    target: &mut BuiltMesh,
    block: Block,
    x: i32,
    y: i32,
    z: i32,
    chunk: &ChunkData,
    source: &S,
    face_normals: &[[f32; 3]; 6],
    texture_layout: &BlockTextureLayout,
    water_depths: &mut bevy::platform::collections::HashMap<(i32, i32, i32), u8>,
) {
    let Some(kind) = block.fluid_kind() else {
        return;
    };
    let fx = x as f32;
    let fy = y as f32;
    let fz = z as f32;
    let fallback_h = raw_fluid_height(block).unwrap_or(8.0 / 9.0);
    let above = source.block_at(chunk, x, y + 1, z);
    let above_same = above.is_some_and(|b| b.fluid_kind() == Some(kind));

    let [h00, h01, h11, h10] = if above_same {
        [1.0, 1.0, 1.0, 1.0]
    } else {
        [
            fluid_corner_height(chunk, source, x, y, z, kind, fallback_h),
            fluid_corner_height(chunk, source, x, y, z + 1, kind, fallback_h),
            fluid_corner_height(chunk, source, x + 1, y, z + 1, kind, fallback_h),
            fluid_corner_height(chunk, source, x + 1, y, z, kind, fallback_h),
        ]
    };

    let (still_slot, flow_slot, is_lava) = match kind {
        FluidKind::Water => (6, texture_layout.water_flow_slot(), false),
        FluidKind::Lava => (LAVA_TEXTURE_SLOT, texture_layout.lava_flow_slot(), true),
    };
    let mut column_depth = |cx, cz| {
        *water_depths.entry((cx, y, cz)).or_insert_with(|| {
            (0..10)
                .take_while(|&drop| {
                    source
                        .block_at(chunk, cx, y - drop, cz)
                        .is_some_and(Block::is_water)
                })
                .count() as u8
        })
    };

    let full_top = h00 >= 0.999 && h01 >= 0.999 && h11 >= 0.999 && h10 >= 0.999;
    let top_occluded = full_top && above.is_some_and(occludes_full_cube_face);
    if !above_same && !top_occluded {
        let base = target.positions.len() as u32;
        target.positions.extend([
            [fx, fy + h00, fz],
            [fx, fy + h01, fz + 1.0],
            [fx + 1.0, fy + h11, fz + 1.0],
            [fx + 1.0, fy + h10, fz],
        ]);
        let slope_normal = Vec3::new(
            (h00 + h01 - h10 - h11) * 0.5,
            1.0,
            (h00 + h10 - h01 - h11) * 0.5,
        )
        .normalize_or_zero();
        let top_n = if slope_normal.length_squared() > 0.5 {
            slope_normal.to_array()
        } else {
            [0.0, 1.0, 0.0]
        };
        target.normals.extend([top_n; 4]);
        if is_lava {
            target.colors.extend([[1.0; 4]; 4]);
        } else {
            // Each top vertex sees the same four water columns from either side
            // of a block or chunk boundary. Alpha carries optical depth, not opacity.
            for (cx, cz) in [(x, z), (x, z + 1), (x + 1, z + 1), (x + 1, z)] {
                let columns = [
                    column_depth(cx - 1, cz - 1),
                    column_depth(cx, cz - 1),
                    column_depth(cx - 1, cz),
                    column_depth(cx, cz),
                ];
                let sum: u8 = columns.iter().sum();
                let count = columns.iter().filter(|&&depth| depth > 0).count();
                let depth = f32::from(sum) / count.max(1) as f32;
                target.colors.push([1.0, 1.0, 1.0, depth * 0.1]);
            }
        }

        let flow = fluid_flow_vector(chunk, source, x, y, z, block, kind);
        if flow.length_squared() > 1e-5 {
            target
                .uvs
                .extend(fluid_flowing_top_uv_quad(flow_slot, flow.normalize()));
        } else {
            target.uvs.extend(fluid_still_uv_quad(still_slot));
        }

        if is_lava {
            target.light_uvs.extend([[1.0, 1.0]; 4]);
        } else {
            target.light_uvs.extend([
                fluid_corner_light(chunk, source, x, y, z),
                fluid_corner_light(chunk, source, x, y, z + 1),
                fluid_corner_light(chunk, source, x + 1, y, z + 1),
                fluid_corner_light(chunk, source, x + 1, y, z),
            ]);
        }

        if (h00 - h11).abs() > (h01 - h10).abs() + 1e-5 {
            target
                .indices
                .extend([base + 1, base + 2, base + 3, base + 1, base + 3, base]);
        } else {
            target
                .indices
                .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }

    let below = source.block_at(chunk, x, y - 1, z);
    if !below.is_some_and(|b| b.fluid_kind() == Some(kind) || occludes_full_cube_face(b)) {
        let base = target.positions.len() as u32;
        let y_bot = if below.is_some_and(|b| b != Block::AIR && !b.is_fluid()) {
            fy + 0.001
        } else {
            fy
        };
        target
            .positions
            .extend(box_quad(fx, y_bot, fz, fx + 1.0, fy + 1.0, fz + 1.0, 3));
        target.normals.extend([face_normals[3]; 4]);
        if is_lava {
            target.colors.extend([[1.0, 1.0, 1.0, 1.0]; 4]);
            target.light_uvs.extend([[1.0, 1.0]; 4]);
        } else {
            let mut color = face_color(3, 3);
            color[3] = f32::from(column_depth(x, z)) * 0.1;
            target.colors.extend([color; 4]);
            let (sky, blk) = source.light_at(chunk, x, y - 1, z);
            target
                .light_uvs
                .extend([[sky as f32 / 15.0, blk as f32 / 15.0]; 4]);
        }
        target.uvs.extend(fluid_still_uv_quad(still_slot));
        target
            .indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    let side_specs: [(usize, i32, i32, [[f32; 3]; 4], f32, f32); 4] = [
        (
            0,
            1,
            0,
            [
                [fx + 1.0, fy, fz],
                [fx + 1.0, fy + h10, fz],
                [fx + 1.0, fy + h11, fz + 1.0],
                [fx + 1.0, fy, fz + 1.0],
            ],
            h10,
            h11,
        ),
        (
            1,
            -1,
            0,
            [
                [fx, fy, fz + 1.0],
                [fx, fy + h01, fz + 1.0],
                [fx, fy + h00, fz],
                [fx, fy, fz],
            ],
            h01,
            h00,
        ),
        (
            4,
            0,
            1,
            [
                [fx + 1.0, fy, fz + 1.0],
                [fx + 1.0, fy + h11, fz + 1.0],
                [fx, fy + h01, fz + 1.0],
                [fx, fy, fz + 1.0],
            ],
            h11,
            h01,
        ),
        (
            5,
            0,
            -1,
            [
                [fx, fy, fz],
                [fx, fy + h00, fz],
                [fx + 1.0, fy + h10, fz],
                [fx + 1.0, fy, fz],
            ],
            h00,
            h10,
        ),
    ];

    for (face, dx, dz, positions, h_left, h_right) in side_specs {
        let neighbour = source.block_at(chunk, x + dx, y, z + dz);
        if neighbour.is_some_and(|b| b.fluid_kind() == Some(kind) || occludes_full_cube_face(b)) {
            continue;
        }
        let base = target.positions.len() as u32;
        target.positions.extend(positions);
        target.normals.extend([face_normals[face]; 4]);
        if is_lava {
            target.colors.extend([[1.0, 1.0, 1.0, 1.0]; 4]);
            target.light_uvs.extend([[1.0, 1.0]; 4]);
        } else {
            let mut color = face_color(face, 3);
            color[3] = f32::from(column_depth(x, z)) * 0.1;
            target.colors.extend([color; 4]);
            let (sky, blk) = source.light_at(chunk, x + dx, y, z + dz);
            target
                .light_uvs
                .extend([[sky as f32 / 15.0, blk as f32 / 15.0]; 4]);
        }
        target
            .uvs
            .extend(fluid_side_uv_quad(flow_slot, h_left, h_right));
        target
            .indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

fn uv_quad(slot: usize, _tile_size: u32) -> [[f32; 2]; 4] {
    // UVs >= 10 encode atlas tile coordinates in their integer part and the
    // per-vertex in-tile UV in their fractional part. The shader can then animate
    // any face, including plants and custom non-cube meshes, without CPU re-meshing.
    let col = (slot % ATLAS_COLS as usize) as f32 + 10.0;
    let row = (slot / ATLAS_COLS as usize) as f32 + 10.0;
    [
        [col, row + 1.0],
        [col, row],
        [col + 1.0, row],
        [col + 1.0, row + 1.0],
    ]
}

fn greedy_uv_quad(slot: usize) -> [[f32; 2]; 4] {
    let col = (slot % ATLAS_COLS as usize) as f32 + 10.0;
    let row = (slot / ATLAS_COLS as usize) as f32 + 10.0;
    [[col, row]; 4]
}

fn torch_uv_quad(slot: usize, face: usize, _tile_size: u32) -> [[f32; 2]; 4] {
    let col = (slot % ATLAS_COLS as usize) as f32 + 10.0;
    let row = (slot / ATLAS_COLS as usize) as f32 + 10.0;
    let u0 = 7.0 / 16.0;
    let u1 = 9.0 / 16.0;
    let (v0, v1) = if face == 2 {
        (6.0 / 16.0, 8.0 / 16.0)
    } else {
        (6.0 / 16.0, 1.0)
    };
    [
        [col + u0, row + v1],
        [col + u0, row + v0],
        [col + u1, row + v0],
        [col + u1, row + v1],
    ]
}

fn box_quad(x0: f32, y0: f32, z0: f32, x1: f32, y1: f32, z1: f32, face: usize) -> [[f32; 3]; 4] {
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
    fn generated_block_textures_use_unique_slots_inside_the_expanded_atlas() {
        let first = Block::from_item_id("acacia_button").unwrap();
        let last = Block::from_item_id("zombie_head").unwrap();
        let layout = BlockTextureLayout::default();
        let first_slot = texture_slot(first, 0, &layout);
        let last_slot = texture_slot(last, 0, &layout);
        assert_eq!(first_slot, LEGACY_TEXTURE_COUNT);
        assert_eq!(last_slot, LEGACY_TEXTURE_COUNT + GENERATED_BLOCKS.len() - 1);
        assert!(last_slot < (ATLAS_COLS * ATLAS_COLS) as usize);
        assert_ne!(first_slot, last_slot);
    }

    #[test]
    fn emissive_glowstone_mesh_uses_its_atlas_tile() {
        let block = Block::from_item_id("glowstone").unwrap();
        let layout = BlockTextureLayout::default();
        let slot = texture_slot(block, 0, &layout);
        let mesh = build_emissive_block_mesh(block, 1.002, &layout);
        let VertexAttributeValues::Float32x2(uvs) =
            mesh.attribute(Mesh::ATTRIBUTE_UV_0).expect("mesh has UVs")
        else {
            panic!("emissive mesh UVs must be float2");
        };
        let span = 1.0 / ATLAS_COLS as f32;
        let min_u = (slot % ATLAS_COLS as usize) as f32 * span;
        let min_v = (slot / ATLAS_COLS as usize) as f32 * span;
        assert!(uvs
            .iter()
            .all(|uv| (min_u..min_u + span).contains(&uv[0])
                && (min_v..min_v + span).contains(&uv[1])));
    }

    #[test]
    fn lava_mesh_is_visible_without_becoming_collidable_or_translucent() {
        let mut chunk = ChunkData::new(0, 0);
        chunk.set(1, 1, 1, Block::LAVA);
        let world = super::super::chunk::VoxelWorld::new(0, std::collections::BTreeMap::new());
        let layout = BlockTextureLayout::default();
        let mesh = build_chunk_mesh(&chunk, &world, 64, &layout);
        assert_eq!(mesh.opaque.indices.len(), 36);
        assert!(mesh.water.indices.is_empty());
        assert_eq!(texture_slot(Block::LAVA, 0, &layout), LAVA_TEXTURE_SLOT);
        assert_eq!(
            texture_slot(Block::flowing_lava(2, false), 0, &layout),
            LAVA_TEXTURE_SLOT
        );
        assert!(!Block::LAVA.solid());
        assert!(!Block::LAVA.is_translucent());
    }

    #[test]
    fn flowing_water_uses_the_blended_mesh_and_renders_its_flow_level() {
        let mut chunk = ChunkData::new(0, 0);
        let flowing = Block::flowing_water(4, false);
        chunk.set(1, 1, 1, flowing);
        let world = super::super::chunk::VoxelWorld::new(0, std::collections::BTreeMap::new());
        let layout = BlockTextureLayout::default();
        let mesh = build_chunk_mesh(&chunk, &world, 64, &layout);

        assert!(mesh.opaque.indices.is_empty());
        assert_eq!(mesh.water.indices.len(), 36);
        assert_eq!(texture_slot(flowing, 0, &layout), 6);
        let max_y = mesh
            .water
            .positions
            .iter()
            .map(|position| position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!((max_y - (1.0 + 1.0 / 9.0)).abs() < 0.001);
    }

    #[test]
    fn water_surface_interpolates_depth_across_uneven_bed() {
        let mut chunk = ChunkData::new(0, 0);
        for y in 1..=4 {
            chunk.set(6, y, 4, Block::WATER);
        }
        chunk.set(5, 4, 4, Block::WATER);
        let world = super::super::chunk::VoxelWorld::new(0, Default::default());
        let water = build_chunk_mesh(&chunk, &world, 64, &BlockTextureLayout::default()).water;
        let depths_at = |x: f32| -> Vec<f32> {
            water.positions.iter().zip(&water.normals).zip(&water.colors)
                .filter(|((p, n), _)| p[0] == x && p[1] > 4.0 && p[2] == 4.0 && n[1] > 0.9)
                .map(|(_, color)| color[3] * 10.0)
                .collect()
        };
        assert_eq!(depths_at(5.0), [1.0]);
        assert_eq!(depths_at(6.0), [2.5, 2.5]);
        assert_eq!(depths_at(7.0), [4.0]);
    }

    #[test]
    fn water_ray_proxy_keeps_the_rendered_surface_positions() {
        use bevy::mesh::VertexAttributeValues;
        let mut chunk = ChunkData::new(-2, 3);
        chunk.set(4, 5, 6, Block::flowing_water(4, false));
        let world = super::super::chunk::VoxelWorld::new(0, Default::default());
        let water = build_chunk_mesh(&chunk, &world, 64, &BlockTextureLayout::default()).water;
        let expected = water.positions.clone();
        let proxy = water.to_solari_mesh(true);
        let Some(VertexAttributeValues::Float32x3(positions)) = proxy.attribute(Mesh::ATTRIBUTE_POSITION) else {
            panic!("water proxy must have positions");
        };
        assert_eq!(positions, &expected);
    }

    #[test]
    fn diamond_water_spread_produces_smooth_continuous_slopes_and_flow_uvs() {
        let mut world = super::super::chunk::VoxelWorld::new(0, std::collections::BTreeMap::new());
        for cz in -1..=1 {
            for cx in -1..=1 {
                let mut c = ChunkData::new(cx, cz);
                for z in 0..D as i32 {
                    for x in 0..W as i32 {
                        c.set(x as usize, 0, z as usize, Block::STONE);
                    }
                }
                world.loaded.insert((cx, cz), c);
            }
        }
        assert!(world.set_block_world(8, 1, 8, Block::WATER));
        for _ in 0..32 {
            if super::super::fluid::simulate_queued(&mut world, 256, true)
                .changed_positions
                .is_empty()
            {
                break;
            }
        }
        let center = world.loaded.get(&(0, 0)).unwrap();
        let layout = BlockTextureLayout::default();
        let m_world = build_chunk_mesh(center, &world, 64, &layout);
        let borders = ChunkBorders::from_world(&world, 0, 0);
        let m_borders = build_chunk_mesh_with_borders(center, &borders, 64, &layout, false);
        assert_eq!(m_world.water.positions, m_borders.water.positions);
        assert_eq!(m_world.water.uvs, m_borders.water.uvs);

        let h_source = fluid_corner_height(center, &world, 9, 1, 8, FluidKind::Water, 8.0 / 9.0);
        let h_mid = fluid_corner_height(center, &world, 12, 1, 8, FluidKind::Water, 4.0 / 9.0);
        let h_tip = fluid_corner_height(center, &world, 16, 1, 8, FluidKind::Water, 1.0 / 9.0);
        assert!(h_source > h_mid && h_mid > h_tip && h_tip > 0.0);
    }

    #[test]
    fn lava_does_not_cull_supporting_stone_faces_and_builds_valid_solari_mesh() {
        let mut chunk = ChunkData::new(0, 0);
        chunk.set(2, 1, 2, Block::STONE);
        chunk.set(2, 2, 2, Block::flowing_lava(2, false));
        let world = super::super::chunk::VoxelWorld::new(0, std::collections::BTreeMap::new());
        let layout = BlockTextureLayout::default();
        let mesh = build_chunk_mesh(&chunk, &world, 64, &layout);

        // Stone retains all 6 faces (24 verts) and partial lava above emits top + 4 sides (20 verts).
        assert_eq!(mesh.opaque.positions.len(), 44);
        let solari = mesh.opaque.to_solari_mesh(false);
        assert!(solari.attribute(Mesh::ATTRIBUTE_TANGENT).is_some());
    }

    #[test]
    fn simplified_mesh_keeps_solid_terrain_but_omits_small_decorations() {
        let mut chunk = ChunkData::new(0, 0);
        chunk.set(3, 1, 3, Block::STONE);
        chunk.set(4, 1, 4, Block::FLOWER_RED);
        // A light sample beside the stone affects some corners, but is not the
        // direct neighbour sample of any stone face.
        chunk.sky[ChunkData::idx(4, 2, 3)] = 15;
        chunk.block_light[ChunkData::idx(4, 2, 3)] = 10;
        let world = super::super::chunk::VoxelWorld::new(0, Default::default());
        let layout = BlockTextureLayout::default();
        let full = build_chunk_mesh(&chunk, &world, 64, &layout);
        let simplified = build_stream_chunk_mesh(&chunk, &world, 64, &layout, true);
        chunk.set(4, 1, 4, Block::AIR);
        let rock_only = build_chunk_mesh(&chunk, &world, 64, &layout);
        assert!(full.opaque.indices.len() > simplified.opaque.indices.len());
        assert_eq!(simplified.opaque.positions, rock_only.opaque.positions);
        assert_eq!(simplified.opaque.light_uvs, rock_only.opaque.light_uvs);
        assert_eq!(simplified.opaque.colors, rock_only.opaque.colors);
    }

    #[test]
    fn solari_keeps_plants_visible_but_excludes_them_from_ray_proxy() {
        let mut chunk = ChunkData::new(0, 0);
        chunk.set(3, 1, 3, Block::STONE);
        chunk.set(4, 1, 4, Block::FLOWER_RED);
        let world = super::super::chunk::VoxelWorld::new(0, Default::default());
        let built = build_chunk_mesh(&chunk, &world, 64, &BlockTextureLayout::default());
        assert!(!built.opaque.rt_hidden_quads.is_empty());
        let mut raster = built.opaque.to_solari_mesh(false);
        raster.enable_raytracing = false;
        let filtered = built.opaque.to_solari_mesh(true);
        assert!(filtered.enable_raytracing);
        assert!(filtered.count_vertices() < raster.count_vertices());
        let prepared = built.opaque.prepare_opaque_for(true, true);
        assert_eq!(prepared.primary, raster);
        assert_eq!(prepared.rt_proxy, Some(filtered));
    }

    #[test]
    fn generated_full_blocks_and_noncolliding_decorations_both_mesh() {
        let flower = Block::from_item_id("dandelion").unwrap();
        let stone = Block::from_item_id("deepslate").unwrap();
        assert!(flower.is_decoration());
        assert!(stone.solid());

        let mut chunk = ChunkData::new(0, 0);
        chunk.set(1, 1, 1, flower);
        chunk.set(3, 1, 1, stone);
        let world = super::super::chunk::VoxelWorld::new(0, std::collections::BTreeMap::new());
        let layout = BlockTextureLayout::default();
        let mesh = build_chunk_mesh(&chunk, &world, 64, &layout);
        // Two crossed, double-sided quads for the flower and six faces for the cube.
        assert_eq!(mesh.opaque.positions.len(), 40);
        assert!(!mesh.opaque.indices.is_empty());
    }

    #[test]
    fn solari_tiles_preserve_area_winding_and_atlas_bounds_on_all_faces() {
        let normals = [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ];
        for (face, normal) in normals.into_iter().enumerate() {
            let mut source = empty_built();
            source
                .positions
                .extend(box_quad(-3.0, -2.0, -4.0, 0.0, 0.0, 1.0, face));
            source.normals.extend([normal.to_array(); 4]);
            source.uvs.extend(greedy_uv_quad(14));
            source.indices.extend([0, 1, 2, 0, 2, 3]);
            let mesh = source.to_solari_mesh(false);
            let Some(VertexAttributeValues::Float32x3(p)) =
                mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                panic!()
            };
            let Some(VertexAttributeValues::Float32x2(uv)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0)
            else {
                panic!()
            };
            let Some(Indices::U32(indices)) = mesh.indices() else {
                panic!()
            };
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
                    let max = quad
                        .iter()
                        .map(|p| p[axis])
                        .fold(f32::NEG_INFINITY, f32::max);
                    let inset = (1.0 / cols) * 0.02;
                    assert!((min - (cell_idx / cols + inset)).abs() < 1e-5);
                    assert!((max - ((cell_idx + 1.0) / cols - inset)).abs() < 1e-5);
                }
            }
            assert_eq!(mesh.attributes().count(), 4);
            assert!(mesh.enable_raytracing);
        }
    }

    #[test]
    fn prepared_solari_matches_direct_conversion_including_proxy() {
        let mut chunk = ChunkData::new(0, 0);
        chunk.set(2, 1, 2, Block::STONE);
        chunk.set(3, 1, 2, Block::STONE);
        let world = super::super::chunk::VoxelWorld::new(0, Default::default());
        let built = build_chunk_mesh(&chunk, &world, 64, &BlockTextureLayout::default());
        let expected = built.opaque.to_solari_mesh(false);
        let prepared = built.opaque.prepare_opaque_for(true, true);
        assert_eq!(prepared.primary, expected);
        assert!(prepared.rt_proxy.is_none());
        let empty = empty_built().prepare_opaque_for(true, true);
        assert!(empty.rt_proxy.is_none());
        assert_eq!(empty.primary.count_vertices(), 0);
    }

    #[test]
    fn border_slices_preserve_every_voxel_and_light_value() {
        let mut chunk = ChunkData::new(-2, 3);
        for y in 0..H {
            for z in 0..D {
                for x in 0..W {
                    let i = ChunkData::idx(x, y, z);
                    chunk.blocks[i] = if (x + 3 * z + y) % 2 == 0 {
                        Block::STONE
                    } else {
                        Block::WATER
                    };
                    chunk.sky[i] = ((x + 3 * z + y) % 16) as u8;
                    chunk.block_light[i] = ((7 * x + z + y) % 16) as u8;
                }
            }
        }
        for z in 0..D {
            let border = BorderSlice::from_z(&chunk, z);
            assert_eq!(border.blocks.len(), H * W);
            for y in 0..H {
                for x in 0..W {
                    let src = ChunkData::idx(x, y, z);
                    let dst = y * W + x;
                    assert!(border.blocks[dst] == chunk.blocks[src]);
                    assert_eq!(border.sky[dst], chunk.sky[src]);
                    assert_eq!(border.block_light[dst], chunk.block_light[src]);
                }
            }
        }
        for x in 0..W {
            let border = BorderSlice::from_x(&chunk, x);
            assert_eq!(border.blocks.len(), H * D);
            for y in 0..H {
                for z in 0..D {
                    let src = ChunkData::idx(x, y, z);
                    let dst = y * D + z;
                    assert!(border.blocks[dst] == chunk.blocks[src]);
                    assert_eq!(border.sky[dst], chunk.sky[src]);
                    assert_eq!(border.block_light[dst], chunk.block_light[src]);
                }
            }
        }
    }

    #[test]
    fn empty_solari_mesh_is_valid_and_has_no_triangles() {
        let mesh = empty_built().to_solari_mesh(false);
        assert_eq!(mesh.count_vertices(), 0);
        assert!(matches!(mesh.indices(), Some(Indices::U32(i)) if i.is_empty()));
        assert_eq!(mesh.attributes().count(), 4);
    }

    #[test]
    fn raster_shares_vertices_without_changing_indexed_triangle_attributes() {
        let mut mesh = empty_built();
        for (i, uv) in [[10.0, 10.0], [10.0, 10.0], [11.0, 10.0]]
            .into_iter()
            .enumerate()
        {
            mesh.positions
                .extend(box_quad(i as f32, 0.0, 0.0, i as f32 + 1.0, 1.0, 1.0, 2));
            mesh.normals.extend([[0.0, 1.0, 0.0]; 4]);
            mesh.colors.extend([[1.0; 4]; 4]);
            mesh.uvs.extend([uv; 4]);
            mesh.light_uvs.extend([[1.0, 0.0]; 4]);
            mesh.indices
                .extend([0, 1, 2, 0, 2, 3].map(|v| v + 4 * i as u32));
        }
        let corners = |mesh: &BuiltMesh| {
            mesh.indices
                .iter()
                .map(|&index| {
                    let i = index as usize;
                    (
                        mesh.positions[i],
                        mesh.normals[i],
                        mesh.colors[i],
                        mesh.uvs[i],
                        mesh.light_uvs[i],
                    )
                })
                .collect::<Vec<_>>()
        };
        let before = corners(&mesh);
        mesh.share_raster_vertices();
        assert_eq!(mesh.positions.len(), 10);
        assert_eq!(corners(&mesh), before);
    }

    #[test]
    fn greedy_face_accepts_linear_light_gradient_but_rejects_material_seams() {
        let start = MaskCell {
            slot: 1,
            is_translucent: false,
            is_glass: false,
            is_leaves: false,
            is_ice: false,
            rt_hidden: false,
            touches_water: false,
            water_depth: 0,
            ao: [3; 4],
            sky_corners: [50, 50, 51, 51],
            block_corners: [8, 8, 10, 10],
        };
        let neighbour = MaskCell {
            sky_corners: [51, 51, 52, 52],
            block_corners: [10, 10, 12, 12],
            ..start
        };
        assert_ne!(start.block_corners, neighbour.block_corners);
        assert!(start.can_extend(neighbour, MASK_CORNERS[2], 1, 0));
        assert!(!start.can_extend(
            MaskCell {
                slot: 2,
                ..neighbour
            },
            MASK_CORNERS[2],
            1,
            0
        ));
        assert!(!start.can_extend(
            MaskCell {
                ao: [0, 3, 3, 3],
                ..neighbour
            },
            MASK_CORNERS[2],
            1,
            0,
        ));
    }

    #[test]
    fn bottom_faces_are_not_hidden_by_an_implicit_stone_floor() {
        let mut world = super::super::chunk::VoxelWorld::new(0, Default::default());
        let mut chunk = ChunkData::new(0, 0);
        chunk.set(8, 0, 8, Block::STONE);
        world.loaded.insert((0, 0), chunk);
        let chunk = world.loaded.get(&(0, 0)).unwrap();
        let layout = BlockTextureLayout::default();
        let mesh = build_chunk_mesh(chunk, &world, 64, &layout);
        let borders = ChunkBorders::from_world(&world, 0, 0);
        let worker_mesh = build_chunk_mesh_with_borders(chunk, &borders, 64, &layout, false);
        assert_eq!(mesh.opaque.indices.len(), 36);
        assert_eq!(mesh.opaque.positions, worker_mesh.opaque.positions);
        assert!(!solid_for_ao(chunk, &world, 8, -1, 8));
        assert!(!solid_for_ao(chunk, &borders, 8, -1, 8));
    }

    #[test]
    fn borders_mesh_matches_world_mesh() {
        let mut world =
            super::super::chunk::VoxelWorld::new(0xC0FFEE, std::collections::BTreeMap::new());
        for cz in -1..=1 {
            for cx in -1..=1 {
                let c = world.generate_chunk(cx, cz);
                world.loaded.insert((cx, cz), c);
            }
        }
        crate::lighting::propagate_world(&mut world.loaded);
        let center = world.loaded.get(&(0, 0)).unwrap();
        let layout = BlockTextureLayout::default();
        let m_world = build_chunk_mesh(center, &world, 64, &layout);
        let borders = ChunkBorders::from_world(&world, 0, 0);
        let m_borders = build_chunk_mesh_with_borders(center, &borders, 64, &layout, false);
        assert_eq!(m_world.opaque.positions, m_borders.opaque.positions);
        assert_eq!(m_world.opaque.light_uvs, m_borders.opaque.light_uvs);
        assert_eq!(m_world.water.positions, m_borders.water.positions);
    }
}
