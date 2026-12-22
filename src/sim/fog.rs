use std::collections::BTreeMap;

use crate::config::{LOCAL_PLAYER, TILE_SIZE};

use super::components::Position;
use super::map::{terrain::TerrainKind, Map};

/// Sub-cells per map tile along each axis (2 => 0.5 world units per fog cell).
/// Gives crisp circular vision edges while keeping the grid small (120x120 for a 60x60 map).
pub const FOG_SUBDIV: u32 = 2;

/// Default eye height above terrain for ground units and unfinished construction sites.
pub const UNIT_EYE_HEIGHT: f32 = 0.9;
/// Vertical clearance added to target terrain cells so units/ground on gentle slopes stay visible.
const TARGET_VIEW_HEIGHT: f32 = 0.35;
/// Effective visual height of Rock obstacles on completely flat maps (zero elevation range).
pub const FLAT_ROCK_BLOCK_HEIGHT: f32 = 3.5;

/// Visibility phase of a fog-of-war cell from a player's perspective.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FogState {
    /// Phase 1: not yet discovered by this player's units ("black blanket").
    Unexplored = 0,
    /// Phase 2: previously discovered, currently outside any own unit's vision ("grey blanket").
    Explored = 1,
    /// Currently within visible range of at least one own unit (clear — both blankets gone).
    Visible = 2,
}

#[inline]
fn los_terrain_height(map: &Map, x: f32, z: f32, is_flat_map: bool) -> f32 {
    if is_flat_map {
        if map
            .world_to_tile(Position { x, z })
            .and_then(|t| map.kind_at(t))
            == Some(TerrainKind::Rock)
        {
            FLAT_ROCK_BLOCK_HEIGHT
        } else {
            0.0
        }
    } else {
        map.height_at(x, z)
    }
}

/// Farthest distance along unit XZ direction `(dir_x, dir_z)` up to `radius` that remains
/// visible from `(center, eye_height)` under 3D terrain line-of-sight occlusion.
pub fn los_visible_distance(
    map: &Map,
    center: Position,
    radius: f32,
    eye_height: f32,
    dir_x: f32,
    dir_z: f32,
) -> f32 {
    if radius <= 0.0 || map.width() == 0 || map.depth() == 0 {
        return 0.0;
    }
    let is_flat_map = (map.max_height() - map.min_height()).abs() < 1e-4;
    let obs_h = map.height_at(center.x, center.z);
    let eye_y = obs_h + eye_height;
    let step = (TILE_SIZE / FOG_SUBDIV as f32) * 0.65;
    let min_x = map.min_x();
    let max_x = map.max_x();
    let min_z = map.min_z();
    let max_z = map.max_z();

    let mut max_slope = f32::NEG_INFINITY;
    let mut farthest = 0.0_f32;
    let mut d = step;
    while d <= radius {
        let rx = center.x + dir_x * d;
        let rz = center.z + dir_z * d;
        if rx < min_x || rx > max_x || rz < min_z || rz > max_z {
            break;
        }
        // Treat lower terrain as lying on the observer's elevation plane so a unit on top of
        // a mountain/plateau isn't blinded by its own cliff rim while taller terrain still blocks.
        let h = los_terrain_height(map, rx, rz, is_flat_map).max(obs_h);
        let target_slope = (h + TARGET_VIEW_HEIGHT - eye_y) / d;
        if target_slope >= max_slope {
            farthest = d;
        }
        let blocker_slope = (h - eye_y) / d;
        if blocker_slope > max_slope {
            max_slope = blocker_slope;
        }
        d += step;
    }
    farthest.min(radius)
}

/// Per-player 2D fog-of-war grid aligned with the map's XZ bounds.
#[derive(Clone)]
pub struct FogGrid {
    width: u32,
    depth: u32,
    cells: Vec<FogState>,
    slope_buf: Vec<f32>,
}

