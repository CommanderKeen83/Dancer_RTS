pub mod generate;
pub mod terrain;

use crate::config::TILE_SIZE;

use super::components::Position;
use terrain::TerrainKind;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TileCoord {
    pub x: i32,
    pub z: i32,
}

pub struct Map {
    width: u32,             // tiles along X
    depth: u32,             // tiles along Z
    tiles: Vec<TerrainKind>, // row-major: z * width + x
}

impl Map {
    pub fn from_tiles(width: u32, depth: u32, tiles: Vec<TerrainKind>) -> Self {
        assert_eq!(
            tiles.len(),
            (width * depth) as usize,
            "tile count must match width * depth"
        );
        Self { width, depth, tiles }
    }

    pub fn width(&self) -> u32 { self.width }
    pub fn depth(&self) -> u32 { self.depth }

    pub fn world_width(&self) -> f32 { self.width as f32 * TILE_SIZE }
    pub fn world_depth(&self) -> f32 { self.depth as f32 * TILE_SIZE }

    /// World is centered on the origin.
    pub fn min_x(&self) -> f32 { -self.world_width() / 2.0 }
    pub fn max_x(&self) -> f32 { self.world_width() / 2.0 }
    pub fn min_z(&self) -> f32 { -self.world_depth() / 2.0 }
    pub fn max_z(&self) -> f32 { self.world_depth() / 2.0 }

    /// Nearest legal position. `margin` keeps a unit's body inside the edge.
    pub fn clamp(&self, p: Position, margin: f32) -> Position {
        Position {
            x: p.x.clamp(self.min_x() + margin, self.max_x() - margin),
            z: p.z.clamp(self.min_z() + margin, self.max_z() - margin),
        }
    }

    /// World position -> tile coordinate. None if outside the map.
    pub fn world_to_tile(&self, p: Position) -> Option<TileCoord> {
        let fx = ((p.x - self.min_x()) / TILE_SIZE).floor();
        let fz = ((p.z - self.min_z()) / TILE_SIZE).floor();
        if !(fx >= 0.0 && fx < self.width as f32 && fz >= 0.0 && fz < self.depth as f32) {
            return None;
        }
        Some(TileCoord { x: fx as i32, z: fz as i32 })
    }

    /// World position of a tile's center.
    pub fn tile_center(&self, t: TileCoord) -> Position {
        Position {
            x: self.min_x() + (t.x as f32 + 0.5) * TILE_SIZE,
            z: self.min_z() + (t.z as f32 + 0.5) * TILE_SIZE,
        }
    }

    /// Terrain kind at a tile coordinate. None if out of bounds.
    pub fn kind_at(&self, t: TileCoord) -> Option<TerrainKind> {
        if t.x < 0 || t.z < 0 || t.x >= self.width as i32 || t.z >= self.depth as i32 {
            return None;
        }
        let idx = t.z as usize * self.width as usize + t.x as usize;
        Some(self.tiles[idx])
    }

    /// True if `p` is inside the map and on a passable tile.
    pub fn is_passable(&self, p: Position) -> bool {
        self.world_to_tile(p)
            .and_then(|t| self.kind_at(t))
            .is_some_and(TerrainKind::passable)
    }

    /// Moves from `from` toward `to`, sliding along blocked axes.
    /// Returns `from` unchanged if both axes are blocked.
    pub fn slide(&self, from: Position, to: Position) -> Position {
        if self.is_passable(to) {
            to
        } else if self.is_passable(Position { x: to.x, z: from.z }) {
            Position { x: to.x, z: from.z }
        } else if self.is_passable(Position { x: from.x, z: to.z }) {
            Position { x: from.x, z: to.z }
        } else {
            from
        }
    }

