use crate::sim::fog::UNIT_EYE_HEIGHT;
use crate::sim::World;

/// Recomputes current-tick Fog of War visibility for all players.
/// Previously visible cells transition to `Explored` ("grey blanket"),
/// and every alive unit/building reveals terrain-occluded line-of-sight cells around its position.
pub fn update_fog(w: &mut World) {
    w.fog.sync_map(&w.map);
    w.fog.demote_all_visible_to_explored();

    for (e, &pos) in w.positions.iter() {
        if !w.entities.is_alive(e) {
            continue;
        }
        let Some(owner) = w.owners.get(e).map(|o| o.0) else {
            continue;
        };
        let (vision, eye_height) = if let Some(&kind) = w.kinds.get(e) {
            (kind.def().vision_range, UNIT_EYE_HEIGHT)
        } else if let Some(building) = w.buildings.get(e) {
            let def = building.kind.def();
            if w.construction.get(e).is_some() {
                (def.construction_vision, UNIT_EYE_HEIGHT)
            } else {
                (def.vision_range, def.eye_height)
            }
        } else {
            continue;
        };
        w.fog.reveal_for_with_height(owner, &w.map, pos, vision, eye_height);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LOCAL_PLAYER;
    use crate::sim::commands::Command;
    use crate::sim::components::Position;
    use crate::sim::defs::UnitKind;
    use crate::sim::fog::FogState;
    use crate::sim::{Sim, World};

    fn empty_sim() -> Sim {
        let mut sim = Sim::new();
        let all: Vec<_> = sim.world.positions.iter().map(|(e, _)| e).collect();
        for e in all {
            sim.world.despawn(e);
        }
        sim.world.fog = crate::sim::fog::FogOfWar::new(&sim.world.map);
        sim
    }

    #[test]
    fn moving_unit_reveals_new_areas_and_leaves_grey_explored_trail() {
        let mut sim = empty_sim();
        let start = Position { x: -20.5, z: -20.5 };
        let dest = Position { x: 10.5, z: -20.5 };
        let scout = sim.world.spawn_unit(UnitKind::Scout, start, LOCAL_PLAYER);

        // Start is visible; distant destination is undiscovered (black blanket)
        assert_eq!(sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, start), FogState::Visible);
        assert_eq!(sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, dest), FogState::Unexplored);

        sim.push_command(Command::Move { units: vec![scout], target: dest, append: false });
        for _ in 0..200 {
            sim.tick();
        }

        // Now at destination: destination is Visible, old start is Explored (grey blanket), far south is still Unexplored
        assert_eq!(sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, dest), FogState::Visible);
        assert_eq!(sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, start), FogState::Explored);
        assert_eq!(
            sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, Position { x: 20.5, z: 20.5 }),
            FogState::Unexplored
        );
    }

    #[test]
    fn dead_unit_no_longer_provides_vision_but_keeps_area_explored() {
        let mut sim = empty_sim();
        let pos = Position { x: -10.5, z: -8.5 };
        let unit = sim.world.spawn_unit(UnitKind::Soldier, pos, LOCAL_PLAYER);
        assert_eq!(sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, pos), FogState::Visible);

        sim.push_command(Command::DebugDamage { units: vec![unit], amount: 500 });
        sim.tick();

        assert!(!sim.world.entities.is_alive(unit));
        assert_eq!(
            sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, pos),
            FogState::Explored,
            "destroyed unit's area should turn to grey explored fog, not stay visible or revert to black"
        );
    }

    #[test]
    fn enemies_are_hidden_in_black_and_grey_fog_and_visible_in_sight_range() {
        let mut sim = empty_sim();
        let enemy_pos = Position { x: 10.5, z: -20.5 };
        let enemy = sim.world.spawn_unit(UnitKind::Transporter, enemy_pos, 1);

        // 1. Enemy alone in unexplored black fog -> NOT visible to local player
        assert_eq!(sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, enemy_pos), FogState::Unexplored);
        assert!(!sim.world.is_unit_visible_to_local(enemy));

        // 2. Spawn a friendly scout within vision range -> enemy becomes visible
        let scout = sim.world.spawn_unit(UnitKind::Scout, Position { x: 0.5, z: -20.5 }, LOCAL_PLAYER);
        sim.tick();
        assert_eq!(sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, enemy_pos), FogState::Visible);
        assert!(sim.world.is_unit_visible_to_local(enemy));

        // 3. Scout retreats out of vision range -> enemy's tile becomes grey Explored, enemy is hidden again
        sim.world.positions.insert(scout, Position { x: -20.5, z: -20.5 });
        update_fog(&mut sim.world);
        assert_eq!(sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, enemy_pos), FogState::Explored);
        assert!(!sim.world.is_unit_visible_to_local(enemy));
    }

    #[test]
    fn starting_sim_hides_enemies_until_scouted_and_reveals_own_units() {
        let sim = Sim::new();
        for (e, _) in sim.world.positions.iter() {
            let owner = sim.world.owners.get(e).unwrap().0;
            if owner == LOCAL_PLAYER {
                assert!(sim.world.is_unit_visible_to_local(e), "own units must be visible at start");
            } else {
                assert!(
                    !sim.world.is_unit_visible_to_local(e),
                    "starting enemies should be concealed in fog of war until discovered"
                );
            }
        }
    }

    #[test]
    fn world_unit_visibility_always_returns_true_for_own_units() {
        let mut w = World::new();
        let own = w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, LOCAL_PLAYER);
        assert!(w.is_unit_visible_to_local(own));
    }

    #[test]
    fn observation_tower_next_to_real_map_mountain_cannot_see_behind_it() {
        use crate::sim::defs::BuildingKind;
        use crate::sim::map::TileCoord;

        let mut sim = empty_sim();
        // East mountain on bundled map.rtsmap rises from x = 35..49, z = 18..30 (peak height ~6.0).
        // Build an Observation Tower on flat grass just west of the mountain at tile (32, 23).
        let origin = TileCoord { x: 32, z: 23 };
        let tower = sim
            .world
            .spawn_building(BuildingKind::ObservationTower, origin, LOCAL_PLAYER)
            .expect("flat grass west of east mountain should be buildable");
        // Complete construction immediately so full 22.0 vision is active
        sim.world.construction.remove(tower);
        update_fog(&mut sim.world);

        // Open grass west of the tower (15 units away, < 22.0) is clearly visible
        let west_open = sim.world.map.tile_center(TileCoord { x: 18, z: 24 });
        assert_eq!(
            sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, west_open),
            FogState::Visible,
            "open ground west of tower should be visible"
        );

        // Valley directly behind the mountain to the east (tile (51, 24), ~18.5 units away < 22.0)
        // MUST remain obscured and hide an enemy tank standing there!
        let east_behind = sim.world.map.tile_center(TileCoord { x: 51, z: 24 });
        let enemy = sim.world.spawn_unit(UnitKind::Transporter, east_behind, 1);
        update_fog(&mut sim.world);

        assert_eq!(
            sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, east_behind),
            FogState::Unexplored,
            "mountain must block Observation Tower fog reveal behind it"
        );
        assert!(
            !sim.world.is_unit_visible_to_local(enemy),
            "enemy behind mountain must stay hidden from Observation Tower"
        );
    }

    #[test]
    fn radar_detects_hidden_enemies_in_black_and_grey_fog_and_yields_to_direct_vision() {
        use crate::sim::defs::BuildingKind;
        use crate::sim::map::TileCoord;

        let mut sim = empty_sim();
        let radar_def = BuildingKind::Radar.def();
        let obs_def = BuildingKind::ObservationTower.def();
        assert!(
            radar_def.vision_range < obs_def.vision_range && radar_def.vision_range <= 12.0,
            "Radar should have a normal vision radius, not a large Observation Tower radius"
        );

        let enemy_pos = Position { x: 14.5, z: 8.5 };
        let enemy = sim.world.spawn_unit(UnitKind::HeavyTank, enemy_pos, 1);

        // 1. No Radar yet -> enemy in black fog is neither visible nor a radar blip
        assert_eq!(sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, enemy_pos), FogState::Unexplored);
        assert!(!sim.world.is_unit_visible_to_local(enemy));
        assert!(!sim.world.is_radar_blip_for_local(enemy));

        // 2. Radar under construction -> still no radar blips
        let radar = sim
            .world
            .spawn_building(BuildingKind::Radar, TileCoord { x: 20, z: 35 }, LOCAL_PLAYER)
            .expect("flat grass for radar");
        update_fog(&mut sim.world);
        assert!(!sim.world.is_radar_blip_for_local(enemy));

        // 3. Radar completed -> enemy in black Unexplored fog appears as a radar blip!
        //    Also confirm Radar's own view radius did NOT clear fog 20+ units away.
        sim.world.construction.remove(radar);
        update_fog(&mut sim.world);
        assert_eq!(sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, enemy_pos), FogState::Unexplored);
        assert!(!sim.world.is_unit_visible_to_local(enemy));
        assert!(
            sim.world.is_radar_blip_for_local(enemy),
            "completed Radar should detect enemies through black fog as radar blips"
        );
        assert!(!sim.world.is_radar_blip_for_local(radar), "own structures are never radar blips");

        // 4. Friendly Scout enters sight of the enemy -> enemy renders normally and radar blip disappears
        let scout = sim
            .world
            .spawn_unit(UnitKind::Scout, Position { x: 8.5, z: 8.5 }, LOCAL_PLAYER);
        update_fog(&mut sim.world);
        assert_eq!(sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, enemy_pos), FogState::Visible);
        assert!(sim.world.is_unit_visible_to_local(enemy));
        assert!(
            !sim.world.is_radar_blip_for_local(enemy),
            "radar blip must disappear once enemy enters real unit/structure vision"
        );

        // 5. Scout leaves -> enemy is now in grey Explored fog and switches back to a radar blip
        sim.world.despawn(scout);
        update_fog(&mut sim.world);
        assert_eq!(sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, enemy_pos), FogState::Explored);
        assert!(!sim.world.is_unit_visible_to_local(enemy));
        assert!(
            sim.world.is_radar_blip_for_local(enemy),
            "enemy leaving view into grey fog must render as radar blip again"
        );

        // 6. Radar destroyed -> radar blips vanish
        sim.world.despawn(radar);
        update_fog(&mut sim.world);
        assert!(!sim.world.is_radar_blip_for_local(enemy));
    }
}
