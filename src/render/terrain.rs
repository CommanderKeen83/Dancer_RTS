use sola_raylib::prelude::*;

use crate::config::TILE_SIZE;
use crate::sim::map::{terrain::TerrainKind, Map, TileCoord};

const CHUNK_TILES: i32 = 16; // 16*16*4 = 1024 vertices per chunk, far below the u16 limit
const _: () = assert!((CHUNK_TILES * CHUNK_TILES * 4) as usize <= u16::MAX as usize);

/// Plain CPU-side mesh data. No raylib calls, so it can be tested headless.
pub struct ChunkGeometry {
    pub vertices: Vec<Vector3>,
    pub colors: Vec<Color>,
    pub indices: Vec<u16>,
}

/// Geometry for one chunk of tiles. Each tile is a flat quad at y = 0.
/// Winding is counter-clockwise seen from above, so the face points up (+Y).
pub fn build_chunk(map: &Map, chunk_x: i32, chunk_z: i32) -> ChunkGeometry {
    let mut g = ChunkGeometry { vertices: vec![], colors: vec![], indices: vec![] };

    let x0 = chunk_x * CHUNK_TILES;
    let z0 = chunk_z * CHUNK_TILES;
    let h = TILE_SIZE / 2.0;

    for tz in z0..(z0 + CHUNK_TILES).min(map.depth() as i32) {
        for tx in x0..(x0 + CHUNK_TILES).min(map.width() as i32) {
            let t = TileCoord { x: tx, z: tz };
            let Some(kind) = map.kind_at(t) else { continue };
            let c = map.tile_center(t);
            let color = tile_color(kind, t);

            let base = g.vertices.len() as u16;
            g.vertices.extend([
                Vector3::new(c.x - h, 0.0, c.z - h),
                Vector3::new(c.x - h, 0.0, c.z + h),
                Vector3::new(c.x + h, 0.0, c.z + h),
                Vector3::new(c.x + h, 0.0, c.z - h),
            ]);
            g.colors.extend([color; 4]);
            g.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }
    g
}

pub struct TerrainRenderer {
    chunks: Vec<Model>,
}

impl TerrainRenderer {
    pub fn new(rl: &mut RaylibHandle, thread: &RaylibThread, map: &Map) -> Self {
        let chunks_x = (map.width() as i32 + CHUNK_TILES - 1) / CHUNK_TILES;
        let chunks_z = (map.depth() as i32 + CHUNK_TILES - 1) / CHUNK_TILES;

        let mut chunks = Vec::new();
        for cz in 0..chunks_z {
            for cx in 0..chunks_x {
                let g = build_chunk(map, cx, cz);
                if !g.vertices.is_empty() {
                    chunks.push(upload(rl, thread, &g));
                }
            }
        }
        Self { chunks }
    }

    pub fn draw(&self, d3: &mut impl RaylibDraw3D) {
        for model in &self.chunks {
            d3.draw_model(model, Vector3::zero(), 1.0, Color::WHITE);
        }
    }
}

/// The only function that touches the mesh API. If Sola-Raylib differs, only this changes.
fn upload(rl: &mut RaylibHandle, thread: &RaylibThread, g: &ChunkGeometry) -> Model {
    use sola_raylib::ffi;

    let mut vertices = Vec::with_capacity(g.vertices.len() * 3);
    let mut normals = Vec::with_capacity(g.vertices.len() * 3);
    let mut colors = Vec::with_capacity(g.colors.len() * 4);
    for (v, c) in g.vertices.iter().zip(g.colors.iter()) {
        vertices.extend([v.x, v.y, v.z]);
        normals.extend([0.0f32, 1.0, 0.0]);
        colors.extend([c.r, c.g, c.b, c.a]);
    }
    let texcoords = vec![0.0f32; g.vertices.len() * 2];

    unsafe {
        let mut raw: ffi::Mesh = std::mem::zeroed();
        raw.vertexCount = g.vertices.len() as i32;
        raw.triangleCount = (g.indices.len() / 3) as i32;
        raw.vertices = mem_alloc_copy(&vertices);
        raw.normals = mem_alloc_copy(&normals);
        raw.texcoords = mem_alloc_copy(&texcoords);
        raw.colors = mem_alloc_copy(&colors);
        raw.indices = mem_alloc_copy(&g.indices);

        // Uploads vertex buffers to the GPU (static draw)
        ffi::UploadMesh(&mut raw, false);

        // `Model` takes ownership of the GPU buffers and MemAlloc'd CPU arrays
        let weak = WeakMesh::from_raw(raw);
        rl.load_model_from_mesh(thread, weak)
            .expect("failed to create terrain chunk model")
    }
}

/// Copies a slice into raylib-owned memory (`MemAlloc`) so `UnloadModel` can `MemFree` it safely.
unsafe fn mem_alloc_copy<T: Copy>(src: &[T]) -> *mut T {
    let bytes = std::mem::size_of_val(src) as u32;
    let ptr = unsafe { sola_raylib::ffi::MemAlloc(bytes) } as *mut T;
    assert!(!ptr.is_null(), "raylib MemAlloc failed");
    unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), ptr, src.len()) };
    ptr
}

fn tile_color(kind: TerrainKind, tile: TileCoord) -> Color {
    let even = (tile.x + tile.z).rem_euclid(2) == 0;
    match kind {
        TerrainKind::Grass => {
            if even {
                Color::new(72, 128, 64, 255)
            } else {
                Color::new(66, 120, 58, 255)
            }
        }
        TerrainKind::Sand => {
            if even {
                Color::new(194, 178, 128, 255)
            } else {
                Color::new(186, 170, 120, 255)
            }
        }
        TerrainKind::Water => {
            if even {
                Color::new(42, 92, 148, 255)
            } else {
                Color::new(38, 86, 140, 255)
            }
        }
        TerrainKind::Rock => {
            if even {
                Color::new(108, 108, 114, 255)
            } else {
                Color::new(98, 98, 104, 255)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::map::generate::test_map;

    #[test]
    fn full_chunk_has_four_vertices_and_six_indices_per_tile() {
        let g = build_chunk(&test_map(), 0, 0);
        assert_eq!(g.vertices.len(), 16 * 16 * 4);
        assert_eq!(g.colors.len(), g.vertices.len());
        assert_eq!(g.indices.len(), 16 * 16 * 6);
    }

    #[test]
    fn every_triangle_faces_up() {
        let g = build_chunk(&test_map(), 1, 1);
        for tri in g.indices.chunks(3) {
            let (a, b, c) = (
                g.vertices[tri[0] as usize],
                g.vertices[tri[1] as usize],
                g.vertices[tri[2] as usize],
            );
            let (e1, e2) = ((b.x - a.x, b.z - a.z), (c.x - a.x, c.z - a.z));
            // y component of cross(e1, e2) for triangles lying in the XZ plane
            let ny = e1.1 * e2.0 - e1.0 * e2.1;
            assert!(ny > 0.0, "triangle winds downward and would be culled");
        }
    }

    #[test]
    fn chunks_cover_the_whole_map_exactly_once() {
        let map = test_map();
        let total: usize = (0..2)
            .flat_map(|cz| (0..2).map(move |cx| (cx, cz)))
            .map(|(cx, cz)| build_chunk(&map, cx, cz).vertices.len())
            .sum();
        assert_eq!(total, 32 * 32 * 4);
    }
}