    /// Nearest passable position. Returns `p` unchanged if already passable;
    /// otherwise searches outward in square rings and returns the closest passable tile center.
    pub fn nearest_passable(&self, p: Position) -> Option<Position> {
        if self.is_passable(p) {
            return Some(p);
        }
        if self.width == 0 || self.depth == 0 {
            return None;
        }

        let ox = (((p.x - self.min_x()) / TILE_SIZE).floor() as i32)
            .clamp(0, self.width as i32 - 1);
        let oz = (((p.z - self.min_z()) / TILE_SIZE).floor() as i32)
            .clamp(0, self.depth as i32 - 1);
        let max_r = self.width.max(self.depth) as i32;

        for r in 0..=max_r {
            let mut best: Option<(Position, f32)> = None;

            for dz in -r..=r {
                for dx in -r..=r {
                    // Only inspect the perimeter of the current square ring
                    if dx.abs() < r && dz.abs() < r {
                        continue;
                    }
                    let t = TileCoord { x: ox + dx, z: oz + dz };
                    if !self.kind_at(t).is_some_and(TerrainKind::passable) {
                        continue;
                    }
                    let center = self.tile_center(t);
                    let ddx = center.x - p.x;
                    let ddz = center.z - p.z;
                    let dist_sq = ddx * ddx + ddz * ddz;

                    if best.is_none_or(|(_, best_d)| dist_sq < best_d) {
                        best = Some((center, dist_sq));
                    }
                }
            }

            if let Some((pos, _)) = best {
                return Some(pos);
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_tile_roundtrip_within_half_tile() {
        let map = Map::from_tiles(32, 32, vec![TerrainKind::Grass; 32 * 32]);
        let half = TILE_SIZE * 0.5;
        let eps = 1e-4;

        let samples = [
            Position { x: 0.0, z: 0.0 },
            Position { x: -0.25, z: -0.75 },
            Position { x: -10.3, z: 7.8 },
            // Four corners (far edges inset by epsilon since max_x/max_z are exclusive)
            Position { x: map.min_x(), z: map.min_z() },
            Position { x: map.max_x() - eps, z: map.min_z() },
            Position { x: map.min_x(), z: map.max_z() - eps },
            Position { x: map.max_x() - eps, z: map.max_z() - eps },
        ];

        for p in samples {
            let tile = map.world_to_tile(p).expect("sample should be inside map");
            let center = map.tile_center(tile);
            assert!(
                (center.x - p.x).abs() <= half + 1e-5,
                "x out of range for ({}, {}): center {}",
                p.x,
                p.z,
                center.x
            );
            assert!(
                (center.z - p.z).abs() <= half + 1e-5,
                "z out of range for ({}, {}): center {}",
                p.x,
                p.z,
                center.z
            );
        }

        // Just outside the map and on the far edge
        assert_eq!(map.world_to_tile(Position { x: map.min_x() - eps, z: 0.0 }), None);
        assert_eq!(map.world_to_tile(Position { x: map.max_x(), z: 0.0 }), None);
        assert_eq!(map.world_to_tile(Position { x: 0.0, z: map.min_z() - eps }), None);
        assert_eq!(map.world_to_tile(Position { x: 0.0, z: map.max_z() }), None);
    }

    #[test]
    fn is_passable_respects_bounds_and_terrain() {
        let mut tiles = vec![TerrainKind::Grass; 4 * 4];
        tiles[0] = TerrainKind::Water;
        tiles[5] = TerrainKind::Rock;
        let map = Map::from_tiles(4, 4, tiles);

        assert!(!map.is_passable(map.tile_center(TileCoord { x: 0, z: 0 })));
        assert!(!map.is_passable(map.tile_center(TileCoord { x: 1, z: 1 })));
        assert!(map.is_passable(map.tile_center(TileCoord { x: 2, z: 2 })));
        assert!(!map.is_passable(Position { x: map.max_x() + 1.0, z: 0.0 }));
    }

    #[test]
    fn nearest_passable_on_passable_returns_unchanged() {
        let map = generate::test_map();
        let p = Position { x: -10.25, z: -7.75 };
        assert!(map.is_passable(p));
        let res = map.nearest_passable(p).expect("passable point should return Some");
        assert_eq!(res.x, p.x);
        assert_eq!(res.z, p.z);
    }

    #[test]
    fn nearest_passable_from_lake_returns_sand_shore() {
        let map = generate::test_map();
        let lake_center = map.tile_center(TileCoord { x: 23, z: 12 });
        assert_eq!(map.kind_at(TileCoord { x: 23, z: 12 }), Some(TerrainKind::Water));

        let shore = map.nearest_passable(lake_center).expect("lake should find a shore");
        let tile = map.world_to_tile(shore).expect("shore should be inside map");
        assert_eq!(map.kind_at(tile), Some(TerrainKind::Sand));
        assert!(map.is_passable(shore));
    }

    #[test]
    fn nearest_passable_from_rock_ridge_returns_passable_neighbor() {
        let map = generate::test_map();
        let rock_tile = TileCoord { x: 14, z: 3 };
        assert_eq!(map.kind_at(rock_tile), Some(TerrainKind::Rock));

        let near = map
            .nearest_passable(map.tile_center(rock_tile))
            .expect("rock ridge should find a passable neighbor");
        assert!(map.is_passable(near));

        // All-blocked map returns None
        let blocked = Map::from_tiles(4, 4, vec![TerrainKind::Rock; 16]);
        assert!(blocked.nearest_passable(Position { x: 0.0, z: 0.0 }).is_none());
    }
}