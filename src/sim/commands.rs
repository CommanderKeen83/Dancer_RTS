use std::collections::VecDeque;

use super::components::{MoveQueue, MoveTarget, Position};
use super::defs::MAX_UNIT_RADIUS;
use super::ecs::Entity;
use super::World;

const FORMATION_SPACING: f32 = 1.5;

pub enum Command {
    Move { units: Vec<Entity>, target: Position, append: bool },
    DebugDamage { units: Vec<Entity>, amount: i32 },
}

pub fn apply(w: &mut World, commands: Vec<Command>) {
    for command in commands {
        match command {
            Command::Move { units, target, append } => order_move(w, &units, target, append),
            Command::DebugDamage { units, amount } => apply_debug_damage(w, &units, amount),
        }
    }
}

fn order_move(w: &mut World, units: &[Entity], target: Position, append: bool) {
    // Only units that still exist and can actually move
    let movers: Vec<Entity> = units
        .iter()
        .copied()
        .filter(|e| w.entities.is_alive(*e) && w.speeds.get(*e).is_some())
        .collect();
    if movers.is_empty() {
        return;
    }

    // Simple grid formation centered on the target
    let n = movers.len();
    let cols = (n as f32).sqrt().ceil() as usize;
    let rows = (n + cols - 1) / cols;

    for (i, e) in movers.into_iter().enumerate() {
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
        if !w.entities.is_alive(e) {
            continue;
        }
        if let Some(health) = w.healths.get_mut(e) {
            health.current -= amount;
        }
    }
}
