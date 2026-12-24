pub mod ai;
pub mod commands;
pub mod components;
pub mod defs;
pub mod ecs;
pub mod export_zone;
pub mod fog;
pub mod formation;
pub mod map;
pub mod pathfinding;
pub mod projectile;
pub mod spatial;
pub mod systems;

use std::collections::BTreeMap;
use std::f32::consts::FRAC_PI_2;

use crate::config::{LOCAL_PLAYER, TILE_SIZE};
use commands::Command;
use components::*;
use defs::{BuildingKind, BuildingUpgrade, EntityKind, UnitKind, MAX_UNIT_RADIUS, TRANSPORTER_CAPACITY};
use ecs::*;
use export_zone::{CargoHelicopterState, ExportMarket, ExportZone};
use fog::FogOfWar;
use formation::{compute_centroid, FormationGroup, FormationId, FormationKind, SLOT_ARRIVE_EPS};
use map::{Map, TileCoord};
use projectile::{ImpactEffect, Projectile};
use systems::{
    cleanup, combat, construction, fog as fog_sys, formation as formation_sys, movement, routing,
    separation,
};

pub struct World {
    pub map: Map,
    pub fog: FogOfWar,
    pub export_zones: Vec<ExportZone>,
    pub export_market: ExportMarket,
    pub cargo_helicopter: CargoHelicopterState,
    pub credits: BTreeMap<u8, u32>,
    /// Per-player construction, upgrade, and unit production speed multipliers (default `1.0`).
    pub build_speeds: BTreeMap<u8, f32>,
    pub entities: Entities,
    pub positions: SparseSet<Position>,
    pub prev_positions: SparseSet<PrevPosition>,
    pub facings: SparseSet<Facing>,
    pub prev_facings: SparseSet<PrevFacing>,
    pub turn_speeds: SparseSet<TurnSpeed>,
    pub weapons: SparseSet<Weapon>,
    pub anchors: SparseSet<Anchor>,
    pub attack_targets: SparseSet<AttackTarget>,
    pub mounted_gunners: SparseSet<MountedGunner>,
    pub transport_cargo: SparseSet<TransportCargo>,
    pub mount_targets: SparseSet<MountTarget>,
    pub move_targets: SparseSet<MoveTarget>,
    pub move_queues: SparseSet<MoveQueue>,
    pub paths: SparseSet<Path>,
    pub speeds: SparseSet<Speed>,
    pub owners: SparseSet<Owner>,
    pub kinds: SparseSet<UnitKind>,
    pub buildings: SparseSet<Building>,
    pub construction: SparseSet<Construction>,
    pub upgrades: SparseSet<ActiveUpgrade>,
    pub rally_points: SparseSet<RallyPoint>,
    pub production: SparseSet<ProductionQueue>,
    pub healths: SparseSet<Health>,
    pub radii: SparseSet<Radius>,
    pub formation_members: SparseSet<FormationId>,
    pub formations: BTreeMap<FormationId, FormationGroup>,
    pub projectiles: Vec<Projectile>,
    pub impacts: Vec<ImpactEffect>,
    next_formation_id: u64,
}

/// Starting credits granted to each player at the beginning of a match (`Sim::new`).
pub const STARTING_CREDITS: u32 = 250;

impl World {
    pub fn new() -> Self {
        let map = Map::from_rtsm(include_bytes!("../assets/map.rtsmap"))
            .expect("bundled map failed to load");
        let fog = FogOfWar::new(&map);
        let export_zones = ExportZone::default_for_map(&map).into_iter().collect();
        Self {
            map,
            fog,
            export_zones,
            export_market: ExportMarket::new(0xD4AC_E001),
            cargo_helicopter: CargoHelicopterState::new(),
            credits: BTreeMap::new(),
            build_speeds: BTreeMap::new(),
            entities: Entities::new(),
            positions: SparseSet::new(),
            prev_positions: SparseSet::new(),
            facings: SparseSet::new(),
            prev_facings: SparseSet::new(),
            turn_speeds: SparseSet::new(),
            weapons: SparseSet::new(),
            anchors: SparseSet::new(),
            attack_targets: SparseSet::new(),
            mounted_gunners: SparseSet::new(),
            transport_cargo: SparseSet::new(),
            mount_targets: SparseSet::new(),
            move_targets: SparseSet::new(),
            move_queues: SparseSet::new(),
            paths: SparseSet::new(),
            speeds: SparseSet::new(),
            owners: SparseSet::new(),
            kinds: SparseSet::new(),
            buildings: SparseSet::new(),
            construction: SparseSet::new(),
            upgrades: SparseSet::new(),
            rally_points: SparseSet::new(),
            production: SparseSet::new(),
            healths: SparseSet::new(),
            radii: SparseSet::new(),
            formation_members: SparseSet::new(),
            formations: BTreeMap::new(),
            projectiles: Vec::new(),
            impacts: Vec::new(),
            next_formation_id: 1,
        }
    }

    pub fn spawn_unit(&mut self, kind: UnitKind, pos: Position, owner: u8) -> Entity {
        let def = kind.def();
        let e = self.entities.create();
        self.positions.insert(e, pos);
        self.prev_positions.insert(e, PrevPosition(pos));
        if let Some(turn_speed) = def.turn_speed {
            let initial = Facing(if owner == 1 { -FRAC_PI_2 } else { FRAC_PI_2 });
            self.facings.insert(e, initial);
            self.prev_facings.insert(e, PrevFacing(initial));
            self.turn_speeds.insert(e, TurnSpeed(turn_speed));
        }
        // Scouts spawn unarmed; mounting a Soldier equips the roof .50-cal machine gun.
        if kind != UnitKind::Scout {
            if let Some(weapon_def) = def.weapon {
                self.weapons.insert(
                    e,
                    Weapon::new_with_auto_attack(weapon_def, kind.default_auto_attack()),
                );
            }
        }
        if let Some(deploy_secs) = def.anchor_time {
            self.anchors.insert(e, Anchor::new(deploy_secs));
        }
        self.speeds.insert(e, Speed(def.speed));
        self.owners.insert(e, Owner(owner));
        self.kinds.insert(e, kind);
        self.healths.insert(e, Health { current: def.max_hp, max: def.max_hp });
        self.radii.insert(e, Radius(def.radius));
        self.fog.reveal_for(owner, &self.map, pos, def.vision_range);
        e
    }

    pub fn can_place_building(
        &self,
        kind: BuildingKind,
        origin: TileCoord,
        viewer: Option<u8>,
    ) -> bool {
        construction::can_place_building(self, kind, origin, viewer)
    }

    /// Places a new structure under construction at tile `origin` if valid.
    /// Blocks its footprint tiles, invalidates crossing paths, and reveals initial vision.
    pub fn spawn_building(
        &mut self,
        kind: BuildingKind,
        origin: TileCoord,
        owner: u8,
    ) -> Option<Entity> {
        if !self.can_place_building(kind, origin, None) {
            return None;
        }
        let def = kind.def();
        let (fw, fd) = def.footprint;
        let pos = self.map.footprint_center(origin, fw, fd);
        let c = Construction::new_scaled(def.build_time, def.max_hp, self.build_speed(owner));
        let radius = (fw.min(fd) as f32 * 0.5) * TILE_SIZE;

        let e = self.entities.create();
        self.positions.insert(e, pos);
        self.prev_positions.insert(e, PrevPosition(pos));
        if let Some(turn_speed) = def.turn_speed {
            let initial = Facing(if owner == 1 { -FRAC_PI_2 } else { FRAC_PI_2 });
            self.facings.insert(e, initial);
            self.prev_facings.insert(e, PrevFacing(initial));
            self.turn_speeds.insert(e, TurnSpeed(turn_speed));
        }
        if let Some(weapon_def) = def.weapon {
            self.weapons.insert(e, Weapon::new(weapon_def));
        }
        self.owners.insert(e, Owner(owner));
        self.buildings.insert(
            e,
            Building { kind, origin, width: fw, depth: fd, machine_gun: false },
        );
        self.construction.insert(e, c);
        self.healths.insert(e, Health { current: c.start_hp, max: def.max_hp });
        self.radii.insert(e, Radius(radius));

        self.map.block_rect(origin, fw, fd);
        self.invalidate_paths_crossing(origin, fw, fd);
        self.fog.reveal_for(owner, &self.map, pos, def.construction_vision);
        Some(e)
    }

