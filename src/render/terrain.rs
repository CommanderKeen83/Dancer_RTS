use sola_raylib::prelude::*;

use crate::config::TILE_SIZE;
use crate::sim::map::{terrain::TerrainKind, Map, TileCoord};

pub struct TerrainRenderer {
    tiles: Vec<(Vector3, Color)>,
}

impl TerrainRenderer {
    pub fn new(map: &Map) -> Self {
        let mut tiles = Vec::with_capacity((map.width() * map.depth()) as usize);
        for z in 0..map.depth() as i32 {
            for x in 0..map.width() as i32 {
                let coord = TileCoord { x, z };
                let center = map.tile_center(coord);
                let Some(kind) = map.kind_at(coord) else {
                    continue;
                };
                tiles.push((Vector3::new(center.x, 0.0, center.z), color_of(kind, coord)));
            }
        }
        Self { tiles }
    }

    pub fn draw(&self, d3: &mut impl RaylibDraw3D) {
        let size = Vector2::new(TILE_SIZE, TILE_SIZE);
        for &(center, color) in &self.tiles {
            d3.draw_plane(center, size, color);
        }
    }
}

fn color_of(kind: TerrainKind, tile: TileCoord) -> Color {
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
