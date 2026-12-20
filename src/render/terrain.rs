use sola_raylib::ffi;
use sola_raylib::prelude::*;

use crate::config::TILE_SIZE;
use crate::render::fog::FogGpu;
use crate::sim::fog::FogGrid;
use crate::sim::map::{terrain::TerrainKind, Map, TileCoord};

const CHUNK_TILES: i32 = 16; // 16*16*4 = 1024 vertices per chunk, far below the u16 limit
const _: () = assert!((CHUNK_TILES * CHUNK_TILES * 4) as usize <= u16::MAX as usize);

/// Plain CPU-side mesh data. No raylib calls, so it can be tested headless.
pub struct ChunkGeometry {
    pub vertices: Vec<Vector3>,
    pub normals: Vec<Vector3>,
    pub texcoords: Vec<Vector2>,
    pub colors: Vec<Color>,
    pub indices: Vec<u16>,
}

/// Directional sun vector (upper-northwest) normalized once for terrain shading.
fn sun_dir() -> (f32, f32, f32) {
    let (x, y, z) = (-0.55_f32, 0.72_f32, -0.42_f32);
    let len = (x * x + y * y + z * z).sqrt();
    (x / len, y / len, z / len)
}

fn shade_color(base: Color, factor: f32) -> Color {
    let scale = |c: u8| -> u8 { (c as f32 * factor).round().clamp(0.0, 255.0) as u8 };
    Color::new(scale(base.r), scale(base.g), scale(base.b), base.a)
}