    /// True if `e` is a completed, alive building eligible to start installing `upgrade`.
    pub fn can_start_upgrade(&self, e: Entity, upgrade: BuildingUpgrade) -> bool {
        if !self.entities.is_alive(e)
            || self.construction.get(e).is_some()
            || self.upgrades.get(e).is_some()
        {
            return false;
        }
        let Some(b) = self.buildings.get(e) else {
            return false;
        };
        upgrade.supports(b.kind) && !b.has_upgrade(upgrade)
    }

    /// Begins installing `upgrade` on `e` if eligible.
    pub fn start_upgrade(&mut self, e: Entity, upgrade: BuildingUpgrade) -> bool {
        if !self.can_start_upgrade(e, upgrade) {
            return false;
        }
        let owner = self.owners.get(e).map_or(0, |o| o.0);
        let speed = self.build_speed(owner);
        self.upgrades.insert(e, ActiveUpgrade::new_scaled(upgrade, speed));
        true
    }

    /// Sets the collection (rally) point for a Barracks or Factory, snapping to the nearest
    /// passable ground position so produced units can always path to it.
    pub fn set_rally_point(&mut self, e: Entity, target: Position) -> bool {
        if !self.entities.is_alive(e) || self.healths.get(e).is_some_and(|h| h.current <= 0) {
            return false;
        }
        let Some(b) = self.buildings.get(e) else {
            return false;
        };
        if !b.kind.supports_rally_point() {
            return false;
        }
        let clamped = self.map.clamp(target, MAX_UNIT_RADIUS);
        let Some(dest) = self.map.nearest_passable(clamped) else {
            return false;
        };
        self.rally_points.insert(e, RallyPoint(dest));
        true
    }

    /// Best passable spawn tile around a production building's footprint.
    /// Prefers the perimeter tile closest to the building's collection point (if set),
    /// or the south (+Z) doorway/exit bay center by default.
    pub fn building_exit_position(&self, e: Entity) -> Option<Position> {
        let b = *self.buildings.get(e)?;
        let (min_x, max_x, _min_z, max_z) =
            self.map.footprint_world_bounds(b.origin, b.width, b.depth);
        let doorway = Position {
            x: (min_x + max_x) * 0.5,
            z: max_z + 0.5 * TILE_SIZE,
        };
        let rally = self.rally_points.get(e).map(|r| r.0);

        let mut best: Option<(Position, f32)> = None;
        for tz in (b.origin.z - 1)..=(b.origin.z + b.depth as i32) {
            for tx in (b.origin.x - 1)..=(b.origin.x + b.width as i32) {
                let inside = tx >= b.origin.x
                    && tx < b.origin.x + b.width as i32
                    && tz >= b.origin.z
                    && tz < b.origin.z + b.depth as i32;
                if inside {
                    continue;
                }
                let t = TileCoord { x: tx, z: tz };
                if !self.map.is_tile_passable(t) {
                    continue;
                }
                let p = self.map.tile_center(t);
                let door_dx = p.x - doorway.x;
                let door_dz = p.z - doorway.z;
                let door_d2 = door_dx * door_dx + door_dz * door_dz;
                let score = match rally {
                    Some(rp) => {
                        let rdx = p.x - rp.x;
                        let rdz = p.z - rp.z;
                        // Primary: closest perimeter tile to the rally point; gentle tie-break toward south exit bay
                        rdx * rdx + rdz * rdz + 0.05 * door_d2
                    }
                    None => door_d2,
                };
                if best.is_none_or(|(_, bscore)| score < bscore) {
                    best = Some((p, score));
                }
            }
        }

        best.map(|(p, _)| p)
            .or_else(|| self.map.nearest_passable(self.map.clamp(doorway, MAX_UNIT_RADIUS)))
    }

    /// True if `producer` is a completed, alive building that can train `kind`, has queue capacity,
    /// and its owner has enough credits to pay `kind.def().cost`.
    pub fn can_queue_unit(&self, producer: Entity, kind: UnitKind) -> bool {
        if !self.entities.is_alive(producer)
            || self.construction.get(producer).is_some()
            || self.healths.get(producer).is_some_and(|h| h.current <= 0)
        {
            return false;
        }
        let Some(b) = self.buildings.get(producer) else {
            return false;
        };
        if !b.kind.can_produce_unit(kind) {
            return false;
        }
        if self.production.get(producer).is_some_and(|pq| pq.len() >= MAX_PRODUCTION_QUEUE) {
            return false;
        }
        let Some(owner) = self.owners.get(producer).map(|o| o.0) else {
            return false;
        };
        self.credits(owner) >= kind.def().cost
    }

    /// Queues one `kind` unit at the best eligible building in `buildings` (shortest queue first),
    /// deducting `kind.def().cost` from that building's owner. Returns the chosen producer entity.
    pub fn queue_unit_production(&mut self, buildings: &[Entity], kind: UnitKind) -> Option<Entity> {
        let mut best: Option<(Entity, usize, u32)> = None;
        for &e in buildings {
            if !self.can_queue_unit(e, kind) {
                continue;
            }
            let (qlen, rem_ticks) = self
                .production
                .get(e)
                .map_or((0, 0), |pq| (pq.len(), pq.total_remaining_ticks()));
            let better = match best {
                None => true,
                Some((be, b_len, b_rem)) => {
                    (qlen, rem_ticks, e.index, e.generation)
                        < (b_len, b_rem, be.index, be.generation)
                }
            };
            if better {
                best = Some((e, qlen, rem_ticks));
            }
        }

        let (producer, _, _) = best?;
        let owner = self.owners.get(producer)?.0;
        let cost = kind.def().cost;
        if !self.spend_credits(owner, cost) {
            return None;
        }
        let speed = self.build_speed(owner);
        let order = ProductionOrder::new_scaled(kind, speed);
        if let Some(pq) = self.production.get_mut(producer) {
            pq.queue.push_back(order);
        } else {
            let mut pq = ProductionQueue::default();
            pq.queue.push_back(order);
            self.production.insert(producer, pq);
        }
        Some(producer)
    }

    /// Spawns a newly produced unit outside `producer` (a completed Barracks or Factory) and,
    /// if a collection point is set, immediately dispatches the unit to traverse there.
    pub fn spawn_produced_unit(&mut self, producer: Entity, kind: UnitKind) -> Option<Entity> {
        if !self.entities.is_alive(producer)
            || self.construction.get(producer).is_some()
            || self.healths.get(producer).is_some_and(|h| h.current <= 0)
        {
            return None;
        }
        let b = *self.buildings.get(producer)?;
        if !b.kind.supports_rally_point() {
            return None;
        }
        let owner = self.owners.get(producer)?.0;
        let spawn_pos = self.building_exit_position(producer)?;
        let rally = self.rally_points.get(producer).map(|r| r.0);

        let unit = self.spawn_unit(kind, spawn_pos, owner);

        if let Some(rp) = rally {
            let clamped = self.map.clamp(rp, MAX_UNIT_RADIUS);
            if let Some(dest) = self.map.nearest_passable(clamped) {
                let dx = dest.x - spawn_pos.x;
                let dz = dest.z - spawn_pos.z;
                if dx * dx + dz * dz > 0.15 * 0.15 {
                    self.move_targets.insert(unit, MoveTarget(dest));
                    if self.facings.get(unit).is_some() {
                        let f = Facing::from_dir(dx, dz);
                        self.facings.insert(unit, f);
                        self.prev_facings.insert(unit, PrevFacing(f));
                    }
                }
            }
        } else if self.facings.get(unit).is_some() {
            // Face outward from the south (+Z) exit bay by default
            let f = Facing(0.0);
            self.facings.insert(unit, f);
            self.prev_facings.insert(unit, PrevFacing(f));
        }

        Some(unit)
    }

