use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::components::Position;
use super::map::{terrain::TerrainKind, Map, TileCoord};

/// Fixed 8-connected neighbor order: (dx, dz, step_cost).
/// 10 for cardinal, 14 for diagonal (approx 10 * sqrt(2)).
const DIRS: [(i32, i32, u32); 8] = [
    (0, -1, 10),  // N
    (1, 0, 10),   // E
    (0, 1, 10),   // S
    (-1, 0, 10),  // W
    (1, -1, 14),  // NE
    (1, 1, 14),   // SE
    (-1, 1, 14),  // SW
    (-1, -1, 14), // NW
];

/// Deterministic 8-connected A* pathfinding over `map`.
///
/// Returns world-space waypoints starting at the first tile after `from`.
/// If `to` is on an impassable tile, snaps it to the nearest passable tile first.
/// If the goal is unreachable (e.g. walled off), returns a path to the closest
/// reachable tile instead (or `None` if no closer tile exists).
pub fn find_path(map: &Map, from: Position, to: Position) -> Option<Vec<Position>> {
    let w = map.width() as usize;
    let d = map.depth() as usize;
    let n = w * d;
    if n == 0 {
        return None;
    }

    let start = map.world_to_tile(from)?;
    let goal_pos = map.nearest_passable(to)?;
    let goal = map.world_to_tile(goal_pos)?;

    if start == goal {
        return Some(vec![goal_pos]);
    }

    let to_idx = |t: TileCoord| t.z as usize * w + t.x as usize;
    let from_idx = |idx: usize| TileCoord { x: (idx % w) as i32, z: (idx / w) as i32 };
    let is_tile_passable = |t: TileCoord| map.kind_at(t).is_some_and(TerrainKind::passable);

    let start_idx = to_idx(start);
    let goal_idx = to_idx(goal);

    let mut g_cost = vec![u32::MAX; n];
    let mut came_from = vec![usize::MAX; n];
    let mut closed = vec![false; n];
    // Min-heap ordered by (f, h, tile_index) for full cross-machine determinism
    let mut open: BinaryHeap<Reverse<(u32, u32, usize)>> = BinaryHeap::new();

    let start_h = octile(start, goal);
    g_cost[start_idx] = 0;
    open.push(Reverse((start_h, start_h, start_idx)));

    let mut best_idx = start_idx;
    let mut best_h = start_h;
    let mut best_g = 0u32;
    let mut reached_goal = false;

    while let Some(Reverse((_, _, cur_idx))) = open.pop() {
        if closed[cur_idx] {
            continue;
        }
        closed[cur_idx] = true;

        if cur_idx == goal_idx {
            reached_goal = true;
            break;
        }

        let cur = from_idx(cur_idx);
        let cur_g = g_cost[cur_idx];
        let cur_h = octile(cur, goal);
        if (cur_h, cur_g, cur_idx) < (best_h, best_g, best_idx) {
            best_h = cur_h;
            best_g = cur_g;
            best_idx = cur_idx;
        }

        for &(dx, dz, step_cost) in &DIRS {
            let next = TileCoord { x: cur.x + dx, z: cur.z + dz };
            if !is_tile_passable(next) {
                continue;
            }
            // No corner cutting: diagonal moves require both orthogonal neighbors passable
            if dx != 0 && dz != 0 {
                let ortho_a = TileCoord { x: cur.x + dx, z: cur.z };
                let ortho_b = TileCoord { x: cur.x, z: cur.z + dz };
                if !is_tile_passable(ortho_a) || !is_tile_passable(ortho_b) {
                    continue;
                }
            }

            let next_idx = to_idx(next);
            if closed[next_idx] {
                continue;
            }

            let tentative_g = cur_g + step_cost;
            if tentative_g < g_cost[next_idx] {
                g_cost[next_idx] = tentative_g;
                came_from[next_idx] = cur_idx;
                let h = octile(next, goal);
                open.push(Reverse((tentative_g + h, h, next_idx)));
            }
        }
    }

    let end_idx = if reached_goal {
        goal_idx
    } else if best_idx != start_idx {
        best_idx
    } else {
        return None;
    };

    // Reconstruct tile chain from end back to start, then reverse and drop start tile
    let mut chain = Vec::new();
    let mut cur = end_idx;
    while cur != start_idx {
        chain.push(from_idx(cur));
        cur = came_from[cur];
        debug_assert_ne!(cur, usize::MAX);
    }
    chain.reverse();

    let mut waypoints: Vec<Position> = chain.into_iter().map(|t| map.tile_center(t)).collect();
    if reached_goal {
        if let Some(last) = waypoints.last_mut() {
            *last = goal_pos;
        }
    }
    Some(waypoints)
}

