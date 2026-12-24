use std::collections::{BTreeMap, VecDeque};

use super::components::{AnchorPhase, AttackTarget, MountTarget, MoveQueue, MoveTarget, Position};
use super::defs::{BuildingKind, BuildingUpgrade, UnitKind, MAX_UNIT_RADIUS};
use super::ecs::Entity;
use super::formation::{
    compute_centroid, normalize_heading, order_members_for_formation, selection_formation,
    FormationGroup, FormationId, FormationKind, MemberState, DEFAULT_HEADING, FORMATION_SPACING,
};
use super::map::TileCoord;
use super::World;

pub enum Command {
    Move { units: Vec<Entity>, target: Position, append: bool },
    AttackUnit { units: Vec<Entity>, target: Entity },
    AttackGround { units: Vec<Entity>, target: Position },
    CancelAttack { units: Vec<Entity> },
    SetAutoAttack { units: Vec<Entity>, enabled: bool },
    Anchor { units: Vec<Entity> },
    Detach { units: Vec<Entity> },
    MountScout { units: Vec<Entity>, scout: Entity },
    DismountScout { units: Vec<Entity> },
    SetFormation { units: Vec<Entity>, kind: FormationKind },
    ClearFormation { units: Vec<Entity> },
    PlaceBuilding { kind: BuildingKind, origin: TileCoord, owner: u8 },
    UpgradeBuilding { units: Vec<Entity>, upgrade: BuildingUpgrade },
    SetRallyPoint { buildings: Vec<Entity>, target: Position },
    ProduceUnit { buildings: Vec<Entity>, kind: UnitKind },
    Extract { units: Vec<Entity> },
    DebugDamage { units: Vec<Entity>, amount: i32 },
}

pub fn apply(w: &mut World, commands: Vec<Command>) {
    for command in commands {
        match command {
            Command::Move { units, target, append } => order_move(w, &units, target, append),
            Command::AttackUnit { units, target } => order_attack_unit(w, &units, target),
            Command::AttackGround { units, target } => order_attack_ground(w, &units, target),
            Command::CancelAttack { units } => order_cancel_attack(w, &units),
            Command::SetAutoAttack { units, enabled } => order_set_auto_attack(w, &units, enabled),
            Command::Anchor { units } => order_anchor(w, &units),
            Command::Detach { units } => order_detach(w, &units),
            Command::MountScout { units, scout } => order_mount_scout(w, &units, scout),
            Command::DismountScout { units } => order_dismount_scout(w, &units),
            Command::SetFormation { units, kind } => set_formation(w, &units, kind),
            Command::ClearFormation { units } => clear_formation(w, &units),
            Command::PlaceBuilding { kind, origin, owner } => {
                w.spawn_building(kind, origin, owner);
            }
            Command::UpgradeBuilding { units, upgrade } => {
                for e in units {
                    w.start_upgrade(e, upgrade);
                }
            }
            Command::SetRallyPoint { buildings, target } => {
                for e in buildings {
                    w.set_rally_point(e, target);
                }
            }
            Command::ProduceUnit { buildings, kind } => {
                w.queue_unit_production(&buildings, kind);
            }
            Command::Extract { units } => order_extract(w, &units),
            Command::DebugDamage { units, amount } => apply_debug_damage(w, &units, amount),
        }
    }
}

fn collect_movers(w: &World, units: &[Entity]) -> Vec<Entity> {
    let mut movers = Vec::with_capacity(units.len());
    for &e in units {
        if w.entities.is_alive(e) && w.can_move(e) && !movers.contains(&e) {
            movers.push(e);
        }
    }
    movers
}

