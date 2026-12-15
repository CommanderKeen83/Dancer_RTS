use crate::sim::ecs::Entity;
use crate::sim::World;

/// Deferred death cleanup. Runs last in the tick schedule.
///
/// Gameplay rule: `health.current <= 0` means dead for gameplay, even though the
/// entity still exists until `cleanup` runs. Combat systems must skip units with
/// `current <= 0`.
pub fn cleanup(w: &mut World) {
    let dead: Vec<Entity> = w
        .healths
        .iter()
        .filter(|(_, h)| h.current <= 0)
        .map(|(e, _)| e)
        .collect();
    for e in dead {
        w.despawn(e);
    }
}