fn octile(a: TileCoord, b: TileCoord) -> u32 {
    let dx = a.x.abs_diff(b.x);
    let dz = a.z.abs_diff(b.z);
    10 * (dx + dz) - 6 * dx.min(dz)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::map::generate::test_map;

    #[test]
    fn open_field_ends_at_exact_target() {
        let map = Map::from_tiles(10, 10, vec![TerrainKind::Grass; 100]);
        let from = Position { x: -3.2, z: -2.7 };
        let to = Position { x: 2.8, z: 3.1 };

        let path = find_path(&map, from, to).expect("open field should have a path");
        assert!(!path.is_empty());
        let last = *path.last().unwrap();
        assert_eq!(last.x, to.x);
        assert_eq!(last.z, to.z);
        assert!(path.iter().all(|&p| map.is_passable(p)));
    }

    #[test]
    fn spawn_to_east_of_ridge_routes_through_gap() {
        let map = test_map();
        let from = Position { x: -10.0, z: -8.0 }; // spawn area (tile 6, 8)
        let to = map.tile_center(TileCoord { x: 26, z: 20 }); // east of ridge, beyond the gap

        let path = find_path(&map, from, to).expect("should find path through ridge gap");
        assert!(path.iter().all(|&p| map.is_passable(p)));

        let last = *path.last().unwrap();
        assert_eq!(last.x, to.x);
        assert_eq!(last.z, to.z);

        // Must pass through the ridge gap (z 14..18, around x 14..=16)
        let went_through_gap = path.iter().any(|&p| {
            let t = map.world_to_tile(p).unwrap();
            (14..=16).contains(&t.x) && (14..18).contains(&t.z)
        });
        assert!(went_through_gap, "expected route to pass through ridge gap");
    }

    #[test]
    fn goal_inside_lake_ends_on_shore() {
        let map = test_map();
        let from = Position { x: -10.0, z: -8.0 };
        let lake_center = map.tile_center(TileCoord { x: 23, z: 12 });
        assert_eq!(map.kind_at(TileCoord { x: 23, z: 12 }), Some(TerrainKind::Water));

        let path = find_path(&map, from, lake_center).expect("should route to lake shore");
        assert!(path.iter().all(|&p| map.is_passable(p)));

        let last_tile = map.world_to_tile(*path.last().unwrap()).unwrap();
        assert_eq!(map.kind_at(last_tile), Some(TerrainKind::Sand));
    }

    #[test]
    fn diagonal_rocks_prevent_corner_cutting() {
        // 3x3 map with two diagonal rocks blocking (0,0) from (1,1):
        // . # .
        // # . .
        // . . .
        let mut tiles = vec![TerrainKind::Grass; 9];
        tiles[0 * 3 + 1] = TerrainKind::Rock; // (1, 0)
        tiles[1 * 3 + 0] = TerrainKind::Rock; // (0, 1)
        let map = Map::from_tiles(3, 3, tiles);

        let from = map.tile_center(TileCoord { x: 0, z: 0 });
        let to = map.tile_center(TileCoord { x: 2, z: 2 });
        assert!(
            find_path(&map, from, to).is_none(),
            "path must not squeeze diagonally between two rocks"
        );

        // Also check going around a single rock corner rather than cutting diagonally:
        // . . .
        // . # .
        // . . .
        let mut tiles2 = vec![TerrainKind::Grass; 9];
        tiles2[1 * 3 + 1] = TerrainKind::Rock;
        let map2 = Map::from_tiles(3, 3, tiles2);
        let p = find_path(
            &map2,
            map2.tile_center(TileCoord { x: 0, z: 1 }),
            map2.tile_center(TileCoord { x: 1, z: 0 }),
        )
        .expect("should route around rock corner");
        assert_eq!(p.len(), 2, "must step through (0, 0) instead of cutting across rock corner");
        assert_eq!(map2.world_to_tile(p[0]), Some(TileCoord { x: 0, z: 0 }));
    }

    #[test]
    fn enclosed_goal_returns_closest_reachable_point() {
        // 5x5 map with passable tile (3, 3) completely walled off by rocks:
        // . . . . .
        // . . . . .
        // . . # # #
        // . . # . #
        // . . # # #
        let mut tiles = vec![TerrainKind::Grass; 25];
        for &(x, z) in &[(2, 2), (3, 2), (4, 2), (2, 3), (4, 3), (2, 4), (3, 4), (4, 4)] {
            tiles[z * 5 + x] = TerrainKind::Rock;
        }
        let map = Map::from_tiles(5, 5, tiles);

        let from = map.tile_center(TileCoord { x: 0, z: 0 });
        let goal = map.tile_center(TileCoord { x: 3, z: 3 });

        let path = find_path(&map, from, goal).expect("should approach enclosed goal");
        assert!(path.iter().all(|&p| map.is_passable(p)));
        let end_tile = map.world_to_tile(*path.last().unwrap()).unwrap();
        // Closest reachable tiles outside the wall are at octile distance 20 from (3,3),
        // specifically (3,1) or (1,3).
        assert_eq!(octile(end_tile, TileCoord { x: 3, z: 3 }), 20);
    }

    #[test]
    fn same_call_twice_is_deterministic() {
        let map = test_map();
        let from = Position { x: -10.0, z: -8.0 };
        let to = map.tile_center(TileCoord { x: 28, z: 22 });

        let a = find_path(&map, from, to).expect("first path");
        let b = find_path(&map, from, to).expect("second path");
        assert_eq!(a.len(), b.len());
        for (pa, pb) in a.iter().zip(b.iter()) {
            assert_eq!(pa.x, pb.x);
            assert_eq!(pa.z, pb.z);
        }
    }
}