/// Geometry for one chunk of tiles using per-corner terrain elevation and baked directional shading.
/// Winding is counter-clockwise seen from above, so every face points up (+Y).
pub fn build_chunk(map: &Map, chunk_x: i32, chunk_z: i32) -> ChunkGeometry {
    let mut g = ChunkGeometry {
        vertices: vec![],
        normals: vec![],
        texcoords: vec![],
        colors: vec![],
        indices: vec![],
    };

    let x0 = chunk_x * CHUNK_TILES;
    let z0 = chunk_z * CHUNK_TILES;
    let h = TILE_SIZE / 2.0;
    let (sun_x, sun_y, sun_z) = sun_dir();
    let min_h = map.min_height();
    let height_span = map.max_height() - min_h;
    let inv_w = 1.0 / map.width().max(1) as f32;
    let inv_d = 1.0 / map.depth().max(1) as f32;

    for tz in z0..(z0 + CHUNK_TILES).min(map.depth() as i32) {
        for tx in x0..(x0 + CHUNK_TILES).min(map.width() as i32) {
            let t = TileCoord { x: tx, z: tz };
            let Some(kind) = map.kind_at(t) else { continue };
            let c = map.tile_center(t);

            let h00 = map.corner_height(tx, tz);
            let h01 = map.corner_height(tx, tz + 1);
            let h11 = map.corner_height(tx + 1, tz + 1);
            let h10 = map.corner_height(tx + 1, tz);

            // Tile surface normal from corner height differences
            let nx_raw = ((h00 + h01) - (h10 + h11)) * 0.5 / TILE_SIZE;
            let nz_raw = ((h00 + h10) - (h01 + h11)) * 0.5 / TILE_SIZE;
            let nlen = (nx_raw * nx_raw + 1.0 + nz_raw * nz_raw).sqrt();
            let normal = Vector3::new(nx_raw / nlen, 1.0 / nlen, nz_raw / nlen);

            // Directional sun lighting calibrated so flat ground stays at ~1.0 brightness,
            // plus subtle elevation lift so high plateaus pop visually above valleys.
            let ndotl = (normal.x * sun_x + normal.y * sun_y + normal.z * sun_z).clamp(0.0, 1.0);
            let diffuse = 0.42 + 0.58 * (ndotl / sun_y);
            let elev_boost = if height_span > 0.1 {
                let avg_h = 0.25 * (h00 + h01 + h11 + h10);
                let frac = ((avg_h - min_h) / height_span).clamp(0.0, 1.0);
                0.94 + 0.14 * frac
            } else {
                1.0
            };
            let color = shade_color(tile_color(kind, t), diffuse * elev_boost);

            let u0 = tx as f32 * inv_w;
            let u1 = (tx + 1) as f32 * inv_w;
            let v0 = tz as f32 * inv_d;
            let v1 = (tz + 1) as f32 * inv_d;

            let base = g.vertices.len() as u16;
            g.vertices.extend([
                Vector3::new(c.x - h, h00, c.z - h),
                Vector3::new(c.x - h, h01, c.z + h),
                Vector3::new(c.x + h, h11, c.z + h),
                Vector3::new(c.x + h, h10, c.z - h),
            ]);
            g.normals.extend([normal; 4]);
            g.texcoords.extend([
                Vector2::new(u0, v0),
                Vector2::new(u0, v1),
                Vector2::new(u1, v1),
                Vector2::new(u1, v0),
            ]);
            g.colors.extend([color; 4]);
            g.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }
    g
}

pub struct TerrainRenderer {
    chunks: Vec<Model>,
    default_shader: Option<ffi::Shader>,
    default_texture: Option<ffi::Texture2D>,
    fog: FogGpu,
}

impl TerrainRenderer {
    pub fn new(
        rl: &mut RaylibHandle,
        thread: &RaylibThread,
        map: &Map,
        initial_fog: &FogGrid,
    ) -> Self {
        let fog = FogGpu::new(rl, thread, initial_fog);
        let chunks_x = (map.width() as i32 + CHUNK_TILES - 1) / CHUNK_TILES;
        let chunks_z = (map.depth() as i32 + CHUNK_TILES - 1) / CHUNK_TILES;

        let mut chunks = Vec::new();
        let mut default_shader = None;
        let mut default_texture = None;

        for cz in 0..chunks_z {
            for cx in 0..chunks_x {
                let g = build_chunk(map, cx, cz);
                if !g.vertices.is_empty() {
                    let mut model = upload(rl, thread, &g);
                    if let Some(mat) = model.materials_mut().first_mut() {
                        if default_shader.is_none() {
                            let raw_mat = mat.as_mut();
                            default_shader = Some(raw_mat.shader);
                            default_texture = Some(unsafe {
                                (*raw_mat.maps.add(MaterialMapIndex::MATERIAL_MAP_ALBEDO as usize))
                                    .texture
                            });
                        }
                        mat.set_material_texture(
                            MaterialMapIndex::MATERIAL_MAP_ALBEDO,
                            fog.texture(),
                        );
                        if let Some(shader) = fog.shader() {
                            mat.as_mut().shader = *shader.as_ref();
                        }
                    }
                    chunks.push(model);
                }
            }
        }
        Self { chunks, default_shader, default_texture, fog }
    }

    pub fn update_fog(&mut self, fog_grid: &FogGrid, dt: f32) {
        self.fog.sync(fog_grid, dt);
    }

    pub fn draw(&self, d3: &mut impl RaylibDraw3D) {
        for model in &self.chunks {
            d3.draw_model(model, Vector3::zero(), 1.0, Color::WHITE);
        }
    }
}

impl Drop for TerrainRenderer {
    fn drop(&mut self) {
        // Restore default shader and texture before chunk `Model`s drop so Raylib's
        // `UnloadModel` never double-unloads the shared FogGpu texture or shader.
        for model in &mut self.chunks {
            if let Some(mat) = model.materials_mut().first_mut() {
                if let Some(tex) = self.default_texture {
                    unsafe {
                        ffi::SetMaterialTexture(
                            mat.as_mut(),
                            MaterialMapIndex::MATERIAL_MAP_ALBEDO as i32,
                            tex,
                        );
                    }
                }
                if let Some(shader) = self.default_shader {
                    mat.as_mut().shader = shader;
                }
            }
        }
    }
}

/// The only function that touches the mesh API. If Sola-Raylib differs, only this changes.
fn upload(rl: &mut RaylibHandle, thread: &RaylibThread, g: &ChunkGeometry) -> Model {
    let mut vertices = Vec::with_capacity(g.vertices.len() * 3);
    let mut normals = Vec::with_capacity(g.normals.len() * 3);
    let mut texcoords = Vec::with_capacity(g.texcoords.len() * 2);
    let mut colors = Vec::with_capacity(g.colors.len() * 4);
    for (((v, n), uv), c) in g
        .vertices
        .iter()
        .zip(g.normals.iter())
        .zip(g.texcoords.iter())
        .zip(g.colors.iter())
    {
        vertices.extend([v.x, v.y, v.z]);
        normals.extend([n.x, n.y, n.z]);
        texcoords.extend([uv.x, uv.y]);
        colors.extend([c.r, c.g, c.b, c.a]);
    }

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
        let map = test_map();
        let g = build_chunk(&map, 0, 0);
        assert_eq!(g.vertices.len(), 16 * 16 * 4);
        assert_eq!(g.normals.len(), g.vertices.len());
        assert_eq!(g.texcoords.len(), g.vertices.len());
        assert_eq!(g.colors.len(), g.vertices.len());
        assert_eq!(g.indices.len(), 16 * 16 * 6);
        // Chunk (0, 0) covers the northwest quarter of the 32x32 map: UVs in [0.0, 0.5]
        for uv in &g.texcoords {
            assert!(uv.x >= 0.0 && uv.x <= 0.5 + 1e-6);
            assert!(uv.y >= 0.0 && uv.y <= 0.5 + 1e-6);
        }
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

    #[test]
    fn rtsmap_chunks_produce_elevated_plateau_and_directional_slope_shading() {
        let map = Map::from_rtsm(include_bytes!("../../assets/test_map.rtsmap"))
            .expect("bundled map should load");
        // Chunk (1, 2) covers tiles x=16..32, z=32..48, spanning the west cliff wall and plateau top
        let g = build_chunk(&map, 1, 2);
        let min_y = g.vertices.iter().map(|v| v.y).fold(f32::INFINITY, f32::min);
        let max_y = g.vertices.iter().map(|v| v.y).fold(f32::NEG_INFINITY, f32::max);
        assert!(max_y - min_y > 4.0, "chunk should span from plain ({min_y}) up onto plateau ({max_y})");

        // Chunk (2, 2) covers tiles x=32..48, z=32..48 (east cliff wall facing away from NW sun)
        let east_chunk = build_chunk(&map, 2, 2);
        let brightest_west = g
            .colors
            .iter()
            .map(|c| c.r as u32 + c.g as u32 + c.b as u32)
            .max()
            .unwrap();
        let darkest_east = east_chunk
            .colors
            .iter()
            .map(|c| c.r as u32 + c.g as u32 + c.b as u32)
            .min()
            .unwrap();
        assert!(
            brightest_west > darkest_east + 80,
            "sunlit west slope ({brightest_west}) should be clearly brighter than shaded east slope ({darkest_east})"
        );
    }
}