    fn invalidate_paths_crossing(&mut self, origin: TileCoord, width: u32, depth: u32) {
        let in_rect = |p: Position, map: &Map| -> bool {
            let Some(t) = map.world_to_tile(p) else {
                return false;
            };
            t.x >= origin.x
                && t.x < origin.x + width as i32
                && t.z >= origin.z
                && t.z < origin.z + depth as i32
        };

        let stale: Vec<Entity> = self
            .paths
            .iter()
            .filter(|(_, path)| {
                let rem = &path.waypoints[path.next.min(path.waypoints.len())..];
                rem.iter().any(|&wp| in_rect(wp, &self.map))
            })
            .map(|(e, _)| e)
            .collect();
        for e in stale {
            self.paths.remove(e);
        }

        for group in self.formations.values_mut() {
            if let Some(path) = &group.path {
                let rem = &path.waypoints[path.next.min(path.waypoints.len())..];
                if rem.iter().any(|&wp| in_rect(wp, &self.map)) {
                    group.path = None;
                }
            }
        }
    }

    pub fn entity_kind(&self, e: Entity) -> Option<EntityKind> {
        if let Some(&u) = self.kinds.get(e) {
            Some(EntityKind::Unit(u))
        } else if let Some(b) = self.buildings.get(e) {
            Some(EntityKind::Building(b.kind))
        } else {
            None
        }
    }

    pub fn despawn(&mut self, e: Entity) {
        if self.entities.destroy(e) {
            self.detach_from_formation(e);
            if let Some(b) = self.buildings.remove(e) {
                self.map.unblock_rect(b.origin, b.width, b.depth);
            }
            self.construction.remove(e);
            self.upgrades.remove(e);
            self.rally_points.remove(e);
            self.production.remove(e);
            self.positions.remove(e);
            self.prev_positions.remove(e);
            self.facings.remove(e);
            self.prev_facings.remove(e);
            self.turn_speeds.remove(e);
            self.weapons.remove(e);
            self.anchors.remove(e);
            self.attack_targets.remove(e);
            self.mounted_gunners.remove(e);
            self.transport_cargo.remove(e);
            self.mount_targets.remove(e);
            self.move_targets.remove(e);
            self.move_queues.remove(e);
            self.paths.remove(e);
            self.speeds.remove(e);
            self.owners.remove(e);
            self.kinds.remove(e);
            self.healths.remove(e);
            self.radii.remove(e);
        }
    }

    /// True if `e` is a living Scout currently manned by a mounted Soldier on its roof MG.
    pub fn is_scout_mounted(&self, e: Entity) -> bool {
        self.entities.is_alive(e)
            && self.kinds.get(e) == Some(&UnitKind::Scout)
            && self.mounted_gunners.get(e).is_some()
    }

    /// Number of Soldiers currently boarded inside `e` (0 if not a Transporter or empty).
    pub fn transport_passenger_count(&self, e: Entity) -> usize {
        if !self.entities.is_alive(e) || self.kinds.get(e) != Some(&UnitKind::Transporter) {
            return 0;
        }
        self.transport_cargo
            .get(e)
            .map_or(0, |cargo| cargo.passengers.len())
    }

    /// True if `e` is a living Transporter carrying at least one Soldier.
    pub fn has_transport_passengers(&self, e: Entity) -> bool {
        self.transport_passenger_count(e) > 0
    }

    /// True if `e` currently holds at least one boarded Soldier (either a mounted Scout or a loaded Transporter).
    pub fn has_boarded_soldiers(&self, e: Entity) -> bool {
        self.is_scout_mounted(e) || self.has_transport_passengers(e)
    }

    /// True if `soldier` is an alive Soldier eligible to board the alive, allied, unmounted `scout`.
    pub fn can_mount_scout(&self, soldier: Entity, scout: Entity) -> bool {
        if soldier == scout
            || !self.entities.is_alive(soldier)
            || !self.entities.is_alive(scout)
            || self.kinds.get(soldier) != Some(&UnitKind::Soldier)
            || self.kinds.get(scout) != Some(&UnitKind::Scout)
            || self.mounted_gunners.get(scout).is_some()
        {
            return false;
        }
        if self.healths.get(soldier).is_some_and(|h| h.current <= 0)
            || self.healths.get(scout).is_some_and(|h| h.current <= 0)
        {
            return false;
        }
        self.owners.get(soldier).map(|o| o.0) == self.owners.get(scout).map(|o| o.0)
    }

    /// True if `soldier` is an alive Soldier eligible to board the alive, allied `transporter`
    /// with at least one free seat (< `TRANSPORTER_CAPACITY` = 12).
    pub fn can_board_transport(&self, soldier: Entity, transporter: Entity) -> bool {
        if soldier == transporter
            || !self.entities.is_alive(soldier)
            || !self.entities.is_alive(transporter)
            || self.kinds.get(soldier) != Some(&UnitKind::Soldier)
            || self.kinds.get(transporter) != Some(&UnitKind::Transporter)
            || self.transport_passenger_count(transporter) >= TRANSPORTER_CAPACITY
        {
            return false;
        }
        if self.healths.get(soldier).is_some_and(|h| h.current <= 0)
            || self.healths.get(transporter).is_some_and(|h| h.current <= 0)
        {
            return false;
        }
        self.owners.get(soldier).map(|o| o.0) == self.owners.get(transporter).map(|o| o.0)
    }

    /// True if `soldier` can board `vehicle` (either an unmounted Scout or a Transporter with free seats).
    pub fn can_board_vehicle(&self, soldier: Entity, vehicle: Entity) -> bool {
        self.can_mount_scout(soldier, vehicle) || self.can_board_transport(soldier, vehicle)
    }

    /// True if `vehicle` is an alive vehicle owned by `owner` that currently has room for a Soldier.
    pub fn is_vehicle_accepting_soldiers(&self, vehicle: Entity, owner: u8) -> bool {
        if !self.entities.is_alive(vehicle)
            || self.healths.get(vehicle).is_some_and(|h| h.current <= 0)
            || self.owners.get(vehicle).map(|o| o.0) != Some(owner)
        {
            return false;
        }
        match self.kinds.get(vehicle) {
            Some(UnitKind::Scout) => !self.is_scout_mounted(vehicle),
            Some(UnitKind::Transporter) => self.transport_passenger_count(vehicle) < TRANSPORTER_CAPACITY,
            _ => false,
        }
    }

    /// Boards `soldier` onto `scout`, despawning the Soldier entity and equipping the Scout's
    /// roof-mounted .50-cal machine gun while preserving the Soldier's health and fire stance.
    pub fn mount_soldier_into_scout(&mut self, soldier: Entity, scout: Entity) -> bool {
        if !self.can_mount_scout(soldier, scout) {
            return false;
        }
        let soldier_def = UnitKind::Soldier.def();
        let health = self
            .healths
            .get(soldier)
            .copied()
            .unwrap_or(Health { current: soldier_def.max_hp, max: soldier_def.max_hp });
        let auto_attack = self
            .weapons
            .get(soldier)
            .map_or(UnitKind::Soldier.default_auto_attack(), |w| w.auto_attack);

        self.despawn(soldier);
        self.mounted_gunners.insert(
            scout,
            MountedGunner {
                hp: health.current.max(1),
                max_hp: health.max.max(1),
                auto_attack,
            },
        );
        if let Some(wpn_def) = UnitKind::Scout.def().weapon {
            self.weapons
                .insert(scout, Weapon::new_with_auto_attack(wpn_def, auto_attack));
        }
        true
    }

    /// Boards `soldier` into `transporter`'s troop bay (up to `TRANSPORTER_CAPACITY` = 12),
    /// despawning the Soldier entity while preserving its exact health and auto-attack stance.
    pub fn board_soldier_into_transport(&mut self, soldier: Entity, transporter: Entity) -> bool {
        if !self.can_board_transport(soldier, transporter) {
            return false;
        }
        let soldier_def = UnitKind::Soldier.def();
        let health = self
            .healths
            .get(soldier)
            .copied()
            .unwrap_or(Health { current: soldier_def.max_hp, max: soldier_def.max_hp });
        let auto_attack = self
            .weapons
            .get(soldier)
            .map_or(UnitKind::Soldier.default_auto_attack(), |w| w.auto_attack);

        self.despawn(soldier);
        let passenger = TransportedSoldier {
            hp: health.current.max(1),
            max_hp: health.max.max(1),
            auto_attack,
        };
        if let Some(cargo) = self.transport_cargo.get_mut(transporter) {
            cargo.passengers.push(passenger);
        } else {
            self.transport_cargo.insert(
                transporter,
                TransportCargo { passengers: vec![passenger] },
            );
        }
        true
    }

