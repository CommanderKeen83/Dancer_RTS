use crate::config::TICK_DURATION;
use crate::sim::components::{Facing, MoveQueue, MoveTarget, Path, Position};
use crate::sim::defs::MAX_UNIT_RADIUS;
use crate::sim::formation::{
    normalize_heading, offset_to_world, slot_offsets, FormationId, SLOT_ARRIVE_EPS,
};
use crate::sim::map::{terrain::TerrainKind, Map, TileCoord};
use crate::sim::pathfinding::find_path;
use crate::sim::systems::movement::{advance_along_path, turn_speed_scale};
use crate::sim::World;

const LOOKAHEAD_DIST: f32 = 3.0;
const MAX_TURN_RATE: f32 = 3.5; // radians per second
const COHESION_FREE_ERR: f32 = 0.6;
const COHESION_FULL_ERR: f32 = 2.5;
const COHESION_MIN_THROTTLE: f32 = 0.25;
const DETOUR_REPATH_DIST: f32 = 1.0;

/// Must run alongside `snapshot_positions` at the start of `tick()`, for smooth path rendering.
pub fn snapshot_anchors(w: &mut World) {
    for group in w.formations.values_mut() {
        group.prev_anchor = group.anchor;
    }
}

/// Advances formation anchors along their routes and steers every member to maintain its slot.
pub fn update_formations(w: &mut World) {
    let ids: Vec<FormationId> = w.formations.keys().copied().collect();
    let mut to_dissolve = Vec::new();

    for fid in ids {
        // 1. Prune dead or immovable members
        let remaining_len = {
            let Some(group) = w.formations.get_mut(&fid) else {
                continue;
            };
            group.members.retain(|m| {
                w.entities.is_alive(m.entity)
                    && w.positions.get(m.entity).is_some()
                    && w.speeds.get(m.entity).is_some()
            });
            group.members.len()
        };

        if remaining_len < 2 {
            to_dissolve.push(fid);
            continue;
        }

        // 2. Promote queued anchor waypoint and build anchor path if needed
        let mut group = w.formations.remove(&fid).unwrap();

        if group.target.is_none() {
            if let Some(next_dest) = group.queue.pop_front() {
                group.target = Some(next_dest);
                group.path = None;
                group.clear_member_detours();
            }
        }

        if let Some(target) = group.target {
            if group.path.is_none() {
                if line_of_sight(&w.map, group.anchor, target) {
                    group.path = Some(Path { waypoints: vec![target], next: 0 });
                } else {
                    match find_path(&w.map, group.anchor, target) {
                        Some(waypoints) => group.path = Some(Path { waypoints, next: 0 }),
                        None => group.target = None,
                    }
                }
            }
        }

        // 3. Formation speed = slowest member's speed
        let v_form = group
            .members
            .iter()
            .filter_map(|m| w.speeds.get(m.entity).map(|s| s.0))
            .fold(f32::INFINITY, f32::min);
        if !v_form.is_finite() || v_form <= 0.0 {
            w.formations.insert(fid, group);
            continue;
        }

        let offsets = slot_offsets(group.kind, group.members.len());

        // 4. Advance anchor & smoothly turn heading when moving along a path
        if group.path.is_some() {
            // Measure how far behind any member is from its current slot
            let mut max_err = 0.0f32;
            for (i, m) in group.members.iter().enumerate() {
                if let Some(&pos) = w.positions.get(m.entity) {
                    let radius = w.radii.get(m.entity).map_or(MAX_UNIT_RADIUS, |r| r.0);
                    let slot = offset_to_world(&w.map, group.anchor, group.heading, offsets[i], radius);
                    let d = dist(pos, slot);
                    if d > max_err {
                        max_err = d;
                    }
                }
            }

            let desired_heading = group
                .path
                .as_ref()
                .map(|p| path_lookahead_heading(group.anchor, p, group.heading))
                .unwrap_or(group.heading);

            group.heading =
                rotate_heading(group.heading, desired_heading, MAX_TURN_RATE * TICK_DURATION);

            let cohesion = if max_err <= COHESION_FREE_ERR {
                1.0
            } else if max_err >= COHESION_FULL_ERR {
                COHESION_MIN_THROTTLE
            } else {
                let t = (max_err - COHESION_FREE_ERR) / (COHESION_FULL_ERR - COHESION_FREE_ERR);
                1.0 - t * (1.0 - COHESION_MIN_THROTTLE)
            };

            let dot =
                (group.heading.0 * desired_heading.0 + group.heading.1 * desired_heading.1).clamp(-1.0, 1.0);
            let turn_throttle = ((dot + 1.0) * 0.5).clamp(0.2, 1.0);

            let budget = v_form * TICK_DURATION * cohesion.min(turn_throttle);
            let mut finished = false;
            if let Some(path) = group.path.as_mut() {
                finished =
                    advance_along_path(&w.map, &mut group.anchor, path, budget, MAX_UNIT_RADIUS, None);
            }
            if finished {
                group.path = None;
                group.target = None;
            }
        }

        let formation_facing = Facing::from_dir(group.heading.0, group.heading.1);

        // 5. Steer every member toward its slot around the updated anchor/heading
        for (i, m) in group.members.iter_mut().enumerate() {
            if group.target.is_none() && m.settled {
                align_facing(w, m.entity, formation_facing);
                continue;
            }
            let (Some(&pos), Some(speed)) = (w.positions.get(m.entity), w.speeds.get(m.entity)) else {
                continue;
            };
            let radius = w.radii.get(m.entity).map_or(MAX_UNIT_RADIUS, |r| r.0);
            let slot = offset_to_world(&w.map, group.anchor, group.heading, offsets[i], radius);
            let d = dist(pos, slot);
            if d <= SLOT_ARRIVE_EPS && group.target.is_none() {
                m.detour = None;
                align_facing(w, m.entity, formation_facing);
                continue;
            }
            if d <= 1e-4 {
                m.detour = None;
                align_facing(w, m.entity, formation_facing);
                continue;
            }

            let budget = speed.0 * TICK_DURATION;
            let mut new_pos = pos;

            if line_of_sight(&w.map, pos, slot) {
                m.detour = None;
                let desired = Facing::from_dir(slot.x - pos.x, slot.z - pos.z);
                let scale = step_entity_facing(w, m.entity, desired);
                let step_budget = budget * scale;
                if step_budget > 1e-6 {
                    if d <= step_budget {
                        new_pos = w.map.slide(pos, slot);
                    } else {
                        let nx = pos.x + (slot.x - pos.x) / d * step_budget;
                        let nz = pos.z + (slot.z - pos.z) / d * step_budget;
                        new_pos = w.map.slide(pos, Position { x: nx, z: nz });
                    }
                    new_pos = w.map.clamp(new_pos, radius);
                }
            } else {
                // Obstacle between unit and its slot: route around it via A*
                let need_path = match &m.detour {
                    None => true,
                    Some(p) => p
                        .waypoints
                        .last()
                        .is_none_or(|&end| dist(end, slot) > DETOUR_REPATH_DIST),
                };
                if need_path {
                    m.detour = find_path(&w.map, pos, slot).map(|waypoints| Path { waypoints, next: 0 });
                }
                if let Some(path) = m.detour.as_mut() {
                    let facing = w
                        .facings
                        .get_mut(m.entity)
                        .zip(w.turn_speeds.get(m.entity))
                        .map(|(f, ts)| (f, ts.0));
                    let done = advance_along_path(&w.map, &mut new_pos, path, budget, radius, facing);
                    if done {
                        m.detour = None;
                    }
                }
            }

            if let Some(p) = w.positions.get_mut(m.entity) {
                *p = new_pos;
            }
        }

        w.formations.insert(fid, group);
    }

    // Dissolve any formations that dropped below 2 members, preserving any in-flight destination
    for fid in to_dissolve {
        if let Some(mut group) = w.formations.remove(&fid) {
            for m in group.members.drain(..) {
                w.formation_members.remove(m.entity);
                if w.entities.is_alive(m.entity) {
                    if let Some(target) = group.target {
                        w.move_targets.insert(m.entity, MoveTarget(target));
                        w.paths.remove(m.entity);
                        if !group.queue.is_empty() {
                            w.move_queues.insert(m.entity, MoveQueue(group.queue.clone()));
                        }
                    }
                }
            }
        }
    }
}

