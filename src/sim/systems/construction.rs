use std::f32::consts::FRAC_PI_2;

use crate::sim::components::{Facing, PrevFacing, TurnSpeed, Weapon};
use crate::sim::defs::{BuildingKind, BuildingUpgrade, MAX_UNIT_RADIUS};
use crate::sim::ecs::Entity;
use crate::sim::map::{Map, TileCoord};
use crate::sim::World;

/// Max elevation difference among a single tile's four corners to allow building on it.
pub const MAX_BUILD_TILE_SLOPE: f32 = 0.35;
/// Max elevation difference across all corners of a building's entire footprint.
pub const MAX_BUILD_FOOTPRINT_HEIGHT_SPAN: f32 = 0.45;

/// True if a single tile is in-bounds, passable (not rock/water), unoccupied by another structure,
/// and flat enough for construction.
pub fn is_tile_buildable(map: &Map, tile: TileCoord) -> bool {
    if !map.is_tile_passable(tile) {
        return false;
    }
    map.tile_slope(tile)
        .is_some_and(|slope| slope <= MAX_BUILD_TILE_SLOPE + 1e-4)
}

/// Checks whether a structure of `kind` can be placed with its top-left tile at `origin`.
///
/// Rejects footprints overlapping map edges, rock/cliff/water tiles, steep terrain, other
/// structures, or alive mobile units. When `viewer` is `Some(player)`, only units currently
/// visible to `player` are tested (preventing placement preview from leaking enemies in fog);
/// when `None`, all alive units are tested (authoritative sim validation).
pub fn can_place_building(
    world: &World,
    kind: BuildingKind,
    origin: TileCoord,
    viewer: Option<u8>,
) -> bool {
    let (fw, fd) = kind.def().footprint;
    if fw == 0 || fd == 0 {
        return false;
    }

    // 1. Footprint bounds & overall flatness
    let Some((min_h, max_h)) = world.map.footprint_height_bounds(origin, fw, fd) else {
        return false;
    };
    if max_h - min_h > MAX_BUILD_FOOTPRINT_HEIGHT_SPAN + 1e-4 {
        return false;
    }

    // 2. Every tile inside the footprint must be passable, unblocked, and non-steep
    for dz in 0..fd as i32 {
        for dx in 0..fw as i32 {
            let t = TileCoord { x: origin.x + dx, z: origin.z + dz };
            if !is_tile_buildable(&world.map, t) {
                return false;
            }
        }
    }

    // 3. No alive mobile unit may overlap the building's world-space footprint
    let (min_x, max_x, min_z, max_z) = world.map.footprint_world_bounds(origin, fw, fd);
    if world
        .export_zones
        .iter()
        .any(|z| z.overlaps_rect(min_x, max_x, min_z, max_z))
    {
        return false;
    }
    for (e, &pos) in world.positions.iter() {
        if !world.entities.is_alive(e) || world.buildings.get(e).is_some() {
            continue;
        }
        if world.healths.get(e).is_some_and(|h| h.current <= 0) {
            continue;
        }
        if let Some(v) = viewer {
            if !world.is_unit_visible_to(v, e) {
                continue;
            }
        }
        let r = world.radii.get(e).map_or(MAX_UNIT_RADIUS, |rad| rad.0);
        // Circle-vs-AABB intersection test
        let nearest_x = pos.x.clamp(min_x, max_x);
        let nearest_z = pos.z.clamp(min_z, max_z);
        let dx = pos.x - nearest_x;
        let dz = pos.z - nearest_z;
        if dx * dx + dz * dz < r * r {
            return false;
        }
    }

    true
}

