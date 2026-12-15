use crate::sim::components::Path;
use crate::sim::pathfinding::find_path;
use crate::sim::World;

/// Gives every unit that has a MoveTarget but no Path a route.
/// If no route exists, the order is dropped so it isn't retried every tick.
pub fn assign_paths(w: &mut World) {
    // Collect first: we can't insert into `paths` while iterating `move_targets`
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