/// Checks if the straight line segment from `from` to `to` stays entirely on passable terrain
/// without cutting diagonally between two impassable corners.
pub fn line_of_sight(map: &Map, from: Position, to: Position) -> bool {
    let d = dist(from, to);
    if d <= 1e-4 {
        return map.is_passable(to);
    }
    let Some(mut prev_tile) = map.world_to_tile(from) else {
        return false;
    };
    let steps = (d / 0.25).ceil().max(1.0) as usize;
    for s in 1..=steps {
        let t = s as f32 / steps as f32;
        let p = Position {
            x: from.x + (to.x - from.x) * t,
            z: from.z + (to.z - from.z) * t,
        };
        if !map.is_passable(p) {
            return false;
        }
        let Some(tile) = map.world_to_tile(p) else {
            return false;
        };
        if tile.x != prev_tile.x && tile.z != prev_tile.z {
            let ortho_a = TileCoord { x: tile.x, z: prev_tile.z };
            let ortho_b = TileCoord { x: prev_tile.x, z: tile.z };
            let pass_a = map.kind_at(ortho_a).is_some_and(TerrainKind::passable);
            let pass_b = map.kind_at(ortho_b).is_some_and(TerrainKind::passable);
            if !pass_a || !pass_b {
                return false;
            }
        }
        prev_tile = tile;
    }
    true
}

fn path_lookahead_heading(anchor: Position, path: &Path, fallback: (f32, f32)) -> (f32, f32) {
    let mut accum = 0.0f32;
    let mut prev = anchor;
    let mut look = anchor;
    for &wp in &path.waypoints[path.next.min(path.waypoints.len())..] {
        let seg = dist(prev, wp);
        if accum + seg >= LOOKAHEAD_DIST && seg > 1e-4 {
            let rem = LOOKAHEAD_DIST - accum;
            let t = (rem / seg).clamp(0.0, 1.0);
            look = Position {
                x: prev.x + (wp.x - prev.x) * t,
                z: prev.z + (wp.z - prev.z) * t,
            };
            return normalize_heading(look.x - anchor.x, look.z - anchor.z, fallback);
        }
        accum += seg;
        prev = wp;
        look = wp;
    }
    normalize_heading(look.x - anchor.x, look.z - anchor.z, fallback)
}

fn rotate_heading(current: (f32, f32), desired: (f32, f32), max_angle: f32) -> (f32, f32) {
    let dot = (current.0 * desired.0 + current.1 * desired.1).clamp(-1.0, 1.0);
    let angle = dot.acos();
    if angle <= max_angle {
        return desired;
    }
    let cross = current.0 * desired.1 - current.1 * desired.0;
    let sign = if cross >= 0.0 { 1.0 } else { -1.0 };
    let (s, c) = (sign * max_angle).sin_cos();
    let nx = current.0 * c - current.1 * s;
    let nz = current.0 * s + current.1 * c;
    normalize_heading(nx, nz, desired)
}

fn align_facing(w: &mut World, e: crate::sim::ecs::Entity, desired: Facing) {
    if w.weapons.get(e).is_some_and(|wpn| wpn.engaged) {
        return;
    }
    if let (Some(facing), Some(ts)) = (w.facings.get_mut(e), w.turn_speeds.get(e)) {
        let (next, _, _) = facing.step_toward(desired, ts.0 * TICK_DURATION);
        *facing = next;
    }
}