fn set_formation(w: &mut World, units: &[Entity], kind: FormationKind) {
    let movers = collect_movers(w, units);
    if movers.len() < 2 {
        return;
    }

    let anchor = compute_centroid(w, &movers);

    // Preserve active movement objective if all units already shared a formation or had MoveTargets
    let shared_old_fid = w
        .formation_members
        .get(movers[0])
        .copied()
        .filter(|&fid| movers.iter().all(|&e| w.formation_members.get(e) == Some(&fid)));

    let (heading, target, queue) = if let Some(old_fid) = shared_old_fid {
        if let Some(old) = w.formations.get(&old_fid) {
            (old.heading, old.target, old.queue.clone())
        } else {
            (DEFAULT_HEADING, None, VecDeque::new())
        }
    } else if movers.iter().all(|&e| w.move_targets.get(e).is_some()) {
        let (mut sx, mut sz) = (0.0f32, 0.0f32);
        for &e in &movers {
            let t = w.move_targets.get(e).unwrap().0;
            sx += t.x;
            sz += t.z;
        }
        let inv = 1.0 / movers.len() as f32;
        let avg = Position { x: sx * inv, z: sz * inv };
        let clamped = w.map.clamp(avg, MAX_UNIT_RADIUS);
        let dest = w.map.nearest_passable(clamped);
        let heading = dest.map_or(DEFAULT_HEADING, |d| {
            normalize_heading(d.x - anchor.x, d.z - anchor.z, DEFAULT_HEADING)
        });

        let mut q = VecDeque::new();
        let q_len = w.move_queues.get(movers[0]).map_or(0, |mq| mq.0.len());
        if q_len > 0 && movers.iter().all(|&e| w.move_queues.get(e).map_or(0, |mq| mq.0.len()) == q_len) {
            for idx in 0..q_len {
                let (mut qx, mut qz) = (0.0f32, 0.0f32);
                for &e in &movers {
                    let wp = w.move_queues.get(e).unwrap().0[idx];
                    qx += wp.x;
                    qz += wp.z;
                }
                let raw = Position { x: qx * inv, z: qz * inv };
                if let Some(wp) = w.map.nearest_passable(w.map.clamp(raw, MAX_UNIT_RADIUS)) {
                    q.push_back(wp);
                }
            }
        }
        (heading, dest, q)
    } else {
        (DEFAULT_HEADING, None, VecDeque::new())
    };

    for &e in &movers {
        w.detach_from_formation(e);
        w.mount_targets.remove(e);
        w.move_targets.remove(e);
        w.move_queues.remove(e);
        w.paths.remove(e);
    }

    let ordered = order_members_for_formation(w, &movers, kind, anchor, heading);
    let fid = w.alloc_formation_id();
    let members = ordered
        .iter()
        .copied()
        .map(|entity| MemberState { entity, detour: None, settled: false })
        .collect();
    for &e in &ordered {
        w.formation_members.insert(e, fid);
    }
    w.formations.insert(
        fid,
        FormationGroup {
            kind,
            members,
            anchor,
            prev_anchor: anchor,
            heading,
            target,
            queue,
            path: None,
        },
    );
}

fn clear_formation(w: &mut World, units: &[Entity]) {
    let mut unique = Vec::with_capacity(units.len());
    for &e in units {
        if w.entities.is_alive(e) && !unique.contains(&e) {
            unique.push(e);
        }
    }

    // Remember any in-flight destinations so mid-march deactivation continues traversing normally
    let mut in_flight: BTreeMap<FormationId, (Vec<Entity>, Position, VecDeque<Position>)> =
        BTreeMap::new();
    for &e in &unique {
        if let Some(&fid) = w.formation_members.get(e) {
            if let Some(group) = w.formations.get(&fid) {
                if let Some(target) = group.target {
                    in_flight
                        .entry(fid)
                        .or_insert_with(|| (Vec::new(), target, group.queue.clone()))
                        .0
                        .push(e);
                }
            }
        }
    }

    for &e in &unique {
        w.detach_from_formation(e);
    }

    for (_, (detached, target, queue)) in in_flight {
        let movers = collect_movers(w, &detached);
        if movers.is_empty() {
            continue;
        }
        order_move_normal(w, &movers, target, false);
        for wp in queue {
            order_move_normal(w, &movers, wp, true);
        }
    }
}