impl FogGrid {
    pub fn new(map_width: u32, map_depth: u32) -> Self {
        let width = map_width * FOG_SUBDIV;
        let depth = map_depth * FOG_SUBDIV;
        Self {
            width,
            depth,
            cells: vec![FogState::Unexplored; (width * depth) as usize],
            slope_buf: Vec::new(),
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn depth(&self) -> u32 {
        self.depth
    }

    pub fn cells(&self) -> &[FogState] {
        &self.cells
    }

    /// Queries the fog state at world position `pos`. Returns `Unexplored` outside map bounds.
    pub fn state_at(&self, map: &Map, pos: Position) -> FogState {
        if self.width == 0 || self.depth == 0 {
            return FogState::Unexplored;
        }
        let cell_size = TILE_SIZE / FOG_SUBDIV as f32;
        let fx = ((pos.x - map.min_x()) / cell_size).floor() as i32;
        let fz = ((pos.z - map.min_z()) / cell_size).floor() as i32;
        if fx < 0 || fz < 0 || fx >= self.width as i32 || fz >= self.depth as i32 {
            return FogState::Unexplored;
        }
        self.cells[fz as usize * self.width as usize + fx as usize]
    }

    pub fn is_visible(&self, map: &Map, pos: Position) -> bool {
        self.state_at(map, pos) == FogState::Visible
    }

    #[allow(dead_code)]
    pub fn is_explored(&self, map: &Map, pos: Position) -> bool {
        self.state_at(map, pos) != FogState::Unexplored
    }

    /// Demotes all currently `Visible` cells to `Explored` (grey blanket) before stamping
    /// the current tick's unit vision circles. Never reverts `Explored` back to `Unexplored`.
    pub fn demote_visible_to_explored(&mut self) {
        for cell in &mut self.cells {
            if *cell == FogState::Visible {
                *cell = FogState::Explored;
            }
        }
    }

    /// Marks every cell within `radius` that has clear 3D terrain line-of-sight from
    /// `(center, eye_height)` as `Visible` using an O(R^2) four-quadrant horizon-slope
    /// viewshed over `map.fog_heights()`. Each cell in the circle is evaluated once.
    pub fn reveal_circle_with_height(
        &mut self,
        map: &Map,
        center: Position,
        radius: f32,
        eye_height: f32,
    ) {
        if self.width == 0 || self.depth == 0 || radius <= 0.0 {
            return;
        }
        let fog_heights = map.fog_heights();
        if fog_heights.len() != self.cells.len() {
            return;
        }

        let cell_size = TILE_SIZE / FOG_SUBDIV as f32;
        let inv_cell = 1.0 / cell_size;
        let min_x = map.min_x();
        let min_z = map.min_z();
        let w = self.width as i32;
        let d = self.depth as i32;
        let w_usize = self.width as usize;

        let cgx = ((center.x - min_x) * inv_cell).floor() as i32;
        let cgz = ((center.z - min_z) * inv_cell).floor() as i32;
        if cgx < 0 || cgz < 0 || cgx >= w || cgz >= d {
            return;
        }

        let r2 = radius * radius;
        let r_pad = radius + cell_size;
        let r_pad2 = r_pad * r_pad;
        let r_cells = (r_pad * inv_cell).ceil() as i32;
        let stride = (r_cells + 1) as usize;
        let needed = stride * stride;
        if self.slope_buf.len() < needed {
            self.slope_buf.resize(needed, f32::NEG_INFINITY);
        }

        let obs_h = map.height_at(center.x, center.z);
        let eye_y = obs_h + eye_height;
        self.cells[cgz as usize * w_usize + cgx as usize] = FogState::Visible;

        for (sx, sz) in [(1_i32, 1_i32), (-1, 1), (1, -1), (-1, -1)] {
            self.slope_buf[0] = f32::NEG_INFINITY;

            for adz in 0..=r_cells {
                let gz = cgz + sz * adz;
                if gz < 0 || gz >= d {
                    break;
                }
                let cz = min_z + (gz as f32 + 0.5) * cell_size;
                let dz_w = cz - center.z;
                let dz2 = dz_w * dz_w;
                if dz2 > r_pad2 {
                    break;
                }

                let fog_row = gz as usize * w_usize;
                let buf_row = adz as usize * stride;
                let prev_buf_row = (adz - 1).max(0) as usize * stride;

                for adx in 0..=r_cells {
                    if adx == 0 && adz == 0 {
                        continue;
                    }
                    let gx = cgx + sx * adx;
                    if gx < 0 || gx >= w {
                        break;
                    }
                    let cx = min_x + (gx as f32 + 0.5) * cell_size;
                    let dx_w = cx - center.x;
                    let dist2 = dx_w * dx_w + dz2;
                    if dist2 > r_pad2 {
                        break;
                    }

                    // Exact ray-interpolated horizon slope from the two inward Manhattan parents
                    let parent_slope = if adz == 0 {
                        self.slope_buf[adx as usize - 1]
                    } else if adx == 0 {
                        self.slope_buf[prev_buf_row]
                    } else {
                        let s_x = self.slope_buf[buf_row + adx as usize - 1];
                        let s_z = self.slope_buf[prev_buf_row + adx as usize];
                        let inv_sum = 1.0 / (adx + adz) as f32;
                        s_x * (adx as f32 * inv_sum) + s_z * (adz as f32 * inv_sum)
                    };

                    let cell_idx = fog_row + gx as usize;
                    // Treat lower terrain as lying on the observer's elevation plane so a unit on
                    // top of a mountain/plateau isn't blinded by its own cliff rim while taller
                    // terrain still blocks line of sight behind it.
                    let h = fog_heights[cell_idx].max(obs_h);
                    let inv_dist = 1.0 / dist2.sqrt().max(1e-4);
                    let target_slope = (h + TARGET_VIEW_HEIGHT - eye_y) * inv_dist;
                    if target_slope >= parent_slope && dist2 <= r2 {
                        self.cells[cell_idx] = FogState::Visible;
                    }

                    let blocker_slope = (h - eye_y) * inv_dist;
                    self.slope_buf[buf_row + adx as usize] = parent_slope.max(blocker_slope);
                }
            }
        }
    }

    /// Marks every visible cell within `radius` using default ground-unit eye height.
    #[allow(dead_code)]
    pub fn reveal_circle(&mut self, map: &Map, center: Position, radius: f32) {
        self.reveal_circle_with_height(map, center, radius, UNIT_EYE_HEIGHT);
    }
}

/// Fog-of-war state for all players in the simulation.
pub struct FogOfWar {
    map_width: u32,
    map_depth: u32,
    grids: BTreeMap<u8, FogGrid>,
}

impl FogOfWar {
    pub fn new(map: &Map) -> Self {
        let mut grids = BTreeMap::new();
        grids.insert(LOCAL_PLAYER, FogGrid::new(map.width(), map.depth()));
        Self {
            map_width: map.width(),
            map_depth: map.depth(),
            grids,
        }
    }

    /// Ensures all player grids match `map`'s dimensions (handles map swaps in tests/reloads).
    pub fn sync_map(&mut self, map: &Map) {
        if self.map_width == map.width() && self.map_depth == map.depth() {
            return;
        }
        self.map_width = map.width();
        self.map_depth = map.depth();
        self.grids.clear();
        self.grids
            .insert(LOCAL_PLAYER, FogGrid::new(map.width(), map.depth()));
    }

    pub fn local(&self) -> &FogGrid {
        self.grids
            .get(&LOCAL_PLAYER)
            .expect("local player fog grid always exists")
    }

    #[cfg(test)]
    pub fn grid(&self, player: u8) -> Option<&FogGrid> {
        self.grids.get(&player)
    }

    pub fn demote_all_visible_to_explored(&mut self) {
        for grid in self.grids.values_mut() {
            grid.demote_visible_to_explored();
        }
    }

    pub fn reveal_for(&mut self, player: u8, map: &Map, center: Position, radius: f32) {
        self.reveal_for_with_height(player, map, center, radius, UNIT_EYE_HEIGHT);
    }

    pub fn reveal_for_with_height(
        &mut self,
        player: u8,
        map: &Map,
        center: Position,
        radius: f32,
        eye_height: f32,
    ) {
        self.sync_map(map);
        let (mw, md) = (self.map_width, self.map_depth);
        let grid = self
            .grids
            .entry(player)
            .or_insert_with(|| FogGrid::new(mw, md));
        grid.reveal_circle_with_height(map, center, radius, eye_height);
    }

    #[allow(dead_code)]
    pub fn state_at(&self, player: u8, map: &Map, pos: Position) -> FogState {
        self.grids
            .get(&player)
            .map_or(FogState::Unexplored, |g| g.state_at(map, pos))
    }

    pub fn is_visible(&self, player: u8, map: &Map, pos: Position) -> bool {
        self.grids
            .get(&player)
            .is_some_and(|g| g.is_visible(map, pos))
    }

    #[allow(dead_code)]
    pub fn is_explored(&self, player: u8, map: &Map, pos: Position) -> bool {
        self.grids
            .get(&player)
            .is_some_and(|g| g.is_explored(map, pos))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::map::generate::test_map;

    #[test]
    fn fog_starts_unexplored_and_transitions_through_visible_and_explored() {
        let map = test_map(); // 32x32, world -16..16
        let mut grid = FogGrid::new(map.width(), map.depth());

        let origin = Position { x: 0.0, z: 0.0 };
        let inside = Position { x: 3.0, z: 0.0 };
        let outside = Position { x: 10.0, z: 0.0 };

        // Phase 1: everything starts unexplored ("black blanket")
        assert_eq!(grid.state_at(&map, origin), FogState::Unexplored);
        assert_eq!(grid.state_at(&map, inside), FogState::Unexplored);
        assert_eq!(grid.state_at(&map, outside), FogState::Unexplored);

        // Reveal radius 5 around origin -> inside becomes Visible, outside stays Unexplored
        grid.reveal_circle(&map, origin, 5.0);
        assert_eq!(grid.state_at(&map, origin), FogState::Visible);
        assert_eq!(grid.state_at(&map, inside), FogState::Visible);
        assert_eq!(grid.state_at(&map, outside), FogState::Unexplored);

        // Unit leaves -> previously Visible cells become Explored ("grey blanket"), never Unexplored
        grid.demote_visible_to_explored();
        assert_eq!(grid.state_at(&map, origin), FogState::Explored);
        assert_eq!(grid.state_at(&map, inside), FogState::Explored);
        assert_eq!(grid.state_at(&map, outside), FogState::Unexplored);

        // Unit moves to `outside` -> old area stays Explored, new area becomes Visible
        grid.reveal_circle(&map, outside, 4.0);
        assert_eq!(grid.state_at(&map, origin), FogState::Explored);
        assert_eq!(grid.state_at(&map, outside), FogState::Visible);

        // Unit returns to origin -> Explored becomes Visible again, `outside` becomes Explored
        grid.demote_visible_to_explored();
        grid.reveal_circle(&map, origin, 5.0);
        assert_eq!(grid.state_at(&map, origin), FogState::Visible);
        assert_eq!(grid.state_at(&map, outside), FogState::Explored);
    }

    #[test]
    fn reveal_circle_is_circular_not_square() {
        let map = test_map();
        let mut grid = FogGrid::new(map.width(), map.depth());
        grid.reveal_circle(&map, Position { x: 0.0, z: 0.0 }, 5.0);

        // Cardinal at distance 4.25 is inside radius 5.0
        assert_eq!(grid.state_at(&map, Position { x: 4.25, z: 0.0 }), FogState::Visible);
        // Corner of bounding box (4.25, 4.25) is at distance ~6.01 > 5.0 -> must stay Unexplored
        assert_eq!(grid.state_at(&map, Position { x: 4.25, z: 4.25 }), FogState::Unexplored);
    }

    #[test]
    fn players_have_isolated_fog_grids() {
        let map = test_map();
        let mut fog = FogOfWar::new(&map);
        let p0 = Position { x: -8.0, z: -8.0 };
        let p1 = Position { x: 8.0, z: 8.0 };

        fog.reveal_for(0, &map, p0, 5.0);
        fog.reveal_for(1, &map, p1, 5.0);

        assert_eq!(fog.state_at(0, &map, p0), FogState::Visible);
        assert_eq!(fog.state_at(0, &map, p1), FogState::Unexplored);
        assert_eq!(fog.state_at(1, &map, p1), FogState::Visible);
        assert_eq!(fog.state_at(1, &map, p0), FogState::Unexplored);
        assert!(fog.grid(1).is_some());
    }

    #[test]
    fn mountain_blocks_observation_tower_vision_behind_it() {
        // 40x20 map with a tall mountain ridge across x = 18..=22 (height = 6.0)
        let (w, d) = (40u32, 20u32);
        let tiles = vec![TerrainKind::Grass; (w * d) as usize];
        let mut heights = vec![0.0_f32; (w * d) as usize];
        for z in 0..d {
            for x in 18..=22 {
                heights[(z * w + x) as usize] = 6.0;
            }
        }
        let map = Map::from_tiles_and_heights(w, d, tiles, heights);
        let mut grid = FogGrid::new(w, d);

        // Tower on the west flat plain at x = 12 (world x = -7.5, z = 0.5)
        let tower = Position { x: -7.5, z: 0.5 };
        grid.reveal_circle_with_height(&map, tower, 22.0, 2.4);

        // Open ground west of the tower (within 22.0) is visible
        assert_eq!(grid.state_at(&map, Position { x: -16.5, z: 0.5 }), FogState::Visible);
        // Flat ground right in front of the mountain is visible
        assert_eq!(grid.state_at(&map, Position { x: -3.5, z: 0.5 }), FogState::Visible);
        // Valley behind the mountain (world x = +7.5, distance = 15.0 < 22.0) MUST stay obscured!
        assert_eq!(
            grid.state_at(&map, Position { x: 7.5, z: 0.5 }),
            FogState::Unexplored,
            "mountain must block Observation Tower vision behind it"
        );
        // los_visible_distance agrees: much shorter east (into mountain) than west (open)
        let d_east = los_visible_distance(&map, tower, 22.0, 2.4, 1.0, 0.0);
        let d_west = los_visible_distance(&map, tower, 22.0, 2.4, -1.0, 0.0);
        assert!(d_east < 10.0, "east LOS should stop at mountain, got {d_east}");
        assert!(d_west > 11.0, "west LOS should extend to map edge, got {d_west}");
    }

    #[test]
    fn high_ground_tower_sees_over_lower_obstacles_into_valley() {
        // 40x20 map: high plateau on x <= 10 (height 6.0), small 2.0 hill at x = 18, valley elsewhere
        let (w, d) = (40u32, 20u32);
        let tiles = vec![TerrainKind::Grass; (w * d) as usize];
        let mut heights = vec![0.0_f32; (w * d) as usize];
        for z in 0..d {
            for x in 0..=10 {
                heights[(z * w + x) as usize] = 6.0;
            }
            heights[(z * w + 18) as usize] = 2.0;
        }
        let map = Map::from_tiles_and_heights(w, d, tiles, heights);
        let mut grid = FogGrid::new(w, d);

        // Tower near plateau edge (x = 9, world x = -10.5, eye_y = 6.0 + 2.4 = 8.4)
        let tower = Position { x: -10.5, z: 0.5 };
        grid.reveal_circle_with_height(&map, tower, 22.0, 2.4);

        // Valley beyond the 2.0 hill (x = 24, world x = +4.5, dist = 15.0) IS visible from high ground
        assert_eq!(
            grid.state_at(&map, Position { x: 4.5, z: 0.5 }),
            FogState::Visible,
            "elevated tower should see over a lower 2-unit hill into the valley beyond"
        );
    }

    #[test]
    fn flat_map_rock_ridge_blocks_vision() {
        let map = test_map(); // flat map with rock ridge around x = 14..16 (world x = -2..0) except z in 14..18
        let mut grid = FogGrid::new(map.width(), map.depth());

        // Observer west of the solid northern rock ridge (z = 6 -> world z = -9.5)
        let obs = Position { x: -5.5, z: -9.5 };
        grid.reveal_circle(&map, obs, 15.0);

        // Same side of the ridge is visible
        assert_eq!(grid.state_at(&map, Position { x: -3.5, z: -9.5 }), FogState::Visible);
        // Far side of the rock ridge (distance 8.0 < 15.0) is blocked
        assert_eq!(
            grid.state_at(&map, Position { x: 2.5, z: -9.5 }),
            FogState::Unexplored,
            "flat-map rock ridge should block line of sight"
        );
    }

    #[test]
    fn unit_on_mountain_top_sees_over_rim_into_valley_below_but_taller_peak_still_blocks() {
        // 40x20 map:
        // - flat mountain plateau on x = 6..=14 (height 6.0)
        // - valley on x = 15..=24 (height 0.0)
        // - taller mountain on x = 25..=28 (height 10.0)
        // - far valley on x = 29..39 (height 0.0)
        let (w, d) = (40u32, 20u32);
        let tiles = vec![TerrainKind::Grass; (w * d) as usize];
        let mut heights = vec![0.0_f32; (w * d) as usize];
        for z in 0..d {
            for x in 6..=14 {
                heights[(z * w + x) as usize] = 6.0;
            }
            for x in 25..=28 {
                heights[(z * w + x) as usize] = 10.0;
            }
        }
        let map = Map::from_tiles_and_heights(w, d, tiles, heights);
        let mut grid = FogGrid::new(w, d);

        // Ground unit on top of the plateau, 4 tiles back from the east cliff edge (x = 10 -> world x = -9.5)
        let unit_on_top = Position { x: -9.5, z: 0.5 };
        grid.reveal_circle(&map, unit_on_top, 24.0);

        // Valley right below the cliff (x = 16 -> world x = -3.5) and mid-valley (x = 20 -> world x = +0.5)
        // MUST be visible from on top of the mountain
        assert_eq!(
            grid.state_at(&map, Position { x: -3.5, z: 0.5 }),
            FogState::Visible,
            "unit on mountain top should see valley right below the cliff"
        );
        assert_eq!(
            grid.state_at(&map, Position { x: 0.5, z: 0.5 }),
            FogState::Visible,
            "unit on mountain top should see valley in front of the mountain"
        );
        // Far valley behind the taller 10-unit mountain (x = 31 -> world x = +11.5, dist 21 < 24) stays blocked
        assert_eq!(
            grid.state_at(&map, Position { x: 11.5, z: 0.5 }),
            FogState::Unexplored,
            "taller mountain should still block vision behind it"
        );

        // los_visible_distance agrees: sees past the plateau rim across the valley, stops at taller mountain
        let d_east = los_visible_distance(&map, unit_on_top, 24.0, UNIT_EYE_HEIGHT, 1.0, 0.0);
        assert!(
            d_east > 14.0 && d_east < 18.0,
            "east LOS from plateau should span the valley and stop at taller mountain, got {d_east}"
        );
    }

    #[test]
    fn unit_on_real_map_nw_plateau_sees_valley_beyond_cliff_while_valley_stays_blocked() {
        use crate::sim::map::TileCoord;

        let map = Map::from_rtsm(include_bytes!("../../assets/map.rtsmap"))
            .expect("bundled map should load");

        // Scout standing on top of the NW plateau at passable Grass tile (11, 10) (height ~6.0)
        let top = map.tile_center(TileCoord { x: 11, z: 10 });
        assert!(map.height_at(top.x, top.z) > 5.0);

        let mut from_top = FogGrid::new(map.width(), map.depth());
        from_top.reveal_circle(&map, top, 15.0);

        // Valleys below the plateau cliff to the east (19, 10), north (11, 2), and west (1, 10)
        // are all within 15 units and MUST be visible from on top of the plateau!
        for (label, tile) in [
            ("east valley", TileCoord { x: 19, z: 10 }),
            ("north valley", TileCoord { x: 11, z: 2 }),
            ("west valley", TileCoord { x: 1, z: 10 }),
        ] {
            let p = map.tile_center(tile);
            assert_eq!(
                from_top.state_at(&map, p),
                FogState::Visible,
                "unit on NW plateau should see {label} at {tile:?}"
            );
        }

        // Conversely, a unit down in the east valley at (19, 10) looking west across the plateau
        // STILL cannot see the west valley behind the mountain at (2, 10) (distance 17 < 22).
        let valley = map.tile_center(TileCoord { x: 19, z: 10 });
        let mut from_valley = FogGrid::new(map.width(), map.depth());
        from_valley.reveal_circle_with_height(&map, valley, 22.0, 2.4);
        assert_eq!(
            from_valley.state_at(&map, map.tile_center(TileCoord { x: 2, z: 10 })),
            FogState::Unexplored,
            "valley observer must still be blocked from seeing behind the NW plateau"
        );
    }
}