    /// Unloads the roof gunner from a mounted `scout`, removing its machine gun and spawning
    /// the Soldier beside the vehicle with its preserved health and fire stance.
    pub fn dismount_scout(&mut self, scout: Entity) -> Option<Entity> {
        if !self.is_scout_mounted(scout) || self.healths.get(scout).is_some_and(|h| h.current <= 0) {
            return None;
        }
        let scout_pos = *self.positions.get(scout)?;
        let owner = self.owners.get(scout)?.0;
        let gunner = self.mounted_gunners.remove(scout)?;
        let current_auto_attack = self
            .weapons
            .remove(scout)
            .map_or(gunner.auto_attack, |w| w.auto_attack);
        self.attack_targets.remove(scout);

        let scout_r = self.radii.get(scout).map_or(UnitKind::Scout.def().radius, |r| r.0);
        let soldier_r = UnitKind::Soldier.def().radius;
        let offset = scout_r + soldier_r + 0.15;
        let mut spawn_pos = None;
        for i in 0..8 {
            let angle = (i as f32) * std::f32::consts::FRAC_PI_4;
            let cand = self.map.clamp(
                Position {
                    x: scout_pos.x + angle.cos() * offset,
                    z: scout_pos.z + angle.sin() * offset,
                },
                soldier_r,
            );
            if self.map.is_passable(cand) {
                spawn_pos = Some(cand);
                break;
            }
        }
        let pos = spawn_pos
            .or_else(|| self.map.nearest_passable(self.map.clamp(scout_pos, soldier_r)))
            .unwrap_or(scout_pos);

        let soldier = self.spawn_unit(UnitKind::Soldier, pos, owner);
        if let Some(h) = self.healths.get_mut(soldier) {
            h.max = gunner.max_hp.max(1);
            h.current = gunner.hp.clamp(1, h.max);
        }
        if let Some(w) = self.weapons.get_mut(soldier) {
            w.auto_attack = current_auto_attack;
        }
        Some(soldier)
    }

    /// Unloads all Soldiers currently boarded inside `transporter`, spawning them in a neat
    /// passable ring around the vehicle (starting behind the rear boarding ramp) with preserved
    /// health and fire stance.
    pub fn unload_transport(&mut self, transporter: Entity) -> Vec<Entity> {
        if !self.has_transport_passengers(transporter)
            || self.healths.get(transporter).is_some_and(|h| h.current <= 0)
        {
            return Vec::new();
        }
        let Some(&tp_pos) = self.positions.get(transporter) else {
            return Vec::new();
        };
        let Some(owner) = self.owners.get(transporter).map(|o| o.0) else {
            return Vec::new();
        };
        let Some(cargo) = self.transport_cargo.remove(transporter) else {
            return Vec::new();
        };

        let tp_r = self
            .radii
            .get(transporter)
            .map_or(UnitKind::Transporter.def().radius, |r| r.0);
        let soldier_r = UnitKind::Soldier.def().radius;
        // Start unloading behind the Transporter's rear ramp (`-forward = (-sin(yaw), -cos(yaw))`), fanning symmetrically.
        let rear_angle = self
            .facings
            .get(transporter)
            .map(|f| (-f.0.cos()).atan2(-f.0.sin()))
            .unwrap_or(std::f32::consts::PI);

        // Two concentric rings of candidate unload slots (8 inner + 12 outer = 20 candidates for up to 12 Soldiers).
        let rings = [
            (8usize, tp_r + soldier_r + 0.18),
            (12usize, tp_r + soldier_r + 0.85),
        ];
        let mut slots: Vec<Position> = Vec::with_capacity(20);
        for (count, radius) in rings {
            for i in 0..count {
                // Alternate left/right around rear_angle: 0, +1, -1, +2, -2, ...
                let step = if i == 0 {
                    0.0
                } else {
                    let k = ((i + 1) / 2) as f32;
                    if i % 2 == 1 { k } else { -k }
                };
                let angle = rear_angle + step * (std::f32::consts::TAU / count as f32);
                let cand = self.map.clamp(
                    Position {
                        x: tp_pos.x + angle.cos() * radius,
                        z: tp_pos.z + angle.sin() * radius,
                    },
                    soldier_r,
                );
                if self.map.is_passable(cand) {
                    slots.push(cand);
                }
            }
        }
        let fallback = self
            .map
            .nearest_passable(self.map.clamp(tp_pos, soldier_r))
            .unwrap_or(tp_pos);

        let mut spawned = Vec::with_capacity(cargo.passengers.len());
        for (idx, p) in cargo.passengers.into_iter().enumerate() {
            let pos = if slots.is_empty() {
                fallback
            } else {
                slots[idx % slots.len()]
            };
            let soldier = self.spawn_unit(UnitKind::Soldier, pos, owner);
            if let Some(h) = self.healths.get_mut(soldier) {
                h.max = p.max_hp.max(1);
                h.current = p.hp.clamp(1, h.max);
            }
            if let Some(w) = self.weapons.get_mut(soldier) {
                w.auto_attack = p.auto_attack;
            }
            spawned.push(soldier);
        }
        spawned
    }

    /// True if `e` has movement speed and is not currently anchoring or anchored to the ground.
    pub fn can_move(&self, e: Entity) -> bool {
        self.speeds.get(e).is_some()
            && self.anchors.get(e).is_none_or(|a| a.phase == AnchorPhase::Mobile)
    }

    /// Current credit balance for `player` (defaults to 0).
    pub fn credits(&self, player: u8) -> u32 {
        self.credits.get(&player).copied().unwrap_or(0)
    }

    /// Credits `amount` to `player`'s balance.
    pub fn add_credits(&mut self, player: u8, amount: u32) {
        if amount == 0 {
            return;
        }
        let entry = self.credits.entry(player).or_insert(0);
        *entry = entry.saturating_add(amount);
    }

    /// Deducts `amount` from `player`'s balance if sufficient credits exist; returns `true` on success.
    pub fn spend_credits(&mut self, player: u8, amount: u32) -> bool {
        if amount == 0 {
            return true;
        }
        let Some(entry) = self.credits.get_mut(&player) else {
            return false;
        };
        if *entry < amount {
            return false;
        }
        *entry -= amount;
        true
    }

    /// Construction, upgrade, and unit production speed multiplier for `player` (defaults to `1.0`).
    pub fn build_speed(&self, player: u8) -> f32 {
        self.build_speeds.get(&player).copied().unwrap_or(1.0)
    }

    /// Sets the construction, upgrade, and unit production speed multiplier for `player` (`> 1.0` = faster).
    pub fn set_build_speed(&mut self, player: u8, multiplier: f32) {
        self.build_speeds.insert(player, multiplier.max(0.1));
    }

    /// Returns the nearest Extraction / Export Zone to `from` (deterministic tie-break by coordinates).
    pub fn nearest_export_zone(&self, from: Position) -> Option<ExportZone> {
        let mut best: Option<(ExportZone, f32)> = None;
        for &zone in &self.export_zones {
            let dx = zone.center.x - from.x;
            let dz = zone.center.z - from.z;
            let d2 = dx * dx + dz * dz;
            let better = match best {
                None => true,
                Some((bz, bd2)) => {
                    d2 < bd2 - 1e-4
                        || ((d2 - bd2).abs() <= 1e-4
                            && (zone.center.x, zone.center.z) < (bz.center.x, bz.center.z))
                }
            };
            if better {
                best = Some((zone, d2));
            }
        }
        best.map(|(z, _)| z)
    }

    /// True if `pos` lies inside any shared Export Zone.
    #[allow(dead_code)]
    pub fn is_in_export_zone(&self, pos: Position) -> bool {
        self.export_zones.iter().any(|z| z.contains_export(pos))
    }

    /// True if `pos` lies inside any Armistice Zone encompassing an Export Zone.
    pub fn is_in_armistice_zone(&self, pos: Position) -> bool {
        self.export_zones.iter().any(|z| z.contains_armistice(pos))
    }

