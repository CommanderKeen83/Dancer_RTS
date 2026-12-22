use crate::config::TILE_SIZE;
use crate::sim::components::Position;
use crate::sim::map::{Map, TileCoord};
use crate::sim::systems::construction::{MAX_BUILD_FOOTPRINT_HEIGHT_SPAN, MAX_BUILD_TILE_SLOPE};

/// Default center for the shared Export Zone on the bundled 60x60 map (flat central plain,
/// roughly equidistant between both teams and outside starting footprints).
pub const DEFAULT_EXPORT_CENTER: Position = Position { x: 0.0, z: 7.0 };
/// Inner Export Zone radius (world units) where either team can export units.
pub const DEFAULT_EXPORT_RADIUS: f32 = 3.0;
/// Outer Armistice Zone radius (world units) encompassing the Export Zone where no shooting is allowed.
pub const DEFAULT_ARMISTICE_RADIUS: f32 = 7.5;

/// A single neutral, shared Export Zone surrounded by an encompassing Armistice Zone.
/// Both teams use the same Export Zone; no shooting or combat damage is allowed inside
/// the Armistice Zone.
#[derive(Clone, Copy, Debug)]
pub struct ExportZone {
    pub center: Position,
    pub export_radius: f32,
    pub armistice_radius: f32,
}

impl ExportZone {
    pub fn new(center: Position, export_radius: f32, armistice_radius: f32) -> Self {
        assert!(export_radius > 0.0, "export_radius must be positive");
        assert!(
            armistice_radius > export_radius,
            "armistice_radius ({armistice_radius}) must encompass export_radius ({export_radius})"
        );
        Self { center, export_radius, armistice_radius }
    }

    /// True if `pos` lies inside (or on the boundary of) the inner Export Zone.
    #[allow(dead_code)]
    pub fn contains_export(&self, pos: Position) -> bool {
        let dx = pos.x - self.center.x;
        let dz = pos.z - self.center.z;
        dx * dx + dz * dz <= self.export_radius * self.export_radius
    }

    /// True if `pos` lies inside (or on the boundary of) the encompassing Armistice Zone
    /// (which includes the inner Export Zone).
    pub fn contains_armistice(&self, pos: Position) -> bool {
        let dx = pos.x - self.center.x;
        let dz = pos.z - self.center.z;
        dx * dx + dz * dz <= self.armistice_radius * self.armistice_radius
    }

    /// True if the world-space axis-aligned rectangle `[min_x..max_x, min_z..max_z]` overlaps
    /// the Armistice Zone (used to keep structures out of the neutral Export/Armistice area).
    pub fn overlaps_rect(&self, min_x: f32, max_x: f32, min_z: f32, max_z: f32) -> bool {
        let nearest_x = self.center.x.clamp(min_x, max_x);
        let nearest_z = self.center.z.clamp(min_z, max_z);
        let dx = self.center.x - nearest_x;
        let dz = self.center.z - nearest_z;
        dx * dx + dz * dz < self.armistice_radius * self.armistice_radius
    }

    /// Picks a clean, flat, passable placement for the shared Export Zone on `map`.
    /// Prefers `DEFAULT_EXPORT_CENTER` if the entire Armistice Zone sits on flat passable
    /// ground there; otherwise searches outward from map center for the nearest valid spot.
    pub fn default_for_map(map: &Map) -> Option<Self> {
        let export_r = DEFAULT_EXPORT_RADIUS;
        let armistice_r = DEFAULT_ARMISTICE_RADIUS;

        if map.world_width() < armistice_r * 2.0 || map.world_depth() < armistice_r * 2.0 {
            return None;
        }

        if is_flat_passable_disk(map, DEFAULT_EXPORT_CENTER, armistice_r) {
            return Some(Self::new(DEFAULT_EXPORT_CENTER, export_r, armistice_r));
        }

        let mut best: Option<(Position, f32)> = None;
        let w = map.width() as i32;
        let d = map.depth() as i32;
        for tz in 0..d {
            for tx in 0..w {
                let c = map.tile_center(TileCoord { x: tx, z: tz });
                if !is_flat_passable_disk(map, c, armistice_r) {
                    continue;
                }
                let dist_sq = c.x * c.x + c.z * c.z;
                if best.is_none_or(|(_, bd)| dist_sq < bd) {
                    best = Some((c, dist_sq));
                }
            }
        }

        best.map(|(c, _)| Self::new(c, export_r, armistice_r))
    }
}