fn order_move(w: &mut World, units: &[Entity], target: Position, append: bool) {
    let movers = collect_movers(w, units);
    if movers.is_empty() {
        return;
    }

    // Explicit Move overrides any active AttackTarget or MountTarget
    for &e in &movers {
        w.attack_targets.remove(e);
        w.mount_targets.remove(e);
    }

    // If multiple units are selected and all share the same FormationKind, maintain that formation
    if let Some(kind) = selection_formation(&movers, w) {
        let clamped = w.map.clamp(target, MAX_UNIT_RADIUS);
        let Some(dest) = w.map.nearest_passable(clamped) else {
            return;
        };

        let exact_group = w.formation_members.get(movers[0]).copied().filter(|&fid| {
            w.formations.get(&fid).is_some_and(|g| {
                g.members.len() == movers.len()
                    && movers.iter().all(|&e| w.formation_members.get(e) == Some(&fid))
            })
        });

        if let Some(fid) = exact_group {
            if let Some(group) = w.formations.get_mut(&fid) {
                if append && group.target.is_some() {
                    group.queue.push_back(dest);
                } else {
                    group.target = Some(dest);
                    group.queue.clear();
                    group.path = None;
                    group.clear_member_detours();
                }
            }
            return;
        }

        // Subset of a formation (or merging groups of the same FormationKind):
        // split off into a dedicated formation group of the same kind.
        for &e in &movers {
            w.detach_from_formation(e);
            w.move_targets.remove(e);
            w.move_queues.remove(e);
            w.paths.remove(e);
        }
        let anchor = compute_centroid(w, &movers);
        let heading = normalize_heading(dest.x - anchor.x, dest.z - anchor.z, DEFAULT_HEADING);
        let ordered = order_members_for_formation(w, &movers, kind, anchor, heading);
        let fid = w.alloc_formation_id();
        let members = ordered
            .iter()
            .copied()
            .map(|entity| MemberState { entity, detour: None, settled: false })
            .collect();
        for &e in &ordered {
            w.formation_members.insert(e, fid);
        }
        w.formations.insert(
            fid,
            FormationGroup {
                kind,
                members,
                anchor,
                prev_anchor: anchor,
                heading,
                target: Some(dest),
                queue: VecDeque::new(),
                path: None,
            },
        );
        return;
    }

    // Normal unformed movement: detach any units that were part of a formation first
    for &e in &movers {
        w.detach_from_formation(e);
    }
    order_move_normal(w, &movers, target, append);
}

fn order_attack_unit(w: &mut World, units: &[Entity], target: Entity) {
    if !w.entities.is_alive(target)
        || w.positions.get(target).is_none()
        || w.is_entity_in_armistice_zone(target)
    {
        return;
    }

    for &e in units {
        if e == target || !w.entities.is_alive(e) || !w.can_fire(e) {
            continue;
        }
        w.detach_from_formation(e);
        w.mount_targets.remove(e);
        w.move_queues.remove(e);
        w.move_targets.remove(e);
        w.paths.remove(e);
        w.attack_targets.insert(e, AttackTarget::Unit(target));
    }
}

fn order_attack_ground(w: &mut World, units: &[Entity], target: Position) {
    let dest = w.map.clamp(target, 0.0);
    if w.is_in_armistice_zone(dest) {
        return;
    }
    for &e in units {
        if !w.entities.is_alive(e) || !w.can_fire(e) {
            continue;
        }
        w.detach_from_formation(e);
        w.mount_targets.remove(e);
        w.move_queues.remove(e);
        w.move_targets.remove(e);
        w.paths.remove(e);
        w.attack_targets.insert(e, AttackTarget::Ground(dest));
    }
}

fn order_cancel_attack(w: &mut World, units: &[Entity]) {
    for &e in units {
        if !w.entities.is_alive(e) {
            continue;
        }
        if w.attack_targets.remove(e).is_some() {
            w.move_targets.remove(e);
            w.move_queues.remove(e);
            w.paths.remove(e);
        }
    }
}