    /// True if alive entity `e` is currently positioned inside the shared Export Zone.
    #[allow(dead_code)]
    pub fn is_entity_in_export_zone(&self, e: Entity) -> bool {
        self.entities.is_alive(e)
            && self.positions.get(e).is_some_and(|&p| self.is_in_export_zone(p))
    }

    /// True if alive entity `e` is currently positioned inside the Armistice Zone.
    pub fn is_entity_in_armistice_zone(&self, e: Entity) -> bool {
        self.entities.is_alive(e)
            && self.positions.get(e).is_some_and(|&p| self.is_in_armistice_zone(p))
    }

    /// True if `e` is not under construction, has a weapon with remaining ammunition,
    /// (if deployable) is currently anchored, and is not inside the Armistice Zone.
    pub fn can_fire(&self, e: Entity) -> bool {
        self.construction.get(e).is_none()
            && self.weapons.get(e).is_some_and(Weapon::has_ammo)
            && self.anchors.get(e).is_none_or(|a| a.phase == AnchorPhase::Anchored)
            && !self.is_entity_in_armistice_zone(e)
    }

    /// True if `pos` is within the resupply radius of at least one completed, alive Depot owned by `owner`.
    pub fn is_near_friendly_depot(&self, owner: u8, pos: Position) -> bool {
        for (e, b) in self.buildings.iter() {
            if !self.entities.is_alive(e)
                || self.construction.get(e).is_some()
                || self.owners.get(e).map(|o| o.0) != Some(owner)
                || self.healths.get(e).is_some_and(|h| h.current <= 0)
            {
                continue;
            }
            let range = b.kind.def().resupply_range;
            if range <= 0.0 {
                continue;
            }
            if let Some(&bpos) = self.positions.get(e) {
                let dx = pos.x - bpos.x;
                let dz = pos.z - bpos.z;
                if dx * dx + dz * dz <= range * range {
                    return true;
                }
            }
        }
        false
    }

    /// Applies damage to `e` and triggers retaliatory auto-fire mode on any armed unit hit.
    pub fn apply_damage(&mut self, e: Entity, amount: i32) {
        if amount <= 0 || !self.entities.is_alive(e) {
            return;
        }
        let Some(health) = self.healths.get_mut(e) else {
            return;
        };
        health.current -= amount;
        if let Some(wpn) = self.weapons.get_mut(e) {
            wpn.trigger_retaliation();
        }
    }

    pub fn alloc_formation_id(&mut self) -> FormationId {
        let id = FormationId(self.next_formation_id);
        self.next_formation_id += 1;
        id
    }

    pub fn unit_formation_kind(&self, e: Entity) -> Option<FormationKind> {
        let &fid = self.formation_members.get(e)?;
        self.formations.get(&fid).map(|g| g.kind)
    }

    /// Detaches `e` from its formation group, dissolving the group if fewer than 2 members remain.
    pub fn detach_from_formation(&mut self, e: Entity) {
        let Some(fid) = self.formation_members.remove(e) else {
            return;
        };
        let Some(mut group) = self.formations.remove(&fid) else {
            return;
        };
        group.members.retain(|m| m.entity != e);
        if group.members.len() < 2 {
            for m in group.members {
                self.formation_members.remove(m.entity);
                if self.entities.is_alive(m.entity) {
                    if let Some(target) = group.target {
                        self.move_targets.insert(m.entity, MoveTarget(target));
                        self.paths.remove(m.entity);
                        if !group.queue.is_empty() {
                            self.move_queues.insert(m.entity, MoveQueue(group.queue.clone()));
                        }
                    }
                }
            }
        } else {
            if group.target.is_none() {
                let remaining: Vec<Entity> = group.members.iter().map(|m| m.entity).collect();
                let new_anchor = compute_centroid(self, &remaining);
                group.anchor = new_anchor;
                group.prev_anchor = new_anchor;
            }
            for m in &mut group.members {
                m.settled = false;
            }
            self.formations.insert(fid, group);
        }
    }

    /// True if `e` has an active individual MoveTarget or is actively moving within a formation.
    pub fn is_unit_moving(&self, e: Entity) -> bool {
        if self.move_targets.get(e).is_some() {
            return true;
        }
        let Some(&fid) = self.formation_members.get(e) else {
            return false;
        };
        let Some(group) = self.formations.get(&fid) else {
            return false;
        };
        if group.target.is_some() {
            return true;
        }
        let Some(idx) = group.member_index(e) else {
            return false;
        };
        if group.members[idx].settled {
            return false;
        }
        let Some(&pos) = self.positions.get(e) else {
            return false;
        };
        let radius = self.radii.get(e).map_or(MAX_UNIT_RADIUS, |r| r.0);
        let slot = group.slot_world_pos(&self.map, idx, radius);
        let dx = slot.x - pos.x;
        let dz = slot.z - pos.z;
        dx * dx + dz * dz > SLOT_ARRIVE_EPS * SLOT_ARRIVE_EPS
    }

    /// Returns the unit's desired formation slot if it belongs to a stationary (forming) group
    /// and has not yet settled.
    pub fn formation_idle_slot(&self, e: Entity) -> Option<Position> {
        let &fid = self.formation_members.get(e)?;
        let group = self.formations.get(&fid)?;
        if group.target.is_some() {
            return None;
        }
        let idx = group.member_index(e)?;
        if group.members[idx].settled {
            return None;
        }
        let radius = self.radii.get(e).map_or(MAX_UNIT_RADIUS, |r| r.0);
        Some(group.slot_world_pos(&self.map, idx, radius))
    }

    pub fn settle_formation_member(&mut self, e: Entity) {
        let Some(&fid) = self.formation_members.get(e) else {
            return;
        };
        if let Some(group) = self.formations.get_mut(&fid) {
            if let Some(m) = group.members.iter_mut().find(|m| m.entity == e) {
                m.settled = true;
                m.detour = None;
            }
        }
    }

    /// True if world position `pos` is currently within visible range of at least one unit owned by `viewer`.
    pub fn is_pos_visible_to(&self, viewer: u8, pos: Position) -> bool {
        self.fog.is_visible(viewer, &self.map, pos)
    }

    /// True if `e` is alive and visible to `viewer` (own units are always visible; others require active vision).
    pub fn is_unit_visible_to(&self, viewer: u8, e: Entity) -> bool {
        if !self.entities.is_alive(e) {
            return false;
        }
        if self.owners.get(e).map(|o| o.0) == Some(viewer) {
            return true;
        }
        self.positions
            .get(e)
            .is_some_and(|&p| self.fog.is_visible(viewer, &self.map, p))
    }

    /// Convenience helper for local-player rendering, selection, and targeting checks.
    pub fn is_unit_visible_to_local(&self, e: Entity) -> bool {
        self.is_unit_visible_to(LOCAL_PLAYER, e)
    }

    /// True if `viewer` owns at least one completed, alive building with radar coverage at `pos`.
    pub fn has_radar_coverage_at(&self, viewer: u8, pos: Position) -> bool {
        for (e, b) in self.buildings.iter() {
            if !self.entities.is_alive(e)
                || self.construction.get(e).is_some()
                || self.owners.get(e).map(|o| o.0) != Some(viewer)
                || self.healths.get(e).is_some_and(|h| h.current <= 0)
            {
                continue;
            }
            let range = b.kind.def().radar_range;
            if range <= 0.0 {
                continue;
            }
            if range.is_infinite() {
                return true;
            }
            if let Some(&rpos) = self.positions.get(e) {
                let dx = pos.x - rpos.x;
                let dz = pos.z - rpos.z;
                if dx * dx + dz * dz <= range * range {
                    return true;
                }
            }
        }
        false
    }

    /// True if `e` is an alive enemy currently hidden from `viewer`'s direct sight
    /// (in black or grey fog of war) but detected by `viewer`'s active Radar.
    pub fn is_radar_blip_for(&self, viewer: u8, e: Entity) -> bool {
        if !self.entities.is_alive(e) || self.healths.get(e).is_some_and(|h| h.current <= 0) {
            return false;
        }
        if self.owners.get(e).map(|o| o.0) == Some(viewer) {
            return false;
        }
        if self.is_unit_visible_to(viewer, e) {
            return false;
        }
        self.positions
            .get(e)
            .is_some_and(|&pos| self.has_radar_coverage_at(viewer, pos))
    }

