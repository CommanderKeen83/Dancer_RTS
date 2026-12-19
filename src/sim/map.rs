#[cfg(test)]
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
    heights: Vec<f32>,      // world-space elevation per tile (row-major: z * width + x)
    min_height: f32,
    max_height: f32,
}

impl Map {
    #[cfg(test)]
    pub fn from_tiles(width: u32, depth: u32, tiles: Vec<TerrainKind>) -> Self {
        let n = (width * depth) as usize;
        Self::from_tiles_and_heights(width, depth, tiles, vec![0.0; n])
    }

    pub fn from_tiles_and_heights(
        width: u32,
        depth: u32,
        tiles: Vec<TerrainKind>,
        heights: Vec<f32>,
    ) -> Self {
        let n = (width * depth) as usize;
        assert_eq!(tiles.len(), n, "tile count must match width * depth");
        assert_eq!(heights.len(), n, "height count must match width * depth");
        let (min_height, max_height) = if heights.is_empty() {
            (0.0, 0.0)
        } else {
            let mut mn = f32::INFINITY;
            let mut mx = f32::NEG_INFINITY;
            for &h in &heights {
                mn = mn.min(h);
                mx = mx.max(h);
            }
            (mn, mx)
        };
        Self { width, depth, tiles, heights, min_height, max_height }
    }

    /// Loads a map baked by `tools/bake_map.py` (.rtsmap, little endian).
    pub fn from_rtsm(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() < 20 || &bytes[0..4] != b"RTSM" {
            return Err("not an .rtsmap file");
        }
        let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        if version != 1 {
            return Err("unsupported .rtsmap version");
        }
        let width = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        let depth = u16::from_le_bytes([bytes[10], bytes[11]]) as u32;
        let tile_size = f32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        if (tile_size - TILE_SIZE).abs() > 1e-4 {
            return Err("map tile size does not match TILE_SIZE");
        }
        let height_scale = f32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        if !height_scale.is_finite() || height_scale < 0.0 {
            return Err("invalid height scale");
        }

        let n = (width * depth) as usize;
        if bytes.len() != 20 + n * 3 {
            return Err("unexpected .rtsmap length");
        }

        let mut tiles = Vec::with_capacity(n);
        for &k in &bytes[20..20 + n] {
            tiles.push(match k {
                0 => TerrainKind::Grass,
                1 => TerrainKind::Sand,
                2 => TerrainKind::Water,
                3 => TerrainKind::Rock,
                _ => return Err("unknown terrain kind"),
            });
        }

        let mut heights = Vec::with_capacity(n);
        for pair in bytes[20 + n..].chunks_exact(2) {
            let raw = u16::from_le_bytes([pair[0], pair[1]]);
            heights.push(raw as f32 * height_scale);
        }

        Ok(Self::from_tiles_and_heights(width, depth, tiles, heights))
    }

    pub fn width(&self) -> u32 { self.width }
    pub fn depth(&self) -> u32 { self.depth }
    pub fn min_height(&self) -> f32 { self.min_height }
    pub fn max_height(&self) -> f32 { self.max_height }

    pub fn world_width(&self) -> f32 { self.width as f32 * TILE_SIZE }
    pub fn world_depth(&self) -> f32 { self.depth as f32 * TILE_SIZE }

    /// World is centered on the origin.
    pub fn min_x(&self) -> f32 { -self.world_width() / 2.0 }
    pub fn max_x(&self) -> f32 { self.world_width() / 2.0 }
    pub fn min_z(&self) -> f32 { -self.world_depth() / 2.0 }
    pub fn max_z(&self) -> f32 { self.world_depth() / 2.0 }

    /// Elevation of grid corner vertex `(vx, vz)` (`0..=width`, `0..=depth`), averaged across
    /// all in-bounds tiles sharing that corner so adjacent tile quads meet without cracks.
    pub fn corner_height(&self, vx: i32, vz: i32) -> f32 {
        if self.width == 0 || self.depth == 0 {
            return 0.0;
        }
        let w = self.width as i32;
        let d = self.depth as i32;
        let mut sum = 0.0_f32;
        let mut count = 0u32;
        for dz in [-1, 0] {
            let tz = vz + dz;
            if tz < 0 || tz >= d {
                continue;
            }
            for dx in [-1, 0] {
                let tx = vx + dx;
                if tx < 0 || tx >= w {
                    continue;
                }
                sum += self.heights[tz as usize * self.width as usize + tx as usize];
                count += 1;
            }
        }
        if count > 0 { sum / count as f32 } else { 0.0 }
    }