fn order_set_auto_attack(w: &mut World, units: &[Entity], enabled: bool) {
    for &e in units {
        if !w.entities.is_alive(e) {
            continue;
        }
        if let Some(wpn) = w.weapons.get_mut(e) {
            wpn.auto_attack = enabled;
            if !enabled {
                wpn.retaliate_ticks = 0;
            }
        }
    }
}

fn order_anchor(w: &mut World, units: &[Entity]) {
    for &e in units {
        if !w.entities.is_alive(e) {
            continue;
        }
        let next_phase = match w.anchors.get(e).map(|a| (a.phase, a.deploy_ticks)) {
            Some((AnchorPhase::Mobile, total)) => {
                Some(AnchorPhase::Anchoring { ticks_remaining: total, total_ticks: total })
            }
            Some((AnchorPhase::Detaching { ticks_remaining, total_ticks }, _)) => {
                let remaining = total_ticks.saturating_sub(ticks_remaining);
                if remaining == 0 {
                    Some(AnchorPhase::Anchored)
                } else {
                    Some(AnchorPhase::Anchoring { ticks_remaining: remaining, total_ticks })
                }
            }
            _ => None,
        };
        let Some(phase) = next_phase else {
            continue;
        };
        w.detach_from_formation(e);
        w.move_targets.remove(e);
        w.move_queues.remove(e);
        w.paths.remove(e);
        if let Some(anchor) = w.anchors.get_mut(e) {
            anchor.phase = phase;
        }
    }
}

fn order_detach(w: &mut World, units: &[Entity]) {
    for &e in units {
        if !w.entities.is_alive(e) {
            continue;
        }
        let next_phase = match w.anchors.get(e).map(|a| (a.phase, a.deploy_ticks)) {
            Some((AnchorPhase::Anchored, total)) => {
                Some(AnchorPhase::Detaching { ticks_remaining: total, total_ticks: total })
            }
            Some((AnchorPhase::Anchoring { ticks_remaining, total_ticks }, _)) => {
                let elapsed = total_ticks.saturating_sub(ticks_remaining);
                if elapsed == 0 {
                    Some(AnchorPhase::Mobile)
                } else {
                    Some(AnchorPhase::Detaching { ticks_remaining: elapsed, total_ticks })
                }
            }
            _ => None,
        };
        let Some(phase) = next_phase else {
            continue;
        };
        if let Some(anchor) = w.anchors.get_mut(e) {
            anchor.phase = phase;
        }
        w.attack_targets.remove(e);
    }
}

fn order_mount_scout(w: &mut World, units: &[Entity], vehicle: Entity) {
    let Some(&vehicle_pos) = w.positions.get(vehicle) else {
        return;
    };
    if !w.entities.is_alive(vehicle) {
        return;
    }

    for &e in units {
        if !w.can_board_vehicle(e, vehicle) {
            continue;
        }
        w.detach_from_formation(e);
        w.attack_targets.remove(e);
        w.move_queues.remove(e);
        w.paths.remove(e);
        let radius = w.radii.get(e).map_or(UnitKind::Soldier.def().radius, |r| r.0);
        let dest = w
            .map
            .nearest_passable(w.map.clamp(vehicle_pos, radius))
            .unwrap_or(vehicle_pos);
        w.move_targets.insert(e, MoveTarget(dest));
        w.mount_targets.insert(e, MountTarget(vehicle));
    }
}

fn order_dismount_scout(w: &mut World, units: &[Entity]) {
    for &e in units {
        if w.is_scout_mounted(e) {
            w.dismount_scout(e);
        } else if w.has_transport_passengers(e) {
            w.unload_transport(e);
        }
    }
}