    /// Convenience helper for local-player radar blip rendering.
    pub fn is_radar_blip_for_local(&self, e: Entity) -> bool {
        self.is_radar_blip_for(LOCAL_PLAYER, e)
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
        world.add_credits(0, STARTING_CREDITS);
        world.add_credits(1, STARTING_CREDITS);

        // Player (owner 0): all 7 kinds (3 Scouts, 2 Soldiers, 1 Transporter, 2 Light Tanks, 1 Heavy Tank, 1 Artillery, 1 Rocket Launcher)
        world.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0);
        world.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -6.5 }, 0);
        world.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -4.5 }, 0);
        world.spawn_unit(UnitKind::Transporter, Position { x: -8.5, z: -7.5 }, 0);
        world.spawn_unit(UnitKind::LightTank, Position { x: -8.5, z: -5.5 }, 0);
        world.spawn_unit(UnitKind::Soldier, Position { x: -6.5, z: -9.5 }, 0);
        world.spawn_unit(UnitKind::Soldier, Position { x: -6.5, z: -7.5 }, 0);
        world.spawn_unit(UnitKind::LightTank, Position { x: -6.5, z: -5.5 }, 0);
        world.spawn_unit(UnitKind::HeavyTank, Position { x: -4.5, z: -8.5 }, 0);
        world.spawn_unit(UnitKind::Artillery, Position { x: -12.5, z: -7.5 }, 0);
        world.spawn_unit(UnitKind::RocketLauncher, Position { x: -12.5, z: -5.5 }, 0);

        // Enemy (owner 1): 2 Scouts, 2 Light Tanks, 1 Transporter, 1 Heavy Tank, 1 Artillery, 1 Rocket Launcher
        world.spawn_unit(UnitKind::Scout, Position { x: 12.5, z: 6.5 }, 1);
        world.spawn_unit(UnitKind::Scout, Position { x: 14.5, z: 6.5 }, 1);
        world.spawn_unit(UnitKind::Transporter, Position { x: 12.5, z: 8.5 }, 1);
        world.spawn_unit(UnitKind::LightTank, Position { x: 14.5, z: 8.5 }, 1);
        world.spawn_unit(UnitKind::LightTank, Position { x: 13.5, z: 7.5 }, 1);
        world.spawn_unit(UnitKind::HeavyTank, Position { x: 13.5, z: 9.5 }, 1);
        world.spawn_unit(UnitKind::Artillery, Position { x: 15.5, z: 8.5 }, 1);
        world.spawn_unit(UnitKind::RocketLauncher, Position { x: 15.5, z: 6.5 }, 1);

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
        movement::snapshot_facings(&mut self.world);
        formation_sys::snapshot_anchors(&mut self.world);
        combat::snapshot_projectiles(&mut self.world);
        export_zone::snapshot_helicopter(&mut self.world);
        construction::update_construction(&mut self.world);
        update_mounting(&mut self.world);
        combat::update_combat(&mut self.world);
        routing::assign_paths(&mut self.world);
        formation_sys::update_formations(&mut self.world);
        movement::movement(&mut self.world);
        separation::separation(&mut self.world);
        combat::update_projectiles(&mut self.world);
        cleanup::cleanup(&mut self.world);
        export_zone::update_helicopter(&mut self.world);
        fog_sys::update_fog(&mut self.world);

        self.tick_count += 1;
    }
}

