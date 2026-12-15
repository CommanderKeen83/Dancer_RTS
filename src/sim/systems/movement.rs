use crate::config::{TICK_DURATION, UNIT_RADIUS};
use crate::sim::components::Position;
use crate::sim::World;

/// Must run first in tick(): remembers where everything was, for render interpolation.
pub fn snapshot_positions(w: &mut World) {
    for (e, pos) in w.positions.iter() {
        if let Some(prev) = w.prev_positions.get_mut(e) {
            prev.0 = *pos;
        }
    }
}

/// Walks every unit along its Path.
pub fn movement(w: &mut World) {
    let mut finished = Vec::new();

    for (e, path) in w.paths.iter_mut() {
        let (Some(pos), Some(speed)) = (w.positions.get_mut(e), w.speeds.get(e)) else {
            continue;
        };
        let mut budget = speed.0 * TICK_DURATION; // distance we may travel this tick

        loop {
            let Some(&wp) = path.waypoints.get(path.next) else {
                finished.push(e); // no waypoints left: arrived
                break;
            };

            let dx = wp.x - pos.x;
            let dz = wp.z - pos.z;
            let dist = (dx * dx + dz * dz).sqrt();

            if dist <= budget {
                // reach this waypoint and spend the leftover budget on the next one
                *pos = wp;
                budget -= dist;
                path.next += 1;
                continue;
            }

            // partial step toward the waypoint
            let nx = pos.x + dx / dist * budget;
            let nz = pos.z + dz / dist * budget;

            // safety net from step 4: never end up on an illegal tile
            if w.map.is_passable(Position { x: nx, z: nz }) {
                pos.x = nx;
                pos.z = nz;
            } else if w.map.is_passable(Position { x: nx, z: pos.z }) {
                pos.x = nx; // slide along X
            } else if w.map.is_passable(Position { x: pos.x, z: nz }) {
                pos.z = nz; // slide along Z
            }
            break;
        }

        *pos = w.map.clamp(*pos, UNIT_RADIUS);
    }

    for e in finished {
        w.paths.remove(e);
        w.move_targets.remove(e);
    }
}