    /// Exact terrain surface elevation at world `(x, z)`, matching the rendered quad triangulation
    /// (`(v0, v1, v2)` when `u <= v`, `(v0, v2, v3)` when `u > v`). Clamped outside map bounds.
    pub fn height_at(&self, x: f32, z: f32) -> f32 {
        if self.width == 0 || self.depth == 0 {
            return 0.0;
        }
        if self.min_height == 0.0 && self.max_height == 0.0 {
            return 0.0;
        }
        let fx = ((x - self.min_x()) / TILE_SIZE).clamp(0.0, self.width as f32);
        let fz = ((z - self.min_z()) / TILE_SIZE).clamp(0.0, self.depth as f32);
        let tx = (fx.floor() as i32).clamp(0, self.width as i32 - 1);
        let tz = (fz.floor() as i32).clamp(0, self.depth as i32 - 1);
        let u = (fx - tx as f32).clamp(0.0, 1.0);
        let v = (fz - tz as f32).clamp(0.0, 1.0);

        let h00 = self.corner_height(tx, tz);
        let h01 = self.corner_height(tx, tz + 1);
        let h11 = self.corner_height(tx + 1, tz + 1);
        let h10 = self.corner_height(tx + 1, tz);

        if u <= v {
            h00 + (h01 - h00) * v + (h11 - h01) * u
        } else {
            h00 + (h10 - h00) * u + (h11 - h10) * v
        }
    }

    /// Intersects a 3D ray `(origin, dir)` with the terrain surface.
    /// Returns `None` if the ray points at/above the horizon or never hits the surface.
    pub fn raycast(&self, origin: [f32; 3], dir: [f32; 3]) -> Option<[f32; 3]> {
        if dir[1] >= -1e-6 {
            return None;
        }
        // Fast exact path for flat maps
        if (self.max_height - self.min_height).abs() < 1e-6 {
            let plane_y = self.min_height;
            let t = (plane_y - origin[1]) / dir[1];
            if t <= 0.0 {
                return None;
            }
            return Some([origin[0] + dir[0] * t, plane_y, origin[2] + dir[2] * t]);
        }

        let t_start = ((self.max_height + 0.5 - origin[1]) / dir[1]).max(0.0);
        let t_end = ((self.min_height - 0.5 - origin[1]) / dir[1]).max(t_start);
        if t_end <= 0.0 {
            return None;
        }

        let above = |t: f32| -> f32 {
            let x = origin[0] + dir[0] * t;
            let y = origin[1] + dir[1] * t;
            let z = origin[2] + dir[2] * t;
            y - self.height_at(x, z)
        };

        const STEP: f32 = 0.25;
        let mut t_prev = t_start;
        if above(t_prev) <= 0.0 {
            let x = origin[0] + dir[0] * t_prev;
            let z = origin[2] + dir[2] * t_prev;
            return Some([x, self.height_at(x, z), z]);
        }

        let mut t = t_prev;
        while t < t_end {
            t = (t + STEP).min(t_end);
            if above(t) <= 0.0 {
                // Refine exact crossing with binary search
                let mut lo = t_prev;
                let mut hi = t;
                for _ in 0..12 {
                    let mid = 0.5 * (lo + hi);
                    if above(mid) > 0.0 {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                let hit_t = 0.5 * (lo + hi);
                let x = origin[0] + dir[0] * hit_t;
                let z = origin[2] + dir[2] * hit_t;
                return Some([x, self.height_at(x, z), z]);
            }
            t_prev = t;
        }

        None
    }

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

    #[test]
    fn rtsm_test_map_loads() {
        let map = Map::from_rtsm(include_bytes!("../../assets/test_map.rtsmap"))
            .expect("bundled map should load");
        assert_eq!((map.width(), map.depth()), (60, 60));
        assert!(map.max_height() > 5.0, "bundled plateau should be elevated (got {})", map.max_height());
        // The plateau ring is rock, the surroundings are grass.
        assert!(map.is_passable(map.tile_center(TileCoord { x: 5, z: 5 })));
        // Plain grass around (-15, -15) is lower than the plateau top at (0.5, 12.5)
        let plain_h = map.height_at(-15.0, -15.0);
        let plateau_h = map.height_at(0.5, 12.5);
        assert!(
            plateau_h > plain_h + 4.0,
            "plateau top ({plateau_h}) should rise well above the surrounding plain ({plain_h})"
        );
        // Ray straight down onto plateau top hits at plateau_h
        let hit = map
            .raycast([0.5, 25.0, 12.5], [0.0, -1.0, 0.0])
            .expect("downward ray should hit plateau");
        assert!((hit[1] - plateau_h).abs() < 1e-3);
        let rocks = (0..60)
            .flat_map(|z| (0..60).map(move |x| TileCoord { x, z }))
            .filter(|&t| map.kind_at(t) == Some(TerrainKind::Rock))
            .count();
        assert!(rocks > 0);
    }

    #[test]
    fn rtsm_rejects_garbage() {
        assert!(Map::from_rtsm(b"nope").is_err());
        assert!(Map::from_rtsm(&[0u8; 64]).is_err());
    }
}