fn order_move_normal(w: &mut World, movers: &[Entity], target: Position, append: bool) {
    // Simple grid formation centered on the target
    let n = movers.len();
    let cols = (n as f32).sqrt().ceil() as usize;
    let rows = (n + cols - 1) / cols;

    for (i, &e) in movers.iter().enumerate() {
        let col = (i % cols) as f32;
        let row = (i / cols) as f32;
        let dest = Position {
            x: target.x + (col - (cols as f32 - 1.0) / 2.0) * FORMATION_SPACING,
            z: target.z + (row - (rows as f32 - 1.0) / 2.0) * FORMATION_SPACING,
        };
        let radius = w.radii.get(e).map_or(MAX_UNIT_RADIUS, |r| r.0);
        let dest = w.map.clamp(dest, radius);
        let Some(dest) = w.map.nearest_passable(dest) else {
            continue;
        };

        if append && w.move_targets.get(e).is_some() {
            if let Some(queue) = w.move_queues.get_mut(e) {
                queue.0.push_back(dest);
            } else {
                let mut q = VecDeque::new();
                q.push_back(dest);
                w.move_queues.insert(e, MoveQueue(q));
            }
        } else {
            w.move_targets.insert(e, MoveTarget(dest));
            w.paths.remove(e); // new order, old route is stale
            w.move_queues.remove(e);
        }
    }
}

fn nearest_export_zone_index(w: &World, from: Position) -> Option<usize> {
    let mut best: Option<(usize, f32, Position)> = None;
    for (idx, zone) in w.export_zones.iter().enumerate() {
        let dx = zone.center.x - from.x;
        let dz = zone.center.z - from.z;
        let d2 = dx * dx + dz * dz;
        let better = match best {
            None => true,
            Some((_, best_d2, best_c)) => {
                d2 < best_d2 - 1e-6
                    || ((d2 - best_d2).abs() <= 1e-6
                        && (zone.center.x, zone.center.z) < (best_c.x, best_c.z))
            }
        };
        if better {
            best = Some((idx, d2, zone.center));
        }
    }
    best.map(|(idx, _, _)| idx)
}

/// Orders all selected mobile units to drive into their nearest Extraction Point (Export Zone).
/// Formations march intact to the Extraction Point nearest their centroid; unformed units
/// each route to the Extraction Point nearest their own position and park inside the yellow ring.
fn order_extract(w: &mut World, units: &[Entity]) {
    if w.export_zones.is_empty() {
        return;
    }
    let movers = collect_movers(w, units);
    if movers.is_empty() {
        return;
    }

    for &e in &movers {
        w.attack_targets.remove(e);
        w.mount_targets.remove(e);
    }

    if selection_formation(&movers, w).is_some() {
        let centroid = compute_centroid(w, &movers);
        if let Some(zone) = w.nearest_export_zone(centroid) {
            order_move(w, &movers, zone.center, false);
        }
        return;
    }

    let mut by_zone: BTreeMap<usize, Vec<Entity>> = BTreeMap::new();
    for &e in &movers {
        let Some(&pos) = w.positions.get(e) else {
            continue;
        };
        let Some(zone_idx) = nearest_export_zone_index(w, pos) else {
            continue;
        };
        by_zone.entry(zone_idx).or_default().push(e);
    }

    for (zone_idx, group) in by_zone {
        let zone = w.export_zones[zone_idx];
        for &e in &group {
            w.detach_from_formation(e);
        }

        let n = group.len();
        let cols = (n as f32).sqrt().ceil() as usize;
        let rows = (n + cols - 1) / cols;

        for (i, &e) in group.iter().enumerate() {
            let col = (i % cols) as f32;
            let row = (i / cols) as f32;
            let mut ox = (col - (cols as f32 - 1.0) / 2.0) * FORMATION_SPACING;
            let mut oz = (row - (rows as f32 - 1.0) / 2.0) * FORMATION_SPACING;

            let radius = w.radii.get(e).map_or(MAX_UNIT_RADIUS, |r| r.0);
            let max_offset = (zone.export_radius - radius - 0.1).max(0.25);
            let dist = ox.hypot(oz);
            if dist > max_offset {
                let scale = max_offset / dist;
                ox *= scale;
                oz *= scale;
            }

            let dest = Position { x: zone.center.x + ox, z: zone.center.z + oz };
            let dest = w.map.clamp(dest, radius);
            let Some(dest) = w.map.nearest_passable(dest) else {
                continue;
            };
            w.move_targets.insert(e, MoveTarget(dest));
            w.paths.remove(e);
            w.move_queues.remove(e);
        }
    }
}

