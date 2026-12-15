use crate::config::UNIT_RADIUS;

use super::components::{MoveTarget, Position};
use super::ecs::Entity;
use super::World;

const FORMATION_SPACING: f32 = 1.5;

pub enum Command {
    Move { units: Vec<Entity>, target: Position },
}

pub fn apply(w: &mut World, commands: Vec<Command>) {
    for command in commands {
        match command {
            Command::Move { units, target } => order_move(w, &units, target),
        }
    }
}

fn order_move(w: &mut World, units: &[Entity], target: Position) {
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
        let dest = w.map.clamp(dest, UNIT_RADIUS);
        let Some(dest) = w.map.nearest_passable(dest) else {
            continue;
        };
        w.move_targets.insert(e, MoveTarget(dest));
        w.paths.remove(e);
    }
}