/// Advances Soldiers with an active `MountTarget`: tracks the target Scout or Transporter as it moves
/// and boards it once within range. Cancels cleanly if the vehicle dies or fills up.
fn update_mounting(w: &mut World) {
    let mut orders: Vec<(Entity, Entity)> = w
        .mount_targets
        .iter()
        .map(|(soldier, mt)| (soldier, mt.0))
        .collect();
    orders.sort_by_key(|(s, _)| s.index);

    for (soldier, vehicle) in orders {
        if !w.can_board_vehicle(soldier, vehicle) {
            w.mount_targets.remove(soldier);
            w.move_targets.remove(soldier);
            w.paths.remove(soldier);
            continue;
        }
        let (Some(&s_pos), Some(&v_pos)) = (w.positions.get(soldier), w.positions.get(vehicle)) else {
            w.mount_targets.remove(soldier);
            continue;
        };
        let s_r = w.radii.get(soldier).map_or(UnitKind::Soldier.def().radius, |r| r.0);
        let v_r = w.radii.get(vehicle).map_or(MAX_UNIT_RADIUS, |r| r.0);
        let board_range = s_r + v_r + 0.5;
        let dx = v_pos.x - s_pos.x;
        let dz = v_pos.z - s_pos.z;
        if dx * dx + dz * dz <= board_range * board_range {
            match w.kinds.get(vehicle) {
                Some(UnitKind::Scout) => {
                    w.mount_soldier_into_scout(soldier, vehicle);
                }
                Some(UnitKind::Transporter) => {
                    w.board_soldier_into_transport(soldier, vehicle);
                }
                _ => {
                    w.mount_targets.remove(soldier);
                }
            }
            continue;
        }

        // Keep chasing the vehicle; repath only when the target has shifted noticeably.
        let needs_repath = match w.move_targets.get(soldier) {
            None => true,
            Some(mt) => {
                let tdx = v_pos.x - mt.0.x;
                let tdz = v_pos.z - mt.0.z;
                tdx * tdx + tdz * tdz > 0.5 * 0.5
            }
        };
        if needs_repath {
            let dest = w
                .map
                .nearest_passable(w.map.clamp(v_pos, s_r))
                .unwrap_or(v_pos);
            w.move_targets.insert(soldier, MoveTarget(dest));
            w.paths.remove(soldier);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_routes_through_the_gap_and_arrives() {
        let mut sim = Sim::new();
        sim.world.map = map::generate::test_map();
        // Pure routing test: remove enemy units so combat doesn't destroy the scouting unit
        let enemies: Vec<Entity> = sim
            .world
            .owners
            .iter()
            .filter(|(_, o)| o.0 != 0)
            .map(|(e, _)| e)
            .collect();
        for enemy in enemies {
            sim.world.despawn(enemy);
        }
        let e = sim.world.positions.iter().next().unwrap().0;

        // tile (24, 21): east of the ridge, south of the lake
        let target = Position { x: 8.5, z: 5.5 };
        sim.push_command(Command::Move { units: vec![e], target, append: false });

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
    fn unit_routes_around_rtsmap_plateau_ring() {
        let mut sim = Sim {
            world: World::new(),
            tick_count: 0,
            pending_commands: Vec::new(),
        };
        // Opposite sides of the rock cliff ring (which spans x = -7.5..8.5, z = -0.5..24.5)
        let start = Position { x: -14.5, z: 10.5 };
        let target = Position { x: 14.5, z: 10.5 };
        let e = sim.world.spawn_unit(UnitKind::Scout, start, 0);
        sim.push_command(Command::Move { units: vec![e], target, append: false });

        for _ in 0..600 {
            sim.tick();
            let p = *sim.world.positions.get(e).unwrap();
            assert!(
                sim.world.map.is_passable(p),
                "unit walked onto rock cliff ring at {:?}",
                (p.x, p.z)
            );
        }

        let p = *sim.world.positions.get(e).unwrap();
        assert!((p.x - target.x).abs() < 0.05 && (p.z - target.z).abs() < 0.05);
    }

    #[test]
    fn queued_move_commands_visit_each_waypoint_in_order() {
        let mut sim = Sim {
            world: World::new(),
            tick_count: 0,
            pending_commands: Vec::new(),
        };
        let e = sim.world.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0);
        let wp_a = Position { x: -7.5, z: -8.5 };
        let wp_b = Position { x: -7.5, z: -5.5 };
        let wp_c = Position { x: -10.5, z: -5.5 };

        sim.push_command(Command::Move { units: vec![e], target: wp_a, append: true });
        sim.push_command(Command::Move { units: vec![e], target: wp_b, append: true });
        sim.push_command(Command::Move { units: vec![e], target: wp_c, append: true });

        let mut reached_a = false;
        let mut reached_b = false;
        for _ in 0..200 {
            sim.tick();
            let p = *sim.world.positions.get(e).unwrap();
            if (p.x - wp_a.x).abs() < 0.15 && (p.z - wp_a.z).abs() < 0.15 {
                reached_a = true;
            }
            if reached_a && (p.x - wp_b.x).abs() < 0.15 && (p.z - wp_b.z).abs() < 0.15 {
                reached_b = true;
            }
        }

        let p = *sim.world.positions.get(e).unwrap();
        assert!(reached_a, "unit should visit waypoint A first");
        assert!(reached_b, "unit should visit waypoint B after A");
        assert!((p.x - wp_c.x).abs() < 0.01 && (p.z - wp_c.z).abs() < 0.01);
        assert!(sim.world.move_queues.get(e).is_none());
        assert!(sim.world.move_targets.get(e).is_none());
        assert!(sim.world.paths.get(e).is_none());
    }

    #[test]
    fn non_append_move_clears_existing_move_queue() {
        let mut sim = Sim {
            world: World::new(),
            tick_count: 0,
            pending_commands: Vec::new(),
        };
        let e = sim.world.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0);
        sim.push_command(Command::Move { units: vec![e], target: Position { x: -7.5, z: -8.5 }, append: true });
        sim.push_command(Command::Move { units: vec![e], target: Position { x: -7.5, z: -5.5 }, append: true });
        sim.tick();
        assert!(sim.world.move_queues.get(e).is_some());

        let override_target = Position { x: -12.5, z: -8.5 };
        sim.push_command(Command::Move { units: vec![e], target: override_target, append: false });
        sim.tick();
        assert!(sim.world.move_queues.get(e).is_none());
        let mt = sim.world.move_targets.get(e).unwrap().0;
        assert_eq!((mt.x, mt.z), (override_target.x, override_target.z));
    }

    #[test]
    fn spawn_assembles_all_components() {
        let mut w = World::new();
        let e = w.spawn_unit(UnitKind::LightTank, Position { x: -10.5, z: -8.5 }, 1);
        let def = UnitKind::LightTank.def();

        assert!(w.entities.is_alive(e));
        assert!(w.positions.get(e).is_some());
        assert!(w.prev_positions.get(e).is_some());
        assert!(w.facings.get(e).is_some());
        assert!(w.prev_facings.get(e).is_some());
        assert_eq!(w.turn_speeds.get(e).unwrap().0, def.turn_speed.unwrap());
        assert!(w.weapons.get(e).is_some());
        assert_eq!(w.speeds.get(e).unwrap().0, def.speed);
        assert_eq!(w.owners.get(e).unwrap().0, 1);
        assert_eq!(*w.kinds.get(e).unwrap(), UnitKind::LightTank);
        assert_eq!(
            *w.healths.get(e).unwrap(),
            Health { current: def.max_hp, max: def.max_hp }
        );
        assert_eq!(w.radii.get(e).unwrap().0, def.radius);

        // Transporter turns like a vehicle, spawns unarmed, and starts with 0 passengers
        let tp = w.spawn_unit(UnitKind::Transporter, Position { x: -8.5, z: -8.5 }, 0);
        assert!(w.facings.get(tp).is_some());
        assert_eq!(w.turn_speeds.get(tp).unwrap().0, UnitKind::Transporter.def().turn_speed.unwrap());
        assert!(w.weapons.get(tp).is_none(), "Transporter should spawn unarmed");
        assert_eq!(w.transport_passenger_count(tp), 0);

        // Agile units (Scout, Soldier) do not get facing/turn components; Scouts spawn unarmed until mounted
        let scout = w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -6.5 }, 0);
        let soldier = w.spawn_unit(UnitKind::Soldier, Position { x: -8.5, z: -6.5 }, 0);
        assert!(w.facings.get(scout).is_none());
        assert!(w.turn_speeds.get(scout).is_none());
        assert!(w.weapons.get(scout).is_none(), "unmounted Scout should spawn unarmed");
        assert!(w.facings.get(soldier).is_none());
        assert!(w.turn_speeds.get(soldier).is_none());
        assert_eq!(
            w.weapons.get(soldier).unwrap().def.projectile,
            defs::ProjectileKind::MachineGunBullet
        );
    }

    #[test]
    fn soldier_mounts_scout_to_equip_mg_and_dismounts_preserving_hp() {
        let mut sim = Sim::new();
        sim.world.map = map::generate::test_map();
        let all: Vec<Entity> = sim.world.positions.iter().map(|(e, _)| e).collect();
        for e in all {
            sim.world.despawn(e);
        }

        let scout = sim.world.spawn_unit(UnitKind::Scout, Position { x: -6.0, z: -8.0 }, 0);
        let s1 = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -10.0, z: -8.0 }, 0);
        let s2 = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -11.5, z: -8.0 }, 0);
        sim.world.healths.get_mut(s1).unwrap().current = 63;

        assert!(!sim.world.is_scout_mounted(scout));
        assert!(sim.world.weapons.get(scout).is_none());

        // Order both Soldiers to mount the same Scout; closest arrives first and boards it
        sim.push_command(Command::MountScout { units: vec![s1, s2], scout });
        for _ in 0..80 {
            sim.tick();
            if sim.world.is_scout_mounted(scout) {
                break;
            }
        }
        // One extra tick so the second Soldier cancels its now-obsolete mount order
        sim.tick();

        assert!(sim.world.is_scout_mounted(scout), "Scout should be mounted once Soldier arrives");
        assert!(!sim.world.entities.is_alive(s1), "boarding Soldier should enter the Scout");
        assert!(sim.world.entities.is_alive(s2), "second Soldier should remain on foot");
        assert!(sim.world.mount_targets.get(s2).is_none(), "second Soldier mount order should cancel");
        assert_eq!(
            sim.world.weapons.get(scout).expect("mounted Scout gets MG").def.projectile,
            defs::ProjectileKind::MachineGunBullet
        );

        // Dismounting strips the Scout's MG and spawns the Soldier beside it with preserved HP
        sim.push_command(Command::DismountScout { units: vec![scout] });
        sim.tick();

        assert!(!sim.world.is_scout_mounted(scout));
        assert!(sim.world.weapons.get(scout).is_none(), "dismounted Scout should lose its MG");
        let dismounted = sim
            .world
            .kinds
            .iter()
            .filter(|&(e, &k)| k == UnitKind::Soldier && e != s2)
            .map(|(e, _)| e)
            .next()
            .expect("dismounted Soldier should spawn beside the Scout");
        assert_eq!(sim.world.healths.get(dismounted).unwrap().current, 63);
        let sp = *sim.world.positions.get(scout).unwrap();
        let dp = *sim.world.positions.get(dismounted).unwrap();
        let sep = (dp.x - sp.x).hypot(dp.z - sp.z);
        assert!(sep > 0.3 && sep < 2.0, "dismounted Soldier should spawn right next to Scout (dist={sep})");
    }

    #[test]
    fn transporter_boards_up_to_12_soldiers_and_unloads_preserving_hp_and_stance() {
        let mut sim = Sim::new();
        sim.world.map = map::generate::test_map();
        let all: Vec<Entity> = sim.world.positions.iter().map(|(e, _)| e).collect();
        for e in all {
            sim.world.despawn(e);
        }

        let tp = sim.world.spawn_unit(UnitKind::Transporter, Position { x: -4.0, z: -8.0 }, 0);
        // Spawn 14 allied Soldiers nearby + 1 enemy Soldier (which must be rejected)
        let mut soldiers = Vec::new();
        for i in 0..14 {
            let col = (i % 5) as f32;
            let row = (i / 5) as f32;
            let s = sim.world.spawn_unit(
                UnitKind::Soldier,
                Position { x: -8.0 - col * 0.9, z: -9.5 + row * 1.1 },
                0,
            );
            sim.world.healths.get_mut(s).unwrap().current = 40 + (i as i32) * 4;
            sim.world.weapons.get_mut(s).unwrap().auto_attack = i % 2 == 0;
            soldiers.push(s);
        }
        let enemy_soldier = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -3.5, z: -8.0 }, 1);
        assert!(!sim.world.can_board_transport(enemy_soldier, tp));
        assert!(!sim.world.board_soldier_into_transport(enemy_soldier, tp));
        sim.world.despawn(enemy_soldier);

        // Order all 14 Soldiers to board the Transporter; first 12 board, remaining 2 cancel cleanly
        sim.push_command(Command::MountScout { units: soldiers.clone(), scout: tp });
        for _ in 0..240 {
            sim.tick();
            if sim.world.transport_passenger_count(tp) == TRANSPORTER_CAPACITY {
                break;
            }
        }
        // One extra tick so the 2 overflow Soldiers cancel their obsolete mount targets
        sim.tick();

        assert_eq!(sim.world.transport_passenger_count(tp), 12, "Transporter must board 12 Soldiers");
        let still_on_foot: Vec<Entity> = soldiers
            .iter()
            .copied()
            .filter(|&s| sim.world.entities.is_alive(s))
            .collect();
        assert_eq!(still_on_foot.len(), 2, "2 overflow Soldiers should remain outside");
        for &s in &still_on_foot {
            assert!(sim.world.mount_targets.get(s).is_none(), "overflow Soldier mount order should cancel");
            assert!(!sim.world.can_board_transport(s, tp), "13th Soldier must not board full Transporter");
        }

        // Unload all 12 Soldiers via DismountScout command
        let expected_cargo = sim.world.transport_cargo.get(tp).unwrap().passengers.clone();
        sim.push_command(Command::DismountScout { units: vec![tp] });
        sim.tick();

        assert_eq!(sim.world.transport_passenger_count(tp), 0);
        let unloaded: Vec<Entity> = sim
            .world
            .kinds
            .iter()
            .filter(|&(e, &k)| k == UnitKind::Soldier && !still_on_foot.contains(&e))
            .map(|(e, _)| e)
            .collect();
        assert_eq!(unloaded.len(), 12, "all 12 Soldiers should unload onto the map");

        let mut unloaded_pairs: Vec<(i32, bool)> = unloaded
            .iter()
            .map(|&e| {
                (
                    sim.world.healths.get(e).unwrap().current,
                    sim.world.weapons.get(e).unwrap().auto_attack,
                )
            })
            .collect();
        let mut expected_pairs: Vec<(i32, bool)> = expected_cargo
            .iter()
            .map(|p| (p.hp, p.auto_attack))
            .collect();
        unloaded_pairs.sort();
        expected_pairs.sort();
        assert_eq!(unloaded_pairs, expected_pairs, "unloaded Soldiers must retain HP and auto-attack");

        let tp_pos = *sim.world.positions.get(tp).unwrap();
        for &u in &unloaded {
            let p = *sim.world.positions.get(u).unwrap();
            assert!(sim.world.map.is_passable(p), "unloaded Soldier must stand on passable terrain");
            let d = (p.x - tp_pos.x).hypot(p.z - tp_pos.z);
            assert!(d > 0.3 && d < 3.0, "unloaded Soldier should spawn near Transporter (dist={d})");
        }
    }

    #[test]
    fn cleanup_removes_only_dead_units() {
        let mut w = World::new();
        let a = w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0);
        let b = w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -6.5 }, 0);
        let c = w.spawn_unit(UnitKind::Transporter, Position { x: -8.5, z: -7.5 }, 0);

        w.healths.get_mut(b).unwrap().current = 0;
        cleanup::cleanup(&mut w);

        assert!(w.entities.is_alive(a));
        assert!(!w.entities.is_alive(b));
        assert!(w.entities.is_alive(c));
    }

    #[test]
    fn cleanup_leaves_no_ghost_components() {
        let mut w = World::new();
        let e = w.spawn_unit(UnitKind::Transporter, Position { x: -10.5, z: -8.5 }, 0);
        let passenger = w.spawn_unit(UnitKind::Soldier, Position { x: -10.5, z: -8.5 }, 0);
        assert!(w.board_soldier_into_transport(passenger, e));
        w.move_targets.insert(e, MoveTarget(Position { x: -8.5, z: -8.5 }));
        w.attack_targets.insert(e, AttackTarget::Ground(Position { x: -8.5, z: -8.5 }));
        w.move_queues.insert(e, MoveQueue(std::collections::VecDeque::from([Position { x: -6.5, z: -8.5 }])));
        routing::assign_paths(&mut w);
        assert!(w.paths.get(e).is_some());

        w.healths.get_mut(e).unwrap().current = -5;
        cleanup::cleanup(&mut w);

        assert!(!w.entities.is_alive(e));
        assert!(w.positions.get(e).is_none());
        assert!(w.prev_positions.get(e).is_none());
        assert!(w.facings.get(e).is_none());
        assert!(w.prev_facings.get(e).is_none());
        assert!(w.turn_speeds.get(e).is_none());
        assert!(w.weapons.get(e).is_none());
        assert!(w.transport_cargo.get(e).is_none());
        assert!(w.attack_targets.get(e).is_none());
        assert!(w.move_targets.get(e).is_none());
        assert!(w.move_queues.get(e).is_none());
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

        let reused = w.spawn_unit(UnitKind::Transporter, Position { x: -8.5, z: -7.5 }, 1);
        assert_eq!(reused.index, old.index);
        assert_ne!(reused.generation, old.generation);

        assert!(!w.entities.is_alive(old));
        assert!(w.positions.get(old).is_none());
        assert!(w.healths.get(old).is_none());
        assert!(w.kinds.get(old).is_none());

        assert!(w.entities.is_alive(reused));
        assert_eq!(*w.kinds.get(reused).unwrap(), UnitKind::Transporter);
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

    #[test]
    fn vehicles_rotate_toward_movement_direction_and_pivot_before_reversing() {
        for kind in [UnitKind::LightTank, UnitKind::Transporter, UnitKind::HeavyTank] {
            let mut sim = Sim {
                world: World::new(),
                tick_count: 0,
                pending_commands: Vec::new(),
            };
            // Player 0 tank spawns facing East (+X, yaw = +PI/2)
            let start = Position { x: -8.5, z: -7.5 };
            let tank = sim.world.spawn_unit(kind, start, 0);
            assert!((sim.world.facings.get(tank).unwrap().0 - FRAC_PI_2).abs() < 1e-5);

            // Order directly West (-X, 180 degrees behind)
            let west = Position { x: -12.5, z: -7.5 };
            sim.push_command(Command::Move { units: vec![tank], target: west, append: false });

            // On the first tick, the tank should pivot in place without sliding backwards
            sim.tick();
            let pos_t1 = *sim.world.positions.get(tank).unwrap();
            assert!(
                (pos_t1.x - start.x).abs() < 1e-4 && (pos_t1.z - start.z).abs() < 1e-4,
                "{kind:?} should pivot in place before moving 180° backwards"
            );
            let facing_t1 = *sim.world.facings.get(tank).unwrap();
            assert!(
                (facing_t1.0 - FRAC_PI_2).abs() > 0.05,
                "{kind:?} should begin rotating on the first tick"
            );

            // After arriving, it should be at `west` facing West (-PI/2)
            for _ in 0..200 {
                sim.tick();
            }
            let pos_end = *sim.world.positions.get(tank).unwrap();
            let facing_end = *sim.world.facings.get(tank).unwrap();
            let expected_west = Facing::from_dir(-1.0, 0.0);
            assert!(
                (pos_end.x - west.x).abs() < 0.01 && (pos_end.z - west.z).abs() < 0.01,
                "{kind:?} should arrive at west target"
            );
            assert!(
                facing_end.shortest_diff(expected_west).abs() < 1e-3,
                "{kind:?} should end facing West (-PI/2), got {}",
                facing_end.0
            );

            // Now move South (+Z, yaw = 0) and confirm facing updates to South
            let south = Position { x: -12.5, z: -4.5 };
            sim.push_command(Command::Move { units: vec![tank], target: south, append: false });
            for _ in 0..200 {
                sim.tick();
            }
            let facing_south = *sim.world.facings.get(tank).unwrap();
            let expected_south = Facing::from_dir(0.0, 1.0);
            assert!(
                facing_south.shortest_diff(expected_south).abs() < 1e-3,
                "{kind:?} should end facing South (0), got {}",
                facing_south.0
            );
        }
    }
}