use crate::config::TICK_DURATION;
use crate::sim::components::{Facing, Path, Position};
use crate::sim::defs::MAX_UNIT_RADIUS;
use crate::sim::map::Map;
use crate::sim::World;

/// Below this angular error (radians), a turning unit moves at full speed.
const FULL_SPEED_ANGLE: f32 = 0.44; // ~25 degrees
/// At or above this angular error (radians), a turning unit pivots in place before driving.
const PIVOT_ANGLE: f32 = 1.92; // ~110 degrees

/// Speed multiplier in `[0.0, 1.0]` based on how closely a unit faces its desired direction.
pub fn turn_speed_scale(angle_err: f32) -> f32 {
    if angle_err <= FULL_SPEED_ANGLE {
        1.0
    } else if angle_err >= PIVOT_ANGLE {
        0.0
    } else {
        1.0 - (angle_err - FULL_SPEED_ANGLE) / (PIVOT_ANGLE - FULL_SPEED_ANGLE)
    }
}

/// Must run first in tick(): remembers where everything was, for render interpolation.
pub fn snapshot_positions(w: &mut World) {
    for (e, pos) in w.positions.iter() {
        if let Some(prev) = w.prev_positions.get_mut(e) {
            prev.0 = *pos;
        }
    }
}

/// Must run first in tick(): remembers previous facings, for smooth rotation interpolation.
pub fn snapshot_facings(w: &mut World) {
    for (e, facing) in w.facings.iter() {
        if let Some(prev) = w.prev_facings.get_mut(e) {
            prev.0 = *facing;
        }
    }
}

/// Advances `pos` along `path` up to `budget` world units, rotating `facing` toward each
/// segment when `Some((facing, turn_speed))` is supplied. Returns `true` if the path finished.
pub fn advance_along_path(
    map: &Map,
    pos: &mut Position,
    path: &mut Path,
    mut budget: f32,
    radius: f32,
    mut facing: Option<(&mut Facing, f32)>,
) -> bool {
    let mut turn_budget = facing.as_ref().map_or(0.0, |(_, ts)| ts * TICK_DURATION);
    let mut finished = false;

    loop {
        let Some(&wp) = path.waypoints.get(path.next) else {
            finished = true;
            break;
        };

        let dx = wp.x - pos.x;
        let dz = wp.z - pos.z;
        let dist = (dx * dx + dz * dz).sqrt();
        if dist <= 1e-4 {
            *pos = wp;
            path.next += 1;
            continue;
        }

        let scale = if let Some((f, _)) = facing.as_mut() {
            let desired = Facing::from_dir(dx, dz);
            let (next_f, turned, remaining_err) = f.step_toward(desired, turn_budget);
            **f = next_f;
            turn_budget = (turn_budget - turned).max(0.0);
            turn_speed_scale(remaining_err)
        } else {
            1.0
        };

        let step_budget = budget * scale;
        if step_budget <= 1e-6 {
            break; // pivoting in place this tick
        }

        if dist <= step_budget {
            // reach this waypoint and spend the leftover budget on the next one
            *pos = wp;
            budget = (budget - dist / scale).max(0.0);
            path.next += 1;
            continue;
        }

        // partial step toward the waypoint
        let nx = pos.x + dx / dist * step_budget;
        let nz = pos.z + dz / dist * step_budget;

        // safety net from step 4: never end up on an illegal tile
        *pos = map.slide(*pos, Position { x: nx, z: nz });
        break;
    }

    *pos = map.clamp(*pos, radius);
    finished
}

/// Walks every unit along its Path.
pub fn movement(w: &mut World) {
    let mut finished = Vec::new();

    for (e, path) in w.paths.iter_mut() {
        let (Some(pos), Some(speed)) = (w.positions.get_mut(e), w.speeds.get(e)) else {
            continue;
        };
        let radius = w.radii.get(e).map_or(MAX_UNIT_RADIUS, |r| r.0);
        let budget = speed.0 * TICK_DURATION; // distance we may travel this tick
        let facing = w
            .facings
            .get_mut(e)
            .zip(w.turn_speeds.get(e))
            .map(|(f, ts)| (f, ts.0));

        if advance_along_path(&w.map, pos, path, budget, radius, facing) {
            finished.push(e);
        }
    }

    for e in finished {
        w.paths.remove(e);
        w.move_targets.remove(e);
    }
}