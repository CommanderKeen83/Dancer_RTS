use crate::config::*;
use crate::sim::components::Position;
use crate::sim::defs::MAX_UNIT_RADIUS;
use crate::sim::ecs::Entity;
use crate::sim::spatial::SpatialHash;
use crate::sim::World;

pub fn separation(w: &mut World) {
    // Phase 1: read-only. Everything is computed from the same snapshot of positions.
    // Static buildings block tiles directly on the map grid (enforced by pathfinding & map.slide).
    let hash = SpatialHash::build(
        &w.map,
        SEPARATION_CELL,
        w.positions
            .iter()
            .filter(|&(e, _)| w.buildings.get(e).is_none())
            .map(|(e, p)| (e, *p)),
    );

    let mut pushes: Vec<(Entity, f32, f32)> = Vec::new();
    let mut settled: Vec<Entity> = Vec::new();
    let mut formation_settled: Vec<Entity> = Vec::new();

    for (e, pos) in w.positions.iter() {
        if w.buildings.get(e).is_some() {
            continue;
        }
        let moving = w.is_unit_moving(e);
        let idle_slot = w.formation_idle_slot(e);
        let ra = w.radii.get(e).map_or(MAX_UNIT_RADIUS, |r| r.0);
        let (mut px, mut pz) = (0.0f32, 0.0f32);
        let mut bumped_idle = false;
        let mut slot_blocked = false;

        hash.query(*pos, ra + MAX_UNIT_RADIUS, |other, opos| {
            if other == e {
                return;
            }
            let rb = w.radii.get(other).map_or(MAX_UNIT_RADIUS, |r| r.0);
            let min_dist = ra + rb;
            let dx = pos.x - opos.x;
            let dz = pos.z - opos.z;
            let d2 = dx * dx + dz * dz;
            if d2 >= min_dist * min_dist {
                return;
            }

            // Direction away from the neighbor. On an exact overlap, the entity index breaks the tie.
            let (nx, nz, dist) = if d2 > 1e-8 {
                let d = d2.sqrt();
                (dx / d, dz / d, d)
            } else if e.index < other.index {
                (1.0, 0.0, 0.0)
            } else {
                (-1.0, 0.0, 0.0)
            };

            let overlap = min_dist - dist;
            px += nx * overlap;
            pz += nz * overlap;

            if moving && !w.is_unit_moving(other) {
                bumped_idle = true;
                if let Some(slot) = idle_slot {
                    let sdx = opos.x - slot.x;
                    let sdz = opos.z - slot.z;
                    if sdx * sdx + sdz * sdz < min_dist * min_dist {
                        slot_blocked = true;
                    }
                }
            }
        });

        // Close to the destination and blocked by a standing unit: good enough, stop here
        if moving && bumped_idle {
            if let Some(target) = w.move_targets.get(e) {
                let tx = target.0.x - pos.x;
                let tz = target.0.z - pos.z;
                if tx * tx + tz * tz <= ARRIVAL_RADIUS * ARRIVAL_RADIUS {
                    settled.push(e);
                    continue;
                }
            } else if slot_blocked {
                if let Some(slot) = idle_slot {
                    let tx = slot.x - pos.x;
                    let tz = slot.z - pos.z;
                    if tx * tx + tz * tz <= ARRIVAL_RADIUS * ARRIVAL_RADIUS {
                        formation_settled.push(e);
                        continue;
                    }
                }
            }
        }

        let mobility = if !w.can_move(e) {
            0.0
        } else if moving {
            MOVING_YIELD
        } else {
            1.0
        };
        let mut sx = px * SEPARATION_STRENGTH * mobility;
        let mut sz = pz * SEPARATION_STRENGTH * mobility;

        let len = (sx * sx + sz * sz).sqrt();
        if len > MAX_PUSH_PER_TICK {
            let k = MAX_PUSH_PER_TICK / len;
            sx *= k;
            sz *= k;
        }
        if len > 0.0 {
            pushes.push((e, sx, sz));
        }
    }

    // Phase 2: apply. Pushes can never enter an illegal tile or leave the map.
    for (e, dx, dz) in pushes {
        let radius = w.radii.get(e).map_or(MAX_UNIT_RADIUS, |r| r.0);
        if let Some(pos) = w.positions.get_mut(e) {
            let wanted = w.map.clamp(Position { x: pos.x + dx, z: pos.z + dz }, radius);
            *pos = w.map.slide(*pos, wanted);
        }
    }
    for e in settled {
        w.paths.remove(e);
        w.move_targets.remove(e);
    }
    for e in formation_settled {
        w.settle_formation_member(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::components::{MoveTarget, Position};
    use crate::sim::defs::UnitKind;
    use crate::sim::systems::{movement, routing};

    fn dist(w: &World, a: Entity, b: Entity) -> f32 {
        let (pa, pb) = (w.positions.get(a).unwrap(), w.positions.get(b).unwrap());
        ((pa.x - pb.x).powi(2) + (pa.z - pb.z).powi(2)).sqrt()
    }

    #[test]
    fn stacked_units_are_pushed_apart() {
        let mut w = World::new();
        let p = Position { x: -10.0, z: -8.0 }; // spawn area, grass
        let a = w.spawn_unit(UnitKind::Transporter, p, 0);
        let b = w.spawn_unit(UnitKind::Transporter, p, 0);
        let min_dist = UnitKind::Transporter.def().radius * 2.0;

        for _ in 0..60 {
            separation(&mut w);
        }
        assert!(dist(&w, a, b) >= min_dist * 0.95);
        assert!(w.map.is_passable(*w.positions.get(a).unwrap()));
        assert!(w.map.is_passable(*w.positions.get(b).unwrap()));
    }

    #[test]
    fn walker_stops_early_when_blocked_near_its_target() {
        let mut w = World::new();
        let standing = w.spawn_unit(UnitKind::Transporter, Position { x: -10.0, z: -8.0 }, 0);
        let walker = w.spawn_unit(UnitKind::Transporter, Position { x: -13.0, z: -8.0 }, 0);
        w.move_targets.insert(walker, MoveTarget(Position { x: -10.0, z: -8.0 }));

        for _ in 0..200 {
            routing::assign_paths(&mut w);
            movement::movement(&mut w);
            separation(&mut w);
        }
        assert!(w.move_targets.get(walker).is_none(), "walker should have settled");
        assert!(dist(&w, standing, walker) > 0.5, "walker should not sit on the standing unit");
    }

    #[test]
    fn separation_uses_per_unit_radii() {
        let mut w = World::new();
        let p = Position { x: -10.0, z: -8.0 };
        let scout = w.spawn_unit(UnitKind::Scout, p, 0);
        let tank = w.spawn_unit(UnitKind::Transporter, p, 0);
        let expected = UnitKind::Scout.def().radius + UnitKind::Transporter.def().radius; // 0.35 + 0.5 = 0.85

        for _ in 0..60 {
            separation(&mut w);
        }
        let d = dist(&w, scout, tank);
        assert!(
            d >= expected * 0.95 && d <= expected + 0.05,
            "expected Scout+MediumTank to settle near {expected}, got {d}"
        );
    }

    #[test]
    fn separation_does_not_rotate_idle_tanks() {
        let mut w = World::new();
        let p = Position { x: -10.0, z: -8.0 };
        let a = w.spawn_unit(UnitKind::Transporter, p, 0);
        let b = w.spawn_unit(UnitKind::HeavyTank, p, 0);
        let fa_before = *w.facings.get(a).unwrap();
        let fb_before = *w.facings.get(b).unwrap();

        for _ in 0..30 {
            separation(&mut w);
        }

        assert_eq!(*w.facings.get(a).unwrap(), fa_before);
        assert_eq!(*w.facings.get(b).unwrap(), fb_before);
    }
}
