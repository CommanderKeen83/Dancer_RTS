use std::collections::{BTreeMap, VecDeque};

use super::components::{AnchorPhase, AttackTarget, MoveQueue, MoveTarget, Position};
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
    Anchor { units: Vec<Entity> },
    Detach { units: Vec<Entity> },
    SetFormation { units: Vec<Entity>, kind: FormationKind },
    ClearFormation { units: Vec<Entity> },
    PlaceBuilding { kind: BuildingKind, origin: TileCoord, owner: u8 },
    UpgradeBuilding { units: Vec<Entity>, upgrade: BuildingUpgrade },
    SetRallyPoint { buildings: Vec<Entity>, target: Position },
    ProduceUnit { buildings: Vec<Entity>, kind: UnitKind },
    DebugDamage { units: Vec<Entity>, amount: i32 },
}

pub fn apply(w: &mut World, commands: Vec<Command>) {
    for command in commands {
        match command {
            Command::Move { units, target, append } => order_move(w, &units, target, append),
            Command::AttackUnit { units, target } => order_attack_unit(w, &units, target),
            Command::AttackGround { units, target } => order_attack_ground(w, &units, target),
            Command::CancelAttack { units } => order_cancel_attack(w, &units),
            Command::Anchor { units } => order_anchor(w, &units),
            Command::Detach { units } => order_detach(w, &units),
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

    // Explicit Move overrides any active AttackTarget
    for &e in &movers {
        w.attack_targets.remove(e);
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

fn apply_debug_damage(w: &mut World, units: &[Entity], amount: i32) {
    for &e in units {
        w.apply_damage(e, amount);
    }
}