/// Advances construction progress by one tick on all unfinished buildings and advances
/// in-progress structure upgrades. Health grows proportionally with construction; completed
/// upgrades attach their equipment (e.g. roof-mounted Machine Gun on Observation Tower).
pub fn update_construction(w: &mut World) {
    let mut completed: Vec<Entity> = Vec::new();
    let entities: Vec<Entity> = w.construction.iter().map(|(e, _)| e).collect();

    for e in entities {
        if !w.entities.is_alive(e) {
            continue;
        }
        if w.healths.get(e).is_some_and(|h| h.current <= 0) {
            continue;
        }

        let Some(c) = w.construction.get_mut(e) else {
            continue;
        };
        let prev_ticks = c.elapsed_ticks;
        let next_ticks = (prev_ticks + 1).min(c.total_ticks);
        c.elapsed_ticks = next_ticks;
        let c_copy = *c;

        if let Some(health) = w.healths.get_mut(e) {
            let prev_hp = c_copy.hp_at_tick(health.max, prev_ticks);
            let next_hp = c_copy.hp_at_tick(health.max, next_ticks);
            let delta = (next_hp - prev_hp).max(0);
            health.current = (health.current + delta).min(health.max);
        }

        if c_copy.is_complete() {
            completed.push(e);
        }
    }

    for e in completed {
        w.construction.remove(e);
    }

    // Advance active building upgrades
    let mut finished_upgrades: Vec<(Entity, BuildingUpgrade)> = Vec::new();
    let upgrading: Vec<Entity> = w.upgrades.iter().map(|(e, _)| e).collect();
    for e in upgrading {
        if !w.entities.is_alive(e) || w.healths.get(e).is_some_and(|h| h.current <= 0) {
            continue;
        }
        let Some(up) = w.upgrades.get_mut(e) else {
            continue;
        };
        up.elapsed_ticks = (up.elapsed_ticks + 1).min(up.total_ticks);
        if up.is_complete() {
            finished_upgrades.push((e, up.upgrade));
        }
    }

    for (e, upgrade) in finished_upgrades {
        w.upgrades.remove(e);
        if let Some(b) = w.buildings.get_mut(e) {
            b.apply_upgrade(upgrade);
        }
        let def = upgrade.def();
        if let Some(weapon_def) = def.weapon {
            w.weapons.insert(e, Weapon::new(weapon_def));
        }
        if let Some(turn_speed) = def.turn_speed {
            let owner = w.owners.get(e).map_or(0, |o| o.0);
            let initial = Facing(if owner == 1 { -FRAC_PI_2 } else { FRAC_PI_2 });
            w.facings.insert(e, initial);
            w.prev_facings.insert(e, PrevFacing(initial));
            w.turn_speeds.insert(e, TurnSpeed(turn_speed));
        }
    }

    // Advance active unit production queues on completed Barracks and Factories
    let mut produced: Vec<(Entity, crate::sim::defs::UnitKind)> = Vec::new();
    let mut empty_queues: Vec<Entity> = Vec::new();
    let producers: Vec<Entity> = w.production.iter().map(|(e, _)| e).collect();
    for e in producers {
        if !w.entities.is_alive(e)
            || w.construction.get(e).is_some()
            || w.healths.get(e).is_some_and(|h| h.current <= 0)
        {
            continue;
        }
        let Some(pq) = w.production.get_mut(e) else {
            continue;
        };
        let Some(front) = pq.queue.front_mut() else {
            empty_queues.push(e);
            continue;
        };
        front.elapsed_ticks = (front.elapsed_ticks + 1).min(front.total_ticks);
        if front.is_complete() {
            let kind = front.kind;
            pq.queue.pop_front();
            produced.push((e, kind));
            if pq.is_empty() {
                empty_queues.push(e);
            }
        }
    }

    for e in empty_queues {
        w.production.remove(e);
    }
    for (producer, kind) in produced {
        w.spawn_produced_unit(producer, kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{LOCAL_PLAYER, TICK_RATE};
    use crate::sim::commands::Command;
    use crate::sim::components::Position;
    use crate::sim::defs::UnitKind;
    use crate::sim::fog::{FogOfWar, FogState};
    use crate::sim::map::terrain::TerrainKind;
    use crate::sim::Sim;

    fn flat_sim(width: u32, depth: u32) -> Sim {
        let mut sim = Sim::new();
        let all: Vec<_> = sim.world.positions.iter().map(|(e, _)| e).collect();
        for e in all {
            sim.world.despawn(e);
        }
        sim.world.map = Map::from_tiles(width, depth, vec![TerrainKind::Grass; (width * depth) as usize]);
        sim.world.fog = FogOfWar::new(&sim.world.map);
        sim.world.export_zones.clear();
        sim
    }

    #[test]
    fn observation_tower_builds_slowly_over_one_minute_and_expands_vision() {
        let mut sim = flat_sim(60, 60);
        let origin = TileCoord { x: 29, z: 29 };
        let center = sim.world.map.footprint_center(origin, 2, 2);

        sim.push_command(Command::PlaceBuilding {
            kind: BuildingKind::ObservationTower,
            origin,
            owner: LOCAL_PLAYER,
        });
        sim.tick();

        let (tower, _) = sim.world.buildings.iter().next().expect("tower should spawn");
        let def = BuildingKind::ObservationTower.def();
        let total_ticks = (60.0 * TICK_RATE).round() as u32;
        assert_eq!(total_ticks, 1200);

        // After 1 tick: still under construction, HP near 10%, far point not yet visible
        let c1 = sim.world.construction.get(tower).expect("should be under construction");
        assert_eq!(c1.total_ticks, 1200);
        assert_eq!(c1.elapsed_ticks, 1);
        assert!(sim.world.healths.get(tower).unwrap().current < def.max_hp / 5);

        let far_point = Position { x: center.x + 18.0, z: center.z };
        assert_eq!(
            sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, center),
            FogState::Visible
        );
        assert_eq!(
            sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, far_point),
            FogState::Unexplored,
            "unfinished tower should only have small construction vision"
        );

        // Halfway (30s = 600 ticks total): still building at ~50%
        for _ in 1..600 {
            sim.tick();
        }
        let mid = sim.world.construction.get(tower).expect("halfway through 1 min build");
        assert!((mid.progress() - 0.5).abs() < 1e-3);
        assert_eq!(
            sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, far_point),
            FogState::Unexplored
        );

        // Remaining 600 ticks -> finishes at exactly 1200 ticks (60 seconds)
        for _ in 600..1200 {
            sim.tick();
        }
        assert!(
            sim.world.construction.get(tower).is_none(),
            "tower should finish after 1 minute (1200 ticks)"
        );
        assert_eq!(sim.world.healths.get(tower).unwrap().current, def.max_hp);
        assert_eq!(
            sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, far_point),
            FogState::Visible,
            "completed Observation Tower should reveal wide vision range"
        );
    }

    #[test]
    fn damage_during_construction_is_preserved_not_healed_away() {
        let mut sim = flat_sim(20, 20);
        let origin = TileCoord { x: 8, z: 8 };
        let tower = sim
            .world
            .spawn_building(BuildingKind::ObservationTower, origin, LOCAL_PLAYER)
            .expect("valid placement");
        let max_hp = BuildingKind::ObservationTower.def().max_hp;

        // Build halfway, then apply 50 damage
        for _ in 0..600 {
            sim.tick();
        }
        sim.world.apply_damage(tower, 50);

        // Finish remaining construction
        for _ in 0..600 {
            sim.tick();
        }
        assert!(sim.world.construction.get(tower).is_none());
        assert_eq!(
            sim.world.healths.get(tower).unwrap().current,
            max_hp - 50,
            "damage dealt during construction must remain after completion"
        );
    }

    #[test]
    fn placement_rejects_rocks_water_steep_ground_other_structures_units_and_bounds() {
        let mut sim = flat_sim(12, 12);
        let mut tiles = vec![TerrainKind::Grass; 144];
        let mut heights = vec![0.0_f32; 144];

        // Rock tile at (2, 2)
        tiles[2 * 12 + 2] = TerrainKind::Rock;
        // Water tile at (5, 2)
        tiles[2 * 12 + 5] = TerrainKind::Water;
        // Steep hill/cliff ramp around x >= 8 (height jumps by 2.0)
        for z in 0..12 {
            for x in 8..12 {
                heights[z * 12 + x] = (x - 7) as f32 * 0.7;
            }
        }
        sim.world.map = Map::from_tiles_and_heights(12, 12, tiles, heights);

        // Flat grass at (0, 6) is valid for 2x2 ObservationTower
        assert!(can_place_building(&sim.world, BuildingKind::ObservationTower, TileCoord { x: 0, z: 6 }, None));
        // Overlapping Rock at (2, 2) is invalid
        assert!(!can_place_building(&sim.world, BuildingKind::ObservationTower, TileCoord { x: 1, z: 1 }, None));
        // Overlapping Water at (5, 2) is invalid
        assert!(!can_place_building(&sim.world, BuildingKind::ObservationTower, TileCoord { x: 4, z: 2 }, None));
        // Steep ground at (8, 5) is invalid even though terrain kind is Grass
        assert_eq!(sim.world.map.kind_at(TileCoord { x: 8, z: 5 }), Some(TerrainKind::Grass));
        assert!(!can_place_building(&sim.world, BuildingKind::ObservationTower, TileCoord { x: 8, z: 5 }, None));
        // Out of map bounds is invalid
        assert!(!can_place_building(&sim.world, BuildingKind::ObservationTower, TileCoord { x: 11, z: 6 }, None));
        assert!(!can_place_building(&sim.world, BuildingKind::ObservationTower, TileCoord { x: -1, z: 6 }, None));

        // Existing building blocks overlapping placement, allows adjacent placement
        let b = sim
            .world
            .spawn_building(BuildingKind::ObservationTower, TileCoord { x: 0, z: 6 }, LOCAL_PLAYER)
            .expect("first building should place");
        assert!(!can_place_building(&sim.world, BuildingKind::ObservationTower, TileCoord { x: 0, z: 6 }, None));
        assert!(!can_place_building(&sim.world, BuildingKind::ObservationTower, TileCoord { x: 1, z: 7 }, None));
        assert!(can_place_building(&sim.world, BuildingKind::ObservationTower, TileCoord { x: 2, z: 6 }, None));

        // Alive unit blocks placement over its tile
        let unit_pos = sim.world.map.tile_center(TileCoord { x: 3, z: 9 });
        sim.world.spawn_unit(UnitKind::Scout, unit_pos, LOCAL_PLAYER);
        assert!(!can_place_building(&sim.world, BuildingKind::ObservationTower, TileCoord { x: 2, z: 8 }, None));

        // Destroying the building unblocks its tiles again
        sim.world.apply_damage(b, 1000);
        sim.tick();
        assert!(!sim.world.entities.is_alive(b));
        assert!(can_place_building(&sim.world, BuildingKind::ObservationTower, TileCoord { x: 0, z: 6 }, None));
    }

    #[test]
    fn units_path_around_placed_buildings() {
        let mut sim = flat_sim(10, 10);
        // Place a 2x2 building right in the middle between west and east
        let origin = TileCoord { x: 4, z: 4 };
        sim.world
            .spawn_building(BuildingKind::ObservationTower, origin, LOCAL_PLAYER)
            .expect("building placed");

        let start = sim.world.map.tile_center(TileCoord { x: 1, z: 4 });
        let goal = sim.world.map.tile_center(TileCoord { x: 8, z: 4 });
        let scout = sim.world.spawn_unit(UnitKind::Scout, start, LOCAL_PLAYER);
        sim.push_command(Command::Move { units: vec![scout], target: goal, append: false });

        for _ in 0..200 {
            sim.tick();
            let p = *sim.world.positions.get(scout).unwrap();
            assert!(
                sim.world.map.is_passable(p),
                "unit must not walk through building tiles at ({}, {})",
                p.x,
                p.z
            );
        }

        let end = *sim.world.positions.get(scout).unwrap();
        assert!((end.x - goal.x).abs() < 0.05 && (end.z - goal.z).abs() < 0.05);
    }

    #[test]
    fn moving_unit_repaths_when_building_is_placed_ahead() {
        let mut sim = flat_sim(12, 12);
        let start = sim.world.map.tile_center(TileCoord { x: 1, z: 5 });
        let goal = sim.world.map.tile_center(TileCoord { x: 10, z: 5 });
        let scout = sim.world.spawn_unit(UnitKind::Scout, start, LOCAL_PLAYER);
        sim.push_command(Command::Move { units: vec![scout], target: goal, append: false });
        sim.tick(); // path assigned straight along z = 5

        // Now drop an Observation Tower directly on the unit's planned path
        sim.push_command(Command::PlaceBuilding {
            kind: BuildingKind::ObservationTower,
            origin: TileCoord { x: 5, z: 4 },
            owner: LOCAL_PLAYER,
        });

        for _ in 0..250 {
            sim.tick();
            let p = *sim.world.positions.get(scout).unwrap();
            assert!(sim.world.map.is_passable(p), "unit entered newly placed building");
        }
        let end = *sim.world.positions.get(scout).unwrap();
        assert!((end.x - goal.x).abs() < 0.05 && (end.z - goal.z).abs() < 0.05);
    }

    #[test]
    fn real_map_accepts_flat_grass_and_rejects_rocks_and_steep_slopes() {
        let sim = Sim::new();
        let w = sim.world.map.width() as i32;
        let d = sim.world.map.depth() as i32;

        let mut found_valid = false;
        let mut found_rock_rejected = false;
        let mut found_steep_grass_rejected = false;

        for z in 0..(d - 2) {
            for x in 0..(w - 2) {
                let origin = TileCoord { x, z };
                let ok = can_place_building(&sim.world, BuildingKind::ObservationTower, origin, None);
                if ok {
                    found_valid = true;
                } else {
                    let t = TileCoord { x, z };
                    if sim.world.map.kind_at(t) == Some(TerrainKind::Rock) {
                        found_rock_rejected = true;
                    } else if sim.world.map.kind_at(t) == Some(TerrainKind::Grass)
                        && sim.world.map.tile_slope(t).unwrap_or(0.0) > MAX_BUILD_TILE_SLOPE
                    {
                        found_steep_grass_rejected = true;
                    }
                }
            }
        }

        assert!(found_valid, "bundled map should have valid flat build spots");
        assert!(found_rock_rejected, "bundled map rocks/cliffs should reject building placement");
        assert!(
            found_steep_grass_rejected,
            "bundled map steep grass slopes should reject building placement"
        );
    }

    #[test]
    fn footprint_snap_and_center_roundtrip_for_all_building_sizes() {
        let map = Map::from_tiles(20, 20, vec![TerrainKind::Grass; 400]);
        for kind in BuildingKind::ALL {
            let (fw, fd) = kind.def().footprint;
            let origin = TileCoord { x: 7, z: 9 };
            let center = map.footprint_center(origin, fw, fd);
            assert_eq!(
                map.snap_footprint_origin(center, fw, fd),
                origin,
                "snap_footprint_origin should roundtrip for {:?} ({fw}x{fd})",
                kind
            );
        }
    }

    #[test]
    fn observation_tower_machine_gun_upgrade_installs_and_engages_visible_enemies() {
        let mut sim = flat_sim(30, 30);
        let origin = TileCoord { x: 14, z: 14 };
        let tower = sim
            .world
            .spawn_building(BuildingKind::ObservationTower, origin, LOCAL_PLAYER)
            .expect("tower spawns");
        let barracks = sim
            .world
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 4, z: 4 }, LOCAL_PLAYER)
            .expect("barracks spawns");

        // Cannot upgrade unfinished tower or unsupported buildings
        assert!(!sim.world.can_start_upgrade(tower, BuildingUpgrade::MachineGun));
        sim.world.construction.remove(barracks);
        assert!(!sim.world.can_start_upgrade(barracks, BuildingUpgrade::MachineGun));

        // Finish tower construction -> Machine Gun upgrade becomes eligible
        sim.world.construction.remove(tower);
        assert!(sim.world.can_start_upgrade(tower, BuildingUpgrade::MachineGun));

        sim.push_command(Command::UpgradeBuilding {
            units: vec![tower],
            upgrade: BuildingUpgrade::MachineGun,
        });
        sim.tick();

        // Installing over 20s (400 ticks at 20 Hz)
        let up = sim.world.upgrades.get(tower).expect("upgrade should be in progress");
        assert_eq!(up.total_ticks, 400);
        assert_eq!(up.elapsed_ticks, 1);
        assert!(sim.world.weapons.get(tower).is_none());

        for _ in 1..400 {
            sim.tick();
        }

        // Complete: weapon + rotating turret mount installed
        assert!(sim.world.upgrades.get(tower).is_none());
        assert!(sim.world.buildings.get(tower).unwrap().has_upgrade(BuildingUpgrade::MachineGun));
        assert!(sim.world.weapons.get(tower).is_some());
        assert!(sim.world.facings.get(tower).is_some());
        assert!(!sim.world.can_start_upgrade(tower, BuildingUpgrade::MachineGun));

        // Enemy scout enters MG range (8 units east, < 13.0 range) -> tower auto-engages and destroys it
        let tpos = *sim.world.positions.get(tower).unwrap();
        let enemy = sim
            .world
            .spawn_unit(UnitKind::Scout, Position { x: tpos.x + 8.0, z: tpos.z }, 1);
        for _ in 0..80 {
            sim.tick();
        }
        assert!(
            !sim.world.entities.is_alive(enemy),
            "upgraded Observation Tower Machine Gun should auto-engage and destroy enemy scout in range"
        );
    }

    #[test]
    fn barracks_and_factory_collection_point_directs_produced_units() {
        let mut sim = flat_sim(40, 40);

        let barracks = sim
            .world
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 8, z: 8 }, LOCAL_PLAYER)
            .expect("barracks spawns");
        let factory = sim
            .world
            .spawn_building(BuildingKind::Factory, TileCoord { x: 14, z: 8 }, LOCAL_PLAYER)
            .expect("factory spawns");
        let tower = sim
            .world
            .spawn_building(BuildingKind::ObservationTower, TileCoord { x: 20, z: 8 }, LOCAL_PLAYER)
            .expect("tower spawns");

        // Collection points can be set even while Barracks/Factory are still constructing,
        // while non-production structures (Observation Tower) ignore SetRallyPoint.
        let rally_a = Position { x: -4.5, z: 4.5 };
        sim.push_command(Command::SetRallyPoint {
            buildings: vec![barracks, factory, tower],
            target: rally_a,
        });
        sim.tick();

        assert!(sim.world.rally_points.get(barracks).is_some());
        assert!(sim.world.rally_points.get(factory).is_some());
        assert!(sim.world.rally_points.get(tower).is_none());

        // Complete construction
        sim.world.construction.remove(barracks);
        sim.world.construction.remove(factory);

        // Produced units spawn outside the buildings and automatically traverse to rally_a
        let soldier = sim
            .world
            .spawn_produced_unit(barracks, UnitKind::Soldier)
            .expect("barracks spawns soldier");
        let tank = sim
            .world
            .spawn_produced_unit(factory, UnitKind::Transporter)
            .expect("factory spawns medium tank");

        assert!(sim.world.move_targets.get(soldier).is_some());
        assert!(sim.world.move_targets.get(tank).is_some());

        for _ in 0..400 {
            sim.tick();
        }

        let sp = *sim.world.positions.get(soldier).unwrap();
        let tp = *sim.world.positions.get(tank).unwrap();
        let s_dist = ((sp.x - rally_a.x).powi(2) + (sp.z - rally_a.z).powi(2)).sqrt();
        let t_dist = ((tp.x - rally_a.x).powi(2) + (tp.z - rally_a.z).powi(2)).sqrt();
        assert!(s_dist < 1.8, "soldier should reach collection point, got dist {s_dist}");
        assert!(t_dist < 1.8, "tank should reach collection point, got dist {t_dist}");

        // Moving the collection point sends newly produced units to the updated location
        let rally_b = Position { x: 6.5, z: -2.5 };
        sim.push_command(Command::SetRallyPoint {
            buildings: vec![barracks],
            target: rally_b,
        });
        sim.tick();

        let scout = sim
            .world
            .spawn_produced_unit(barracks, UnitKind::Scout)
            .expect("barracks spawns scout");
        for _ in 0..400 {
            sim.tick();
        }
        let sc_pos = *sim.world.positions.get(scout).unwrap();
        let sc_dist = ((sc_pos.x - rally_b.x).powi(2) + (sc_pos.z - rally_b.z).powi(2)).sqrt();
        assert!(sc_dist < 1.5, "scout should traverse to updated collection point, got dist {sc_dist}");

        // Without a collection point, produced units spawn outside the exit and stay put
        sim.world.rally_points.remove(factory);
        let idle_tank = sim
            .world
            .spawn_produced_unit(factory, UnitKind::LightTank)
            .expect("factory spawns light tank");
        assert!(sim.world.move_targets.get(idle_tank).is_none());
        let spawn_pos = *sim.world.positions.get(idle_tank).unwrap();
        assert!(sim.world.map.is_passable(spawn_pos));

        // Despawning a building cleans up its rally point
        sim.world.despawn(barracks);
        assert!(sim.world.rally_points.get(barracks).is_none());
    }

    #[test]
    fn building_placement_rejects_armistice_and_export_zone() {
        use crate::sim::export_zone::ExportZone;

        let mut sim = flat_sim(40, 40);
        sim.world.export_zones = vec![ExportZone::new(Position { x: 0.0, z: 0.0 }, 3.0, 7.5)];

        // Inside Export Zone (tile (20, 20) -> world (0.5, 0.5)) -> rejected
        assert!(!can_place_building(&sim.world, BuildingKind::Wall, TileCoord { x: 20, z: 20 }, None));
        assert!(!can_place_building(
            &sim.world,
            BuildingKind::Turret,
            TileCoord { x: 20, z: 20 },
            Some(LOCAL_PLAYER)
        ));

        // Inside Armistice Zone outside Export Zone (tile (25, 20) -> world (5.5, 0.5)) -> rejected
        assert!(!can_place_building(&sim.world, BuildingKind::Wall, TileCoord { x: 25, z: 20 }, None));

        // Outside Armistice Zone (tile (29, 20) -> world (9.5, 0.5)) -> allowed
        assert!(can_place_building(&sim.world, BuildingKind::Turret, TileCoord { x: 29, z: 20 }, None));
    }

    #[test]
    fn barracks_and_factory_build_respective_units_scaled_by_health_and_spend_credits() {
        let mut sim = flat_sim(40, 40);
        sim.world.credits.clear();
        sim.world.add_credits(LOCAL_PLAYER, 2000);

        let barracks = sim
            .world
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 8, z: 8 }, LOCAL_PLAYER)
            .expect("barracks spawns");
        let factory = sim
            .world
            .spawn_building(BuildingKind::Factory, TileCoord { x: 16, z: 8 }, LOCAL_PLAYER)
            .expect("factory spawns");

        // Unfinished buildings cannot queue unit production
        assert!(!sim.world.can_queue_unit(barracks, UnitKind::Soldier));
        assert!(!sim.world.can_queue_unit(factory, UnitKind::LightTank));

        sim.world.construction.remove(barracks);
        sim.world.construction.remove(factory);

        // Barracks builds Soldiers and Scouts only; rejects tanks/rocket launchers
        assert!(sim.world.can_queue_unit(barracks, UnitKind::Soldier));
        assert!(sim.world.can_queue_unit(barracks, UnitKind::Scout));
        assert!(!sim.world.can_queue_unit(barracks, UnitKind::LightTank));
        assert!(!sim.world.can_queue_unit(barracks, UnitKind::HeavyTank));
        assert!(!sim.world.can_queue_unit(barracks, UnitKind::RocketLauncher));

        // Factory builds Light/Medium/Heavy Tanks and Rocket Launchers; rejects infantry
        assert!(sim.world.can_queue_unit(factory, UnitKind::LightTank));
        assert!(sim.world.can_queue_unit(factory, UnitKind::Transporter));
        assert!(sim.world.can_queue_unit(factory, UnitKind::HeavyTank));
        assert!(sim.world.can_queue_unit(factory, UnitKind::RocketLauncher));
        assert!(!sim.world.can_queue_unit(factory, UnitKind::Soldier));
        assert!(!sim.world.can_queue_unit(factory, UnitKind::Scout));

        let credits_before = sim.world.credits(LOCAL_PLAYER);
        // Queue a Soldier (100 HP -> 10s = 200 ticks) at Barracks and a LightTank (120 HP -> 12s = 240 ticks) + HeavyTank (360 HP -> 36s = 720 ticks) at Factory
        sim.push_command(Command::ProduceUnit { buildings: vec![barracks], kind: UnitKind::Soldier });
        sim.push_command(Command::ProduceUnit { buildings: vec![factory], kind: UnitKind::LightTank });
        sim.push_command(Command::ProduceUnit { buildings: vec![factory], kind: UnitKind::HeavyTank });
        sim.tick();

        let expected_spent = UnitKind::Soldier.def().cost
            + UnitKind::LightTank.def().cost
            + UnitKind::HeavyTank.def().cost;
        assert_eq!(sim.world.credits(LOCAL_PLAYER), credits_before - expected_spent);

        let soldier_ticks = (UnitKind::Soldier.def().build_time() * TICK_RATE).round() as u32;
        let light_ticks = (UnitKind::LightTank.def().build_time() * TICK_RATE).round() as u32;
        let heavy_ticks = (UnitKind::HeavyTank.def().build_time() * TICK_RATE).round() as u32;
        assert!(heavy_ticks > light_ticks && light_ticks > soldier_ticks);

        // Advance to exact Soldier completion tick (tick 200 total; 1 already ran)
        for _ in 1..soldier_ticks {
            sim.tick();
        }
        let soldiers = sim.world.kinds.iter().filter(|(_, k)| **k == UnitKind::Soldier).count();
        let lights = sim.world.kinds.iter().filter(|(_, k)| **k == UnitKind::LightTank).count();
        assert_eq!(soldiers, 1, "Soldier should complete after its health-based build time");
        assert_eq!(lights, 0, "LightTank (higher HP) should still be building when Soldier finishes");

        // Advance until LightTank completes
        for _ in soldier_ticks..light_ticks {
            sim.tick();
        }
        assert_eq!(
            sim.world.kinds.iter().filter(|(_, k)| **k == UnitKind::LightTank).count(),
            1,
            "LightTank should finish after its build time"
        );
        assert_eq!(
            sim.world.kinds.iter().filter(|(_, k)| **k == UnitKind::HeavyTank).count(),
            0,
            "HeavyTank should now be building in the Factory queue"
        );

        // Advance until HeavyTank completes
        for _ in 0..heavy_ticks {
            sim.tick();
        }
        assert_eq!(
            sim.world.kinds.iter().filter(|(_, k)| **k == UnitKind::HeavyTank).count(),
            1,
            "HeavyTank should finish after its longer health-based build time"
        );
        assert!(sim.world.production.get(barracks).is_none());
        assert!(sim.world.production.get(factory).is_none());
    }

    #[test]
    fn unit_production_enforces_credits_and_load_balances_across_selected_factories() {
        let mut sim = flat_sim(40, 40);
        sim.world.credits.clear();
        let light_cost = UnitKind::LightTank.def().cost;
        sim.world.add_credits(LOCAL_PLAYER, light_cost * 2);

        let fac_a = sim
            .world
            .spawn_building(BuildingKind::Factory, TileCoord { x: 8, z: 8 }, LOCAL_PLAYER)
            .expect("factory A spawns");
        let fac_b = sim
            .world
            .spawn_building(BuildingKind::Factory, TileCoord { x: 14, z: 8 }, LOCAL_PLAYER)
            .expect("factory B spawns");
        sim.world.construction.remove(fac_a);
        sim.world.construction.remove(fac_b);

        // Queue 3 LightTanks with credits for only 2 -> distributes 1 to fac_a, 1 to fac_b, rejects 3rd
        sim.push_command(Command::ProduceUnit {
            buildings: vec![fac_a, fac_b],
            kind: UnitKind::LightTank,
        });
        sim.push_command(Command::ProduceUnit {
            buildings: vec![fac_a, fac_b],
            kind: UnitKind::LightTank,
        });
        sim.push_command(Command::ProduceUnit {
            buildings: vec![fac_a, fac_b],
            kind: UnitKind::LightTank,
        });
        sim.tick();

        assert_eq!(sim.world.credits(LOCAL_PLAYER), 0);
        assert_eq!(sim.world.production.get(fac_a).map( |pq| pq.len()), Some(1));
        assert_eq!(sim.world.production.get(fac_b).map( |pq| pq.len()), Some(1));
    }
}