fn step_entity_facing(w: &mut World, e: crate::sim::ecs::Entity, desired: Facing) -> f32 {
    if let (Some(facing), Some(ts)) = (w.facings.get_mut(e), w.turn_speeds.get(e)) {
        let (next, _, rem) = facing.step_toward(desired, ts.0 * TICK_DURATION);
        *facing = next;
        turn_speed_scale(rem)
    } else {
        1.0
    }
}

fn dist(a: Position, b: Position) -> f32 {
    let dx = b.x - a.x;
    let dz = b.z - a.z;
    (dx * dx + dz * dz).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::commands::Command;
    use crate::sim::defs::UnitKind;
    use crate::sim::ecs::Entity;
    use crate::sim::formation::{selection_formation, FormationKind};
    use crate::sim::Sim;

    fn empty_sim() -> Sim {
        let mut sim = Sim::new();
        let all: Vec<Entity> = sim.world.positions.iter().map(|(e, _)| e).collect();
        for e in all {
            sim.world.despawn(e);
        }
        sim
    }

    fn max_slot_error(world: &World, fid: FormationId) -> f32 {
        let group = world.formations.get(&fid).expect("formation should exist");
        group
            .members
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let pos = *world.positions.get(m.entity).unwrap();
                let radius = world.radii.get(m.entity).map_or(MAX_UNIT_RADIUS, |r| r.0);
                let slot = group.slot_world_pos(&world.map, i, radius);
                dist(pos, slot)
            })
            .fold(0.0f32, f32::max)
    }

    #[test]
    fn set_formation_arranges_units_into_wedge_with_strongest_at_tip() {
        let mut sim = empty_sim();
        let scout = sim.world.spawn_unit(UnitKind::Scout, Position { x: -12.0, z: -9.0 }, 0);
        let med = sim.world.spawn_unit(UnitKind::Transporter, Position { x: -8.0, z: -7.0 }, 0);
        let heavy = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -11.0, z: -5.0 }, 0);

        sim.push_command(Command::SetFormation {
            units: vec![scout, med, heavy],
            kind: FormationKind::Wedge,
        });

        for _ in 0..200 {
            sim.tick();
        }

        let fid = *sim.world.formation_members.get(heavy).expect("heavy in formation");
        let group = sim.world.formations.get(&fid).unwrap();
        assert_eq!(group.kind, FormationKind::Wedge);
        assert_eq!(group.members[0].entity, heavy, "heaviest unit should lead the wedge");
        assert!(
            max_slot_error(&sim.world, fid) < 0.05,
            "all units should settle into wedge slots"
        );
    }

    #[test]
    fn formation_maintains_shape_and_matches_speed_while_moving() {
        let mut sim = empty_sim();
        let scout = sim.world.spawn_unit(UnitKind::Scout, Position { x: -11.0, z: -9.0 }, 0);
        let heavy = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -11.0, z: -7.5 }, 0);

        sim.push_command(Command::SetFormation {
            units: vec![scout, heavy],
            kind: FormationKind::Line,
        });
        for _ in 0..100 {
            sim.tick();
        }

        let fid = *sim.world.formation_members.get(scout).unwrap();
        assert!(max_slot_error(&sim.world, fid) < 0.05);

        let target = Position { x: -3.0, z: -8.25 };
        sim.push_command(Command::Move {
            units: vec![scout, heavy],
            target,
            append: false,
        });

        for tick in 0..250 {
            sim.tick();
            let ps = *sim.world.positions.get(scout).unwrap();
            let ph = *sim.world.positions.get(heavy).unwrap();
            assert!(sim.world.map.is_passable(ps));
            assert!(sim.world.map.is_passable(ph));
            let err = max_slot_error(&sim.world, fid);
            assert!(
                err < 0.2,
                "tick {tick}: formation broke during traversal (err={err}, scout=({},{}), heavy=({},{}))",
                ps.x, ps.z, ph.x, ph.z
            );
        }

        let group = sim.world.formations.get(&fid).unwrap();
        assert!(group.target.is_none(), "formation should have arrived");
        assert!(dist(group.anchor, target) < 0.05);
        assert!(max_slot_error(&sim.world, fid) < 0.05);
    }

    #[test]
    fn subset_of_formation_maintains_formation_while_rest_remains_formed() {
        let mut sim = empty_sim();
        let a = sim.world.spawn_unit(UnitKind::Scout, Position { x: -11.0, z: -10.0 }, 0);
        let b = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -11.0, z: -8.5 }, 0);
        let c = sim.world.spawn_unit(UnitKind::Scout, Position { x: -11.0, z: -7.0 }, 0);
        let d = sim.world.spawn_unit(UnitKind::Transporter, Position { x: -11.0, z: -5.5 }, 0);

        sim.push_command(Command::SetFormation {
            units: vec![a, b, c, d],
            kind: FormationKind::Column,
        });
        for _ in 0..150 {
            sim.tick();
        }

        assert_eq!(selection_formation(&[a, b], &sim.world), Some(FormationKind::Column));
        let orig_c = *sim.world.positions.get(c).unwrap();
        let orig_d = *sim.world.positions.get(d).unwrap();

        // Move only subset [a, b]
        let subset_target = Position { x: -5.0, z: -9.0 };
        sim.push_command(Command::Move {
            units: vec![a, b],
            target: subset_target,
            append: false,
        });
        for _ in 0..250 {
            sim.tick();
        }

        // [a, b] split into their own Column formation and arrived in formation
        let fid_ab = *sim.world.formation_members.get(a).expect("a still in formation");
        assert_eq!(sim.world.formation_members.get(b), Some(&fid_ab));
        let group_ab = sim.world.formations.get(&fid_ab).unwrap();
        assert_eq!(group_ab.kind, FormationKind::Column);
        assert_eq!(group_ab.members.len(), 2);
        assert!(group_ab.target.is_none());
        assert!(dist(group_ab.anchor, subset_target) < 0.05);
        assert!(max_slot_error(&sim.world, fid_ab) < 0.05);

        // [c, d] remain in their Column formation near their original positions
        let fid_cd = *sim.world.formation_members.get(c).expect("c still in formation");
        assert_ne!(fid_ab, fid_cd);
        assert_eq!(sim.world.formation_members.get(d), Some(&fid_cd));
        assert_eq!(sim.world.formations.get(&fid_cd).unwrap().kind, FormationKind::Column);
        let new_c = *sim.world.positions.get(c).unwrap();
        let new_d = *sim.world.positions.get(d).unwrap();
        assert!(dist(orig_c, new_c) < 2.0 && dist(orig_d, new_d) < 2.0);
    }

    #[test]
    fn deactivating_formation_restores_normal_independent_traversal() {
        let mut sim = empty_sim();
        let scout = sim.world.spawn_unit(UnitKind::Scout, Position { x: -12.0, z: -9.0 }, 0);
        let heavy = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -12.0, z: -7.5 }, 0);

        sim.push_command(Command::SetFormation {
            units: vec![scout, heavy],
            kind: FormationKind::Line,
        });
        for _ in 0..80 {
            sim.tick();
        }
        assert_eq!(selection_formation(&[scout, heavy], &sim.world), Some(FormationKind::Line));

        // Deactivate formation
        sim.push_command(Command::ClearFormation { units: vec![scout, heavy] });
        sim.tick();
        assert_eq!(selection_formation(&[scout, heavy], &sim.world), None);
        assert!(sim.world.formations.is_empty());

        // Move East: Scout (5.0) should race far ahead of HeavyTank (1.6)
        sim.push_command(Command::Move {
            units: vec![scout, heavy],
            target: Position { x: -3.0, z: -8.25 },
            append: false,
        });
        for _ in 0..30 {
            sim.tick();
        }
        let ps = *sim.world.positions.get(scout).unwrap();
        let ph = *sim.world.positions.get(heavy).unwrap();
        assert!(
            ps.x - ph.x > 3.0,
            "scout should outpace heavy tank after deactivating formation (scout.x={}, heavy.x={})",
            ps.x,
            ph.x
        );
    }

    #[test]
    fn deactivating_formation_mid_march_breaks_formation_and_finishes_normally() {
        let mut sim = empty_sim();
        let scout = sim.world.spawn_unit(UnitKind::Scout, Position { x: -12.0, z: -9.0 }, 0);
        let heavy = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -12.0, z: -7.5 }, 0);

        sim.push_command(Command::SetFormation {
            units: vec![scout, heavy],
            kind: FormationKind::Line,
        });
        for _ in 0..60 {
            sim.tick();
        }

        let target = Position { x: -3.0, z: -8.25 };
        sim.push_command(Command::Move {
            units: vec![scout, heavy],
            target,
            append: false,
        });
        for _ in 0..15 {
            sim.tick();
        }

        // Deactivate mid-march
        sim.push_command(Command::ClearFormation { units: vec![scout, heavy] });
        for _ in 0..30 {
            sim.tick();
        }

        let ps = *sim.world.positions.get(scout).unwrap();
        let ph = *sim.world.positions.get(heavy).unwrap();
        assert!(sim.world.formations.is_empty());
        assert!(
            ps.x - ph.x > 2.5,
            "scout should immediately speed ahead after mid-march deactivation"
        );

        for _ in 0..200 {
            sim.tick();
        }
        assert!(sim.world.move_targets.get(scout).is_none());
        assert!(sim.world.move_targets.get(heavy).is_none());
    }

    #[test]
    fn full_player_army_traverses_ridge_gap_in_formation_legally() {
        for kind in [FormationKind::Line, FormationKind::Wedge, FormationKind::Column] {
            let mut sim = Sim::new();
            sim.world.map = crate::sim::map::generate::test_map();
            // Pure formation traversal test: remove enemy units so combat doesn't interrupt marching
            let enemies: Vec<Entity> = sim
                .world
                .owners
                .iter()
                .filter(|(_, o)| o.0 != 0)
                .map(|(e, _)| e)
                .collect();
            for e in enemies {
                sim.world.despawn(e);
            }
            let player_units: Vec<Entity> = sim
                .world
                .owners
                .iter()
                .filter(|(_, o)| o.0 == 0)
                .map(|(e, _)| e)
                .collect();
            assert_eq!(player_units.len(), 11);

            sim.push_command(Command::SetFormation { units: player_units.clone(), kind });
            let goal = Position { x: 8.5, z: 5.5 };
            sim.push_command(Command::Move { units: player_units.clone(), target: goal, append: false });

            for tick in 0..1800 {
                sim.tick();
                for &e in &player_units {
                    let p = *sim.world.positions.get(e).unwrap();
                    assert!(
                        sim.world.map.is_passable(p),
                        "{kind:?} tick {tick}: unit entered illegal tile ({}, {})",
                        p.x,
                        p.z
                    );
                }
            }

            let fid = *sim.world.formation_members.get(player_units[0]).unwrap();
            let group = sim.world.formations.get(&fid).unwrap();
            assert!(group.target.is_none(), "{kind:?}: army should arrive east of ridge");
            assert!(dist(group.anchor, goal) < 0.1, "{kind:?}: anchor should reach goal");
            assert!(
                max_slot_error(&sim.world, fid) < 0.25,
                "{kind:?}: army should reform cleanly after passing ridge gap (err={})",
                max_slot_error(&sim.world, fid)
            );
        }
    }

    #[test]
    fn formation_shift_queues_waypoints_and_switches_kind_mid_march() {
        let mut sim = empty_sim();
        let a = sim.world.spawn_unit(UnitKind::Scout, Position { x: -11.0, z: -9.0 }, 0);
        let b = sim.world.spawn_unit(UnitKind::Scout, Position { x: -11.0, z: -7.5 }, 0);
        let c = sim.world.spawn_unit(UnitKind::Scout, Position { x: -11.0, z: -6.0 }, 0);
        let units = vec![a, b, c];

        sim.push_command(Command::SetFormation { units: units.clone(), kind: FormationKind::Line });
        let wp1 = Position { x: -6.0, z: -7.5 };
        let wp2 = Position { x: -6.0, z: -3.5 };
        sim.push_command(Command::Move { units: units.clone(), target: wp1, append: true });
        sim.push_command(Command::Move { units: units.clone(), target: wp2, append: true });

        // Switch from Line to Wedge mid-march and ensure waypoints are preserved
        for _ in 0..10 {
            sim.tick();
        }
        sim.push_command(Command::SetFormation { units: units.clone(), kind: FormationKind::Wedge });

        let mut passed_wp1 = false;
        for _ in 0..300 {
            sim.tick();
            let fid = *sim.world.formation_members.get(a).unwrap();
            let anchor = sim.world.formations.get(&fid).unwrap().anchor;
            if dist(anchor, wp1) < 0.5 {
                passed_wp1 = true;
            }
        }

        let fid = *sim.world.formation_members.get(a).unwrap();
        let group = sim.world.formations.get(&fid).unwrap();
        assert_eq!(group.kind, FormationKind::Wedge);
        assert!(passed_wp1, "formation should visit queued waypoint 1 first");
        assert!(group.target.is_none());
        assert!(dist(group.anchor, wp2) < 0.1);
        assert!(max_slot_error(&sim.world, fid) < 0.05);
    }

    #[test]
    fn killing_formation_members_prunes_and_dissolves_singleton() {
        let mut sim = empty_sim();
        let a = sim.world.spawn_unit(UnitKind::Scout, Position { x: -11.0, z: -9.0 }, 0);
        let b = sim.world.spawn_unit(UnitKind::Scout, Position { x: -11.0, z: -7.5 }, 0);
        let c = sim.world.spawn_unit(UnitKind::Scout, Position { x: -11.0, z: -6.0 }, 0);

        sim.push_command(Command::SetFormation { units: vec![a, b, c], kind: FormationKind::Wedge });
        sim.tick();
        assert_eq!(sim.world.formations.len(), 1);

        sim.push_command(Command::DebugDamage { units: vec![a], amount: 1000 });
        sim.tick();
        assert_eq!(sim.world.formations.len(), 1);
        assert_eq!(sim.world.formations.values().next().unwrap().members.len(), 2);

        sim.push_command(Command::DebugDamage { units: vec![b], amount: 1000 });
        sim.tick();
        assert!(sim.world.formations.is_empty(), "1-unit formation should dissolve");
        assert!(sim.world.formation_members.get(c).is_none());
    }

    #[test]
    fn tanks_in_formation_face_march_direction_and_align_on_arrival() {
        let mut sim = empty_sim();
        let light = sim.world.spawn_unit(UnitKind::LightTank, Position { x: -11.0, z: -9.0 }, 0);
        let med = sim.world.spawn_unit(UnitKind::Transporter, Position { x: -9.5, z: -9.0 }, 0);
        let heavy = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -8.0, z: -9.0 }, 0);
        let units = vec![light, med, heavy];

        sim.push_command(Command::SetFormation { units: units.clone(), kind: FormationKind::Line });
        sim.push_command(Command::Move {
            units: units.clone(),
            target: Position { x: -9.5, z: -4.0 }, // due South (+Z)
            append: false,
        });

        for _ in 0..300 {
            sim.tick();
        }

        let expected_south = Facing::from_dir(0.0, 1.0);
        for &e in &units {
            let f = *sim.world.facings.get(e).expect("tank has facing");
            assert!(
                f.shortest_diff(expected_south).abs() < 0.05,
                "tank {e:?} should face South after marching South in formation, got {}",
                f.0
            );
        }
    }
}