/// True if a circle of `radius` around `center` stays inside the map bounds and covers only
/// passable, flat terrain tiles.
fn is_flat_passable_disk(map: &Map, center: Position, radius: f32) -> bool {
    if center.x - radius < map.min_x()
        || center.x + radius > map.max_x()
        || center.z - radius < map.min_z()
        || center.z + radius > map.max_z()
    {
        return false;
    }

    let min_tx = (((center.x - radius - map.min_x()) / TILE_SIZE).floor() as i32).max(0);
    let max_tx =
        (((center.x + radius - map.min_x()) / TILE_SIZE).floor() as i32).min(map.width() as i32 - 1);
    let min_tz = (((center.z - radius - map.min_z()) / TILE_SIZE).floor() as i32).max(0);
    let max_tz =
        (((center.z + radius - map.min_z()) / TILE_SIZE).floor() as i32).min(map.depth() as i32 - 1);

    let r_check = radius + 0.5 * TILE_SIZE;
    let r_check_sq = r_check * r_check;
    let mut min_h = f32::INFINITY;
    let mut max_h = f32::NEG_INFINITY;

    for tz in min_tz..=max_tz {
        for tx in min_tx..=max_tx {
            let t = TileCoord { x: tx, z: tz };
            let tc = map.tile_center(t);
            let dx = tc.x - center.x;
            let dz = tc.z - center.z;
            if dx * dx + dz * dz > r_check_sq {
                continue;
            }
            if !map.is_tile_passable(t) {
                return false;
            }
            if map.tile_slope(t).is_none_or(|s| s > MAX_BUILD_TILE_SLOPE + 1e-4) {
                return false;
            }
            for dz_c in 0..=1 {
                for dx_c in 0..=1 {
                    let h = map.corner_height(tx + dx_c, tz + dz_c);
                    min_h = min_h.min(h);
                    max_h = max_h.max(h);
                }
            }
        }
    }

    min_h.is_finite() && (max_h - min_h) <= MAX_BUILD_FOOTPRINT_HEIGHT_SPAN + 1e-4
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LOCAL_PLAYER;
    use crate::sim::commands::Command;
    use crate::sim::defs::UnitKind;
    use crate::sim::fog::FogState;
    use crate::sim::{Sim, World};

    #[test]
    fn armistice_zone_encompasses_export_zone() {
        let zone = ExportZone::new(Position { x: 0.0, z: 7.0 }, 3.0, 7.5);

        // Center is inside both Export and Armistice zones
        assert!(zone.contains_export(Position { x: 0.0, z: 7.0 }));
        assert!(zone.contains_armistice(Position { x: 0.0, z: 7.0 }));

        // Inside Export boundary -> inside both
        assert!(zone.contains_export(Position { x: 2.5, z: 7.0 }));
        assert!(zone.contains_armistice(Position { x: 2.5, z: 7.0 }));

        // Between Export and Armistice radii -> Armistice only
        assert!(!zone.contains_export(Position { x: 5.0, z: 7.0 }));
        assert!(zone.contains_armistice(Position { x: 5.0, z: 7.0 }));

        // Outside Armistice boundary -> neither
        assert!(!zone.contains_export(Position { x: 8.0, z: 7.0 }));
        assert!(!zone.contains_armistice(Position { x: 8.0, z: 7.0 }));
    }

    #[test]
    fn default_world_places_shared_export_zone_on_flat_passable_ground_without_clearing_fog() {
        let sim = Sim::new();
        let zone = sim
            .world
            .export_zone
            .expect("bundled map should have one shared ExportZone");
        assert_eq!(
            (zone.center.x, zone.center.z),
            (DEFAULT_EXPORT_CENTER.x, DEFAULT_EXPORT_CENTER.z)
        );
        assert!(zone.armistice_radius > zone.export_radius);

        // No starting unit spawns inside the Armistice Zone
        for (e, &pos) in sim.world.positions.iter() {
            assert!(
                !zone.contains_armistice(pos),
                "starting entity {e:?} at ({}, {}) should not start inside Armistice Zone",
                pos.x,
                pos.z
            );
        }

        // Export Zone center starts in Unexplored Fog of War for local player:
        // the zone renders through fog without clearing fog or revealing hidden enemies.
        assert_eq!(
            sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, zone.center),
            FogState::Unexplored,
            "Export Zone itself must not clear Fog of War"
        );
    }

    #[test]
    fn both_teams_share_the_same_export_zone_and_can_enter_it() {
        let mut sim = Sim {
            world: World::new(),
            tick_count: 0,
            pending_commands: Vec::new(),
        };
        let zone = sim.world.export_zone.expect("export zone exists");

        let team0 = sim.world.spawn_unit(
            UnitKind::Scout,
            Position { x: zone.center.x - 10.0, z: zone.center.z },
            0,
        );
        let team1 = sim.world.spawn_unit(
            UnitKind::Scout,
            Position { x: zone.center.x + 10.0, z: zone.center.z },
            1,
        );

        sim.push_command(Command::Move {
            units: vec![team0],
            target: Position { x: zone.center.x - 1.0, z: zone.center.z },
            append: false,
        });
        sim.push_command(Command::Move {
            units: vec![team1],
            target: Position { x: zone.center.x + 1.0, z: zone.center.z },
            append: false,
        });

        for _ in 0..100 {
            sim.tick();
        }

        assert!(sim.world.is_entity_in_export_zone(team0));
        assert!(sim.world.is_entity_in_export_zone(team1));
        assert!(sim.world.is_entity_in_armistice_zone(team0));
        assert!(sim.world.is_entity_in_armistice_zone(team1));
        // Both arrive unharmed because the Armistice Zone prohibits shooting
        assert_eq!(
            sim.world.healths.get(team0).unwrap().current,
            UnitKind::Scout.def().max_hp
        );
        assert_eq!(
            sim.world.healths.get(team1).unwrap().current,
            UnitKind::Scout.def().max_hp
        );
    }
}
