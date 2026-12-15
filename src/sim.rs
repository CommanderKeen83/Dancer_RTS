pub mod commands;
pub mod components;
pub mod ecs;
pub mod map;
pub mod pathfinding;
pub mod systems;

use commands::Command;
use components::*;
use ecs::*;
use map::Map;
use systems::{movement, routing};

pub struct World {
    pub map: Map,
    pub entities: Entities,
    pub positions: SparseSet<Position>,
    pub prev_positions: SparseSet<PrevPosition>,
    pub move_targets: SparseSet<MoveTarget>,
    pub paths: SparseSet<Path>,
    pub speeds: SparseSet<Speed>,
    pub owners: SparseSet<Owner>,
}

impl World {
    pub fn new() -> Self {
        Self {
            map: map::generate::test_map(),
            entities: Entities::new(),
            positions: SparseSet::new(),
            prev_positions: SparseSet::new(),
            move_targets: SparseSet::new(),
            paths: SparseSet::new(),
            speeds: SparseSet::new(),
            owners: SparseSet::new(),
        }
    }

    pub fn spawn_unit(&mut self, pos: Position, speed: f32, owner: u8) -> Entity {
        let e = self.entities.create();
        self.positions.insert(e, pos);
        self.prev_positions.insert(e, PrevPosition(pos));
        self.speeds.insert(e, Speed(speed));
        self.owners.insert(e, Owner(owner));
        e
    }

    #[allow(dead_code)]
    pub fn despawn(&mut self, e: Entity) {
        if self.entities.destroy(e) {
            self.positions.remove(e);
            self.prev_positions.remove(e);
            self.move_targets.remove(e);
            self.paths.remove(e);
            self.speeds.remove(e);
            self.owners.remove(e);
        }
    }
}

pub struct Sim {
    pub world: World,
    pub tick_count: u64,
    pending_commands: Vec<Command>,
}

impl Sim {
    pub fn new() -> Self {
        let mut world = World::new();
        // a few units so there is something to box-select and move
        for i in 0..6 {
            let x = -10.0 + (i % 3) as f32 * 2.0;
            let z = -8.0 + (i / 3) as f32 * 2.0;
            world.spawn_unit(Position { x, z }, 3.0, 0);
        }
        Sim { world, tick_count: 0, pending_commands: Vec::new() }
    }

    pub fn push_command(&mut self, command: Command) {
        self.pending_commands.push(command);
    }

    pub fn tick(&mut self) {
        // 1. commands first, so orders take effect this tick
        let commands = std::mem::take(&mut self.pending_commands);
        commands::apply(&mut self.world, commands);

        // 2. systems (this order is the schedule)
        movement::snapshot_positions(&mut self.world);
        routing::assign_paths(&mut self.world);
        movement::movement(&mut self.world);

        self.tick_count += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_routes_through_the_gap_and_arrives() {
        let mut sim = Sim::new();
        let e = sim.world.positions.iter().next().unwrap().0;

        // tile (24, 21): east of the ridge, south of the lake
        let target = Position { x: 8.5, z: 5.5 };
        sim.push_command(Command::Move { units: vec![e], target });

        for _ in 0..600 {
            sim.tick();
            let p = *sim.world.positions.get(e).unwrap();
            assert!(
                sim.world.map.is_passable(p),
                "unit entered an illegal tile at {:?}",
                (p.x, p.z)
            );
        }

        let p = *sim.world.positions.get(e).unwrap();
        assert!((p.x - target.x).abs() < 0.01 && (p.z - target.z).abs() < 0.01);
        assert!(sim.world.paths.get(e).is_none());
        assert!(sim.world.move_targets.get(e).is_none());
    }
}