use crate::sim::components::{MoveTarget, Path};
use crate::sim::pathfinding::find_path;
use crate::sim::World;

/// Promotes queued waypoints for idle units, then gives every unit with a MoveTarget
/// and no Path a route. If no route exists, the order is dropped so it isn't retried every tick.
pub fn assign_paths(w: &mut World) {
    // 1. Promote next queued waypoint for any unit that finished its current MoveTarget
    let mut promoted = Vec::new();
    let mut empty_queues = Vec::new();
    for (e, queue) in w.move_queues.iter_mut() {
        if w.move_targets.get(e).is_some() {
            continue;
        }
        if let Some(next_dest) = queue.0.pop_front() {
            promoted.push((e, next_dest));
        }
        if queue.0.is_empty() {
            empty_queues.push(e);
        }
    }
    for (e, dest) in promoted {
        w.move_targets.insert(e, MoveTarget(dest));
    }
    for e in empty_queues {
        w.move_queues.remove(e);
    }

    // 2. Collect first: we can't insert into `paths` while iterating `move_targets`
    let mut requests = Vec::new();
    for (e, target) in w.move_targets.iter() {
        if w.paths.get(e).is_some() {
            continue;
        }
        let Some(pos) = w.positions.get(e) else { continue };
        requests.push((e, *pos, target.0));
    }

    for (e, from, to) in requests {
        match find_path(&w.map, from, to) {
            Some(waypoints) => w.paths.insert(e, Path { waypoints, next: 0 }),
            None => {
                w.move_targets.remove(e);
            }
        }
    }
}