fn apply_debug_damage(w: &mut World, units: &[Entity], amount: i32) {
    for &e in units {
        w.apply_damage(e, amount);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::export_zone::ExportZone;
    use crate::sim::map::{terrain::TerrainKind, Map, TileCoord};
    use crate::sim::Sim;

    fn flat_sim(w: u32, h: u32) -> Sim {
        let mut sim = Sim::new();
        let all: Vec<Entity> = sim.world.positions.iter().map(|(e, _)| e).collect();
        for e in all {
            sim.world.despawn(e);
        }
        sim.world.map = Map::from_tiles(w, h, vec![TerrainKind::Grass; (w * h) as usize]);
        sim.world.export_zones.clear();
        sim
    }

    #[test]
    fn extract_command_routes_mobile_units_into_export_zone_and_ignores_structures() {
        let mut sim = flat_sim(24, 24);
        let zone = ExportZone::new(Position { x: 0.0, z: 0.0 }, 3.0, 7.5);
        sim.world.export_zones.push(zone);

        let tank = sim.world.spawn_unit(UnitKind::LightTank, Position { x: -8.0, z: 0.0 }, 0);
        let soldier = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -8.0, z: 2.0 }, 0);
        let anchored_art =
            sim.world.spawn_unit(UnitKind::Artillery, Position { x: -6.0, z: -2.0 }, 0);
        sim.world.anchors.get_mut(anchored_art).unwrap().phase = AnchorPhase::Anchored;
        let barracks = sim
            .world
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 18, z: 18 }, 0)
            .expect("barracks spawns");

        sim.push_command(Command::Extract {
            units: vec![tank, soldier, anchored_art, barracks],
        });
        sim.tick();

        // Mobile units receive destinations strictly inside the yellow export ring
        for u in [tank, soldier] {
            let target = sim.world.move_targets.get(u).expect("mobile unit got move target").0;
            assert!(
                zone.contains_export(target),
                "extract target ({}, {}) should be inside export zone",
                target.x,
                target.z
            );
        }

        // Structures and anchored Artillery do not receive move targets
        assert!(sim.world.move_targets.get(anchored_art).is_none());
        assert!(sim.world.move_targets.get(barracks).is_none());

        // Simulating forward lets the mobile units actually arrive inside the yellow ring
        for _ in 0..200 {
            sim.tick();
        }
        assert!(sim.world.is_entity_in_export_zone(tank));
        assert!(sim.world.is_entity_in_export_zone(soldier));
    }

    #[test]
    fn extract_command_picks_nearest_extraction_point_among_multiple() {
        let mut sim = flat_sim(40, 24);
        let zone_west = ExportZone::new(Position { x: -12.0, z: 0.0 }, 3.0, 7.5);
        let zone_east = ExportZone::new(Position { x: 12.0, z: 0.0 }, 3.0, 7.5);
        sim.world.export_zones.push(zone_west);
        sim.world.export_zones.push(zone_east);

        let west_scout = sim.world.spawn_unit(UnitKind::Scout, Position { x: -5.0, z: 4.0 }, 0);
        let east_transporter =
            sim.world.spawn_unit(UnitKind::Transporter, Position { x: 6.0, z: -3.0 }, 0);

        sim.push_command(Command::Extract { units: vec![west_scout, east_transporter] });
        sim.tick();

        let west_dest = sim.world.move_targets.get(west_scout).expect("west target").0;
        let east_dest = sim.world.move_targets.get(east_transporter).expect("east target").0;

        assert!(zone_west.contains_export(west_dest));
        assert!(!zone_east.contains_export(west_dest));
        assert!(zone_east.contains_export(east_dest));
        assert!(!zone_west.contains_export(east_dest));
    }
}
