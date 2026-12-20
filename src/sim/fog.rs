use std::collections::BTreeMap;

use crate::config::{LOCAL_PLAYER, TILE_SIZE};

use super::components::Position;
use super::map::Map;

/// Sub-cells per map tile along each axis (2 => 0.5 world units per fog cell).
/// Gives crisp circular vision edges while keeping the grid small (120x120 for a 60x60 map).
pub const FOG_SUBDIV: u32 = 2;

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

/// Per-player 2D fog-of-war grid aligned with the map's XZ bounds.
#[derive(Clone)]
pub struct FogGrid {
    width: u32,
    depth: u32,
    cells: Vec<FogState>,
}

impl FogGrid {
    pub fn new(map_width: u32, map_depth: u32) -> Self {
        let width = map_width * FOG_SUBDIV;
        let depth = map_depth * FOG_SUBDIV;
        Self {
            width,
            depth,
            cells: vec![FogState::Unexplored; (width * depth) as usize],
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

    /// Marks every cell whose center lies within `radius` world units of `center` as `Visible`.
    pub fn reveal_circle(&mut self, map: &Map, center: Position, radius: f32) {
        if self.width == 0 || self.depth == 0 || radius <= 0.0 {
            return;
        }
        let cell_size = TILE_SIZE / FOG_SUBDIV as f32;
        let min_x = map.min_x();
        let min_z = map.min_z();
        let w = self.width as i32;
        let d = self.depth as i32;

        let gx_min = (((center.x - radius - min_x) / cell_size).floor() as i32).clamp(0, w - 1);
        let gx_max = (((center.x + radius - min_x) / cell_size).floor() as i32).clamp(0, w - 1);
        let gz_min = (((center.z - radius - min_z) / cell_size).floor() as i32).clamp(0, d - 1);
        let gz_max = (((center.z + radius - min_z) / cell_size).floor() as i32).clamp(0, d - 1);

        let r2 = radius * radius;
        for gz in gz_min..=gz_max {
            let cz = min_z + (gz as f32 + 0.5) * cell_size;
            let dz = cz - center.z;
            let dz2 = dz * dz;
            if dz2 > r2 {
                continue;
            }
            let row = gz as usize * self.width as usize;
            for gx in gx_min..=gx_max {
                let cx = min_x + (gx as f32 + 0.5) * cell_size;
                let dx = cx - center.x;
                if dx * dx + dz2 <= r2 {
                    self.cells[row + gx as usize] = FogState::Visible;
                }
            }
        }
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
        self.sync_map(map);
        let (mw, md) = (self.map_width, self.map_depth);
        let grid = self
            .grids
            .entry(player)
            .or_insert_with(|| FogGrid::new(mw, md));
        grid.reveal_circle(map, center, radius);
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
}
