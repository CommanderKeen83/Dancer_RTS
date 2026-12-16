pub mod commands;
pub mod components;
pub mod defs;
pub mod ecs;
pub mod map;
pub mod pathfinding;
pub mod spatial;
pub mod systems;

use commands::Command;
use components::*;
use defs::UnitKind;
use ecs::*;
use map::Map;
use systems::{cleanup, movement, routing, separation};

pub struct World {
    pub map: Map,
    pub entities: Entities,
    pub positions: SparseSet<Position>,
    pub prev_positions: SparseSet<PrevPosition>,
    pub move_targets: SparseSet<MoveTarget>,
    pub paths: SparseSet<Path>,
    pub speeds: SparseSet<Speed>,
    pub owners: SparseSet<Owner>,
    pub kinds: SparseSet<UnitKind>,
    pub healths: SparseSet<Health>,
    pub radii: SparseSet<Radius>,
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
            kinds: SparseSet::new(),
            healths: SparseSet::new(),
            radii: SparseSet::new(),
        }
    }

    pub fn spawn_unit(&mut self, kind: UnitKind, pos: Position, owner: u8) -> Entity {
        let def = kind.def();
        let e = self.entities.create();
        self.positions.insert(e, pos);
        self.prev_positions.insert(e, PrevPosition(pos));
        self.speeds.insert(e, Speed(def.speed));
        self.owners.insert(e, Owner(owner));
        self.kinds.insert(e, kind);
        self.healths.insert(e, Health { current: def.max_hp, max: def.max_hp });
        self.radii.insert(e, Radius(def.radius));
        e
    }

    pub fn despawn(&mut self, e: Entity) {
        if self.entities.destroy(e) {
            self.positions.remove(e);
            self.prev_positions.remove(e);
            self.move_targets.remove(e);
            self.paths.remove(e);
            self.speeds.remove(e);
            self.owners.remove(e);
            self.kinds.remove(e);
            self.healths.remove(e);
            self.radii.remove(e);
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

        // Player (owner 0): all 5 kinds (3 Scouts, 2 Soldiers, 1 Light Tank, 2 Medium Tanks, 1 Heavy Tank)
        world.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0);
        world.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -6.5 }, 0);
        world.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -4.5 }, 0);
        world.spawn_unit(UnitKind::MediumTank, Position { x: -8.5, z: -7.5 }, 0);
        world.spawn_unit(UnitKind::MediumTank, Position { x: -8.5, z: -5.5 }, 0);
        world.spawn_unit(UnitKind::Soldier, Position { x: -6.5, z: -9.5 }, 0);
        world.spawn_unit(UnitKind::Soldier, Position { x: -6.5, z: -7.5 }, 0);
        world.spawn_unit(UnitKind::LightTank, Position { x: -6.5, z: -5.5 }, 0);
        world.spawn_unit(UnitKind::HeavyTank, Position { x: -4.5, z: -8.5 }, 0);

        // Enemy (owner 1): 2 Scouts, 1 Light Tank, 2 Medium Tanks, 1 Heavy Tank
        world.spawn_unit(UnitKind::Scout, Position { x: 9.5, z: 6.5 }, 1);
        world.spawn_unit(UnitKind::Scout, Position { x: 11.5, z: 6.5 }, 1);
        world.spawn_unit(UnitKind::MediumTank, Position { x: 9.5, z: 8.5 }, 1);
        world.spawn_unit(UnitKind::MediumTank, Position { x: 11.5, z: 8.5 }, 1);
        world.spawn_unit(UnitKind::LightTank, Position { x: 10.5, z: 7.5 }, 1);
        world.spawn_unit(UnitKind::HeavyTank, Position { x: 10.5, z: 9.5 }, 1);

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
        separation::separation(&mut self.world);
        cleanup::cleanup(&mut self.world);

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

    #[test]
    fn spawn_assembles_all_components() {
        let mut w = World::new();
        let e = w.spawn_unit(UnitKind::MediumTank, Position { x: -10.5, z: -8.5 }, 1);
        let def = UnitKind::MediumTank.def();

        assert!(w.entities.is_alive(e));
        assert!(w.positions.get(e).is_some());
        assert!(w.prev_positions.get(e).is_some());
        assert_eq!(w.speeds.get(e).unwrap().0, def.speed);
        assert_eq!(w.owners.get(e).unwrap().0, 1);
        assert_eq!(*w.kinds.get(e).unwrap(), UnitKind::MediumTank);
        assert_eq!(
            *w.healths.get(e).unwrap(),
            Health { current: def.max_hp, max: def.max_hp }
        );
        assert_eq!(w.radii.get(e).unwrap().0, def.radius);
    }

    #[test]
    fn cleanup_removes_only_dead_units() {
        let mut w = World::new();
        let a = w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0);
        let b = w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -6.5 }, 0);
        let c = w.spawn_unit(UnitKind::MediumTank, Position { x: -8.5, z: -7.5 }, 0);

        w.healths.get_mut(b).unwrap().current = 0;
        cleanup::cleanup(&mut w);

        assert!(w.entities.is_alive(a));
        assert!(!w.entities.is_alive(b));
        assert!(w.entities.is_alive(c));
    }

    #[test]
    fn cleanup_leaves_no_ghost_components() {
        let mut w = World::new();
        let e = w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0);
        w.move_targets.insert(e, MoveTarget(Position { x: -8.5, z: -8.5 }));
        routing::assign_paths(&mut w);
        assert!(w.paths.get(e).is_some());

        w.healths.get_mut(e).unwrap().current = -5;
        cleanup::cleanup(&mut w);

        assert!(!w.entities.is_alive(e));
        assert!(w.positions.get(e).is_none());
        assert!(w.prev_positions.get(e).is_none());
        assert!(w.move_targets.get(e).is_none());
        assert!(w.paths.get(e).is_none());
        assert!(w.speeds.get(e).is_none());
        assert!(w.owners.get(e).is_none());
        assert!(w.kinds.get(e).is_none());
        assert!(w.healths.get(e).is_none());
        assert!(w.radii.get(e).is_none());
    }

    #[test]
    fn slot_reuse_invalidates_old_entity_handle() {
        let mut w = World::new();
        let old = w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0);
        w.healths.get_mut(old).unwrap().current = 0;
        cleanup::cleanup(&mut w);

        let reused = w.spawn_unit(UnitKind::MediumTank, Position { x: -8.5, z: -7.5 }, 1);
        assert_eq!(reused.index, old.index);
        assert_ne!(reused.generation, old.generation);

        assert!(!w.entities.is_alive(old));
        assert!(w.positions.get(old).is_none());
        assert!(w.healths.get(old).is_none());
        assert!(w.kinds.get(old).is_none());

        assert!(w.entities.is_alive(reused));
        assert_eq!(*w.kinds.get(reused).unwrap(), UnitKind::MediumTank);
    }

    #[test]
    fn all_starting_spawn_positions_are_passable() {
        let sim = Sim::new();
        let all: Vec<(Entity, Position)> = sim.world.positions.iter().map(|(e, &p)| (e, p)).collect();
        assert!(!all.is_empty());
        for (e, p) in all {
            assert!(
                sim.world.map.is_passable(p),
                "starting unit {e:?} spawned on impassable position ({}, {})",
                p.x,
                p.z
            );
        }
    }
}