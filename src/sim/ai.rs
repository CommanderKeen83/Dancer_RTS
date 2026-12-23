use std::collections::BTreeMap;

use crate::config::{TICK_DURATION, TILE_SIZE};
use crate::sim::commands::Command;
use crate::sim::components::{AnchorPhase, AttackTarget, Position};
use crate::sim::defs::{BuildingKind, BuildingUpgrade, UnitKind, MAX_UNIT_RADIUS};
use crate::sim::ecs::Entity;
use crate::sim::fog::FogState;
use crate::sim::formation::FormationKind;
use crate::sim::map::TileCoord;
use crate::sim::World;

/// Default owner ID for the computer-controlled opponent.
pub const AI_PLAYER: u8 = 1;

/// Macro strategic decision cadence (1.0s at 20 Hz).
const MACRO_INTERVAL_TICKS: u64 = 20;
/// Fast tactical combat/micro cadence (0.5s at 20 Hz).
const TACTICAL_INTERVAL_TICKS: u64 = 10;

/// Minimum match time (seconds) before the AI launches its first full offensive wave.
const FIRST_WAVE_MIN_SECS: f32 = 60.0;
/// Minimum cooldown (seconds) between finishing/launching consecutive offensive waves.
const WAVE_COOLDOWN_SECS: f32 = 35.0;
/// Radius around AI buildings / base anchor considered home territory for defense alerts.
const BASE_DEFENSE_RADIUS: f32 = 18.0;
/// Duration (ticks) a damage-based base alert stays active even if the attacker stays in fog.
const UNDER_ATTACK_MEMORY_TICKS: u64 = 300; // 15s
/// Expiry time (ticks) for remembered enemy unit sightings not re-verified in fog.
const UNIT_INTEL_EXPIRY_TICKS: u64 = 1800; // 90s
/// Expiry time (ticks) for remembered enemy building sightings not re-verified in fog.
const BUILDING_INTEL_EXPIRY_TICKS: u64 = 6000; // 300s
/// Expiry time (ticks) for remembered Radar blip clusters.
const RADAR_CLUSTER_EXPIRY_TICKS: u64 = 1200; // 60s
/// Spacing (tiles) between coarse map exploration waypoints for Scouts.
const EXPLORE_GRID_STEP: i32 = 8;

/// AI difficulty presets. Primarily scales structure construction, upgrade, and unit
/// production speed so future difficulty menus can tune challenge cleanly.
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AiDifficulty {
    Easy,
    Normal,
    Hard,
}

impl AiDifficulty {
    /// Multiplier applied to building construction, upgrade, and unit production speed (`> 1.0` = faster).
    pub fn build_speed_multiplier(self) -> f32 {
        match self {
            AiDifficulty::Easy => 0.85,
            AiDifficulty::Normal => 1.15,
            AiDifficulty::Hard => 1.45,
        }
    }

    /// Maximum concurrent structures the AI may have under construction at once.
    fn max_concurrent_constructions(self, elapsed_secs: f32) -> usize {
        match self {
            AiDifficulty::Easy => 1,
            AiDifficulty::Normal => {
                if elapsed_secs >= 240.0 { 2 } else { 1 }
            }
            AiDifficulty::Hard => 2,
        }
    }

    /// Minimum ticks between placing consecutive structures so expansion stays steady and readable.
    fn build_cooldown_ticks(self) -> u64 {
        match self {
            AiDifficulty::Easy => 160,  // 8s
            AiDifficulty::Normal => 100, // 5s
            AiDifficulty::Hard => 60,   // 3s
        }
    }
}

/// Logical assignment for each AI-owned mobile unit so subsystems do not issue conflicting orders.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum UnitRole {
    Scout,
    Export,
    ExportGuard,
    Defense,
    AttackStaging,
    AttackWave(u32),
    Resupplying,
}

/// An enemy entity currently inside the AI's direct Fog-of-War vision.
#[derive(Clone, Copy, Debug)]
struct VisibleContact {
    entity: Entity,
    pos: Position,
    is_building: bool,
    hp: i32,
    max_hp: i32,
    threat_value: f32,
}

/// Remembered enemy sighting gathered strictly from past direct vision.
#[derive(Clone, Copy, Debug)]
struct KnownContact {
    pos: Position,
    last_seen_tick: u64,
}

/// Fair intelligence store built exclusively from AI direct vision, Radar blips, and own damage cues.
#[derive(Default)]
struct IntelMemory {
    visible_now: Vec<VisibleContact>,
    radar_blips_now: Vec<Position>,
    known_buildings: BTreeMap<(u32, u32), KnownContact>,
    known_units: BTreeMap<(u32, u32), KnownContact>,
    last_radar_cluster: Option<(Position, u64)>,
    under_attack_pos: Option<(Position, u64)>,
}

impl IntelMemory {
    /// Returns the best currently discovered offensive target position, or `None` if the AI
    /// has not yet located any enemy structures, units, or radar blips.
    fn best_offensive_target(&self, from: Position, world: &World, tick: u64) -> Option<Position> {
        // 1. Highest priority: known enemy buildings (prefer closest)
        let mut best_bldg: Option<(Position, f32)> = None;
        for c in self.known_buildings.values() {
            if world.is_in_armistice_zone(c.pos) {
                continue;
            }
            let d2 = dist_sq(from, c.pos);
            if best_bldg.is_none_or(|(_, bd2)| d2 < bd2) {
                best_bldg = Some((c.pos, d2));
            }
        }
        if let Some((pos, _)) = best_bldg {
            return Some(pos);
        }

        // 2. Next: remembered/visible enemy combat units outside the Armistice Zone
        let mut best_unit: Option<(Position, f32)> = None;
        for c in self.known_units.values() {
            if world.is_in_armistice_zone(c.pos) {
                continue;
            }
            let d2 = dist_sq(from, c.pos);
            if best_unit.is_none_or(|(_, bd2)| d2 < bd2) {
                best_unit = Some((c.pos, d2));
            }
        }
        if let Some((pos, _)) = best_unit {
            return Some(pos);
        }

        // 3. Fallback: recent Radar blip cluster (only available if AI built a Radar)
        if let Some((pos, seen_tick)) = self.last_radar_cluster {
            if tick.saturating_sub(seen_tick) <= RADAR_CLUSTER_EXPIRY_TICKS
                && !world.is_in_armistice_zone(pos)
            {
                return Some(pos);
            }
        }

        None
    }
}

/// Tracks an active coordinated offensive wave.
#[derive(Clone, Copy, Debug)]
struct ActiveWave {
    id: u32,
    target_pos: Position,
    initial_hp: i32,
    launched_tick: u64,
}

/// Fair, command-driven RTS AI controller for a single computer player.
pub struct AiController {
    owner: u8,
    difficulty: AiDifficulty,
    base_anchor: Option<Position>,
    staging_point: Option<Position>,
    export_guard_point: Option<Position>,
    roles: BTreeMap<(u32, u32), UnitRole>,
    own_hp_snapshot: BTreeMap<(u32, u32), i32>,
    intel: IntelMemory,
    explore_points: Vec<(Position, u64)>, // (world_pos, last_visited_tick)
    scout_targets: BTreeMap<(u32, u32), Position>,
    active_wave: Option<ActiveWave>,
    next_wave_id: u32,
    waves_launched: u32,
    last_wave_end_tick: u64,
    last_build_tick: Option<u64>,
    produced_unit_counter: u32,
    initialized_starting_roles: bool,
    last_macro_tick: Option<u64>,
    last_tactical_tick: Option<u64>,
}

impl AiController {
    pub fn new(owner: u8, difficulty: AiDifficulty) -> Self {
        Self {
            owner,
            difficulty,
            base_anchor: None,
            staging_point: None,
            export_guard_point: None,
            roles: BTreeMap::new(),
            own_hp_snapshot: BTreeMap::new(),
            intel: IntelMemory::default(),
            explore_points: Vec::new(),
            scout_targets: BTreeMap::new(),
            active_wave: None,
            next_wave_id: 1,
            waves_launched: 0,
            last_wave_end_tick: 0,
            last_build_tick: None,
            produced_unit_counter: 0,
            initialized_starting_roles: false,
            last_macro_tick: None,
            last_tactical_tick: None,
        }
    }

    pub fn owner(&self) -> u8 {
        self.owner
    }

    pub fn difficulty(&self) -> AiDifficulty {
        self.difficulty
    }

    /// Evaluates the current world state (strictly limited to `self.owner`'s vision, Radar,
    /// and public match info) and returns standard simulation [`Command`]s for this tick.
    pub fn update(&mut self, world: &World, tick: u64) -> Vec<Command> {
        let mut commands = Vec::new();

        self.ensure_initialized(world);

        let own_units = self.collect_own_units(world);
        let own_buildings = self.collect_own_buildings(world);
        if own_units.is_empty() && own_buildings.is_empty() {
            return commands;
        }

        let run_tactical = self
            .last_tactical_tick
            .is_none_or(|t| tick.saturating_sub(t) >= TACTICAL_INTERVAL_TICKS);
        let run_macro = self
            .last_macro_tick
            .is_none_or(|t| tick.saturating_sub(t) >= MACRO_INTERVAL_TICKS);

        if !run_tactical && !run_macro {
            return commands;
        }

        // Always refresh fair perception before making tactical or strategic decisions
        self.update_intel(world, tick, &own_units, &own_buildings);
        self.sync_unit_roles(world, &own_units);

        if run_macro {
            self.last_macro_tick = Some(tick);
            self.manage_infrastructure(world, tick, &own_buildings, &mut commands);
            self.manage_production(world, &own_units, &own_buildings, &mut commands);
            self.manage_exports(world, &own_units, &mut commands);
            self.manage_scouts(world, tick, &own_units, &mut commands);
        }

        if run_tactical {
            self.last_tactical_tick = Some(tick);
            self.manage_resupply(world, &own_units, &own_buildings, &mut commands);
            let base_under_threat =
                self.manage_defense(world, tick, &own_units, &own_buildings, &mut commands);
            self.manage_export_guards(world, &own_units, base_under_threat, &mut commands);
            self.manage_attack_waves(world, tick, &own_units, base_under_threat, &mut commands);
        }

        commands
    }

    /// Initializes map-relative anchors (`base_anchor`, `staging_point`, `export_guard_point`)
    /// and the coarse exploration grid on the first tick using only AI-owned starting positions
    /// and public terrain / Export Zone info.
    fn ensure_initialized(&mut self, world: &World) {
        if self.base_anchor.is_none() {
            let mut sx = 0.0_f32;
            let mut sz = 0.0_f32;
            let mut count = 0u32;
            for (e, &pos) in world.positions.iter() {
                if !world.entities.is_alive(e)
                    || world.owners.get(e).map(|o| o.0) != Some(self.owner)
                {
                    continue;
                }
                sx += pos.x;
                sz += pos.z;
                count += 1;
            }
            if count > 0 {
                let anchor = Position { x: sx / count as f32, z: sz / count as f32 };
                self.base_anchor = Some(anchor);
                self.compute_tactical_anchors(world, anchor);
            }
        }

        if self.explore_points.is_empty() && world.map.width() > 0 && world.map.depth() > 0 {
            let w = world.map.width() as i32;
            let d = world.map.depth() as i32;
            let margin = 4.min(w / 4).min(d / 4);
            let step = EXPLORE_GRID_STEP.min(w.max(4) / 2).max(2);
            let mut tz = margin;
            while tz < d - margin {
                let mut tx = margin;
                while tx < w - margin {
                    let center = world.map.tile_center(TileCoord { x: tx, z: tz });
                    if let Some(passable) = world.map.nearest_passable(center) {
                        if !self
                            .explore_points
                            .iter()
                            .any(|(p, _)| dist_sq(*p, passable) < 9.0)
                        {
                            self.explore_points.push((passable, 0));
                        }
                    }
                    tx += step;
                }
                tz += step;
            }
        }
    }

    fn compute_tactical_anchors(&mut self, world: &World, anchor: Position) {
        let map_center = Position { x: 0.0, z: 0.0 };
        let focus = world
            .nearest_export_zone(anchor)
            .map_or(map_center, |z| z.center);

        let (dx, dz) = normalize_dir(focus.x - anchor.x, focus.z - anchor.z);

        // Export guard point sits just outside the Armistice Zone on the AI's side
        if let Some(zone) = world.nearest_export_zone(anchor) {
            let guard_dist = zone.armistice_radius + 3.0;
            let raw_guard = Position {
                x: zone.center.x - dx * guard_dist,
                z: zone.center.z - dz * guard_dist,
            };
            let clamped = world.map.clamp(raw_guard, MAX_UNIT_RADIUS);
            self.export_guard_point = world.map.nearest_passable(clamped).or(Some(anchor));
        } else {
            self.export_guard_point = Some(anchor);
        }

        // Staging point sits between base and Export Zone, safely outside the Armistice Zone
        let mut raw_staging = Position {
            x: anchor.x + dx * 4.5,
            z: anchor.z + dz * 4.5,
        };
        if let Some(zone) = world.nearest_export_zone(anchor) {
            let min_clear = zone.armistice_radius + 3.5;
            if dist(raw_staging, zone.center) < min_clear {
                let (adx, adz) = normalize_dir(anchor.x - zone.center.x, anchor.z - zone.center.z);
                raw_staging = Position {
                    x: zone.center.x + adx * min_clear,
                    z: zone.center.z + adz * min_clear,
                };
            }
        }
        let clamped_staging = world.map.clamp(raw_staging, MAX_UNIT_RADIUS);
        self.staging_point = world.map.nearest_passable(clamped_staging).or(Some(anchor));
    }

    fn collect_own_units(&self, world: &World) -> Vec<Entity> {
        let mut units: Vec<Entity> = world
            .kinds
            .iter()
            .filter(|&(e, _)| {
                world.entities.is_alive(e)
                    && world.owners.get(e).map(|o| o.0) == Some(self.owner)
                    && world.healths.get(e).is_none_or(|h| h.current > 0)
            })
            .map(|(e, _)| e)
            .collect();
        units.sort_by_key(|&e| entity_key(e));
        units
    }

    fn collect_own_buildings(&self, world: &World) -> Vec<Entity> {
        let mut bldgs: Vec<Entity> = world
            .buildings
            .iter()
            .filter(|&(e, _)| {
                world.entities.is_alive(e)
                    && world.owners.get(e).map(|o| o.0) == Some(self.owner)
                    && world.healths.get(e).is_none_or(|h| h.current > 0)
            })
            .map(|(e, _)| e)
            .collect();
        bldgs.sort_by_key(|&e| entity_key(e));
        bldgs
    }

    /// Gathers fair intelligence exclusively from `self.owner`'s active Fog of War vision,
    /// completed Radar blips, and damage alerts on AI-owned structures.
    fn update_intel(
        &mut self,
        world: &World,
        tick: u64,
        own_units: &[Entity],
        own_buildings: &[Entity],
    ) {
        self.intel.visible_now.clear();
        self.intel.radar_blips_now.clear();

        // 1. Fair damage detection on own buildings & units
        let mut next_hp = BTreeMap::new();
        for &e in own_buildings {
            if let Some(h) = world.healths.get(e) {
                let key = entity_key(e);
                if let Some(&prev) = self.own_hp_snapshot.get(&key) {
                    if h.current < prev {
                        if let Some(&pos) = world.positions.get(e) {
                            self.intel.under_attack_pos = Some((pos, tick));
                        }
                    }
                }
                next_hp.insert(key, h.current);
            }
        }
        for &e in own_units {
            if let Some(h) = world.healths.get(e) {
                next_hp.insert(entity_key(e), h.current);
            }
        }
        self.own_hp_snapshot = next_hp;

        if let Some((_, alert_tick)) = self.intel.under_attack_pos {
            if tick.saturating_sub(alert_tick) > UNDER_ATTACK_MEMORY_TICKS {
                self.intel.under_attack_pos = None;
            }
        }

        // 2. Scan enemy entities STRICTLY through fog-of-war vision and radar blip APIs
        let mut seen_keys: Vec<(u32, u32)> = Vec::new();
        for (e, &owner) in world.owners.iter() {
            if owner.0 == self.owner || !world.entities.is_alive(e) {
                continue;
            }
            if world.healths.get(e).is_some_and(|h| h.current <= 0) {
                continue;
            }

            if world.is_unit_visible_to(self.owner, e) {
                let Some(&pos) = world.positions.get(e) else {
                    continue;
                };
                let is_building = world.buildings.get(e).is_some();
                let (hp, max_hp) = world
                    .healths
                    .get(e)
                    .map_or((100, 100), |h| (h.current, h.max));
                let threat_value = compute_threat_value(world, e, is_building, max_hp);
                self.intel.visible_now.push(VisibleContact {
                    entity: e,
                    pos,
                    is_building,
                    hp,
                    max_hp,
                    threat_value,
                });

                let key = entity_key(e);
                seen_keys.push(key);
                let contact = KnownContact {
                    pos,
                    last_seen_tick: tick,
                };
                if is_building {
                    self.intel.known_buildings.insert(key, contact);
                } else {
                    self.intel.known_units.insert(key, contact);
                }
            } else if world.is_radar_blip_for(self.owner, e) {
                // Strictly position only — radar blips do NOT reveal unit kind, HP, or structure type
                if let Some(&pos) = world.positions.get(e) {
                    self.intel.radar_blips_now.push(pos);
                }
            }
        }

        // 3. Re-verify remembered contacts: if we have direct sight of a remembered spot and
        //    the entity wasn't seen there, clear it; also expire stale memories.
        self.intel.known_buildings.retain(|k, c| {
            if seen_keys.contains(k) {
                return true;
            }
            if world.is_pos_visible_to(self.owner, c.pos) {
                return false;
            }
            tick.saturating_sub(c.last_seen_tick) <= BUILDING_INTEL_EXPIRY_TICKS
        });
        self.intel.known_units.retain(|k, c| {
            if seen_keys.contains(k) {
                return true;
            }
            if world.is_pos_visible_to(self.owner, c.pos) {
                return false;
            }
            tick.saturating_sub(c.last_seen_tick) <= UNIT_INTEL_EXPIRY_TICKS
        });

        // 4. Update radar blip cluster memory (centroid of densest blip group outside Armistice Zone)
        let outside_blips: Vec<Position> = self
            .intel
            .radar_blips_now
            .iter()
            .copied()
            .filter(|&p| !world.is_in_armistice_zone(p))
            .collect();
        if !outside_blips.is_empty() {
            let mut best_center = outside_blips[0];
            let mut best_neighbors = 0usize;
            for &p in &outside_blips {
                let count = outside_blips
                    .iter()
                    .filter(|&&q| dist_sq(p, q) <= 14.0 * 14.0)
                    .count();
                if count > best_neighbors {
                    best_neighbors = count;
                    best_center = p;
                }
            }
            let mut sx = 0.0_f32;
            let mut sz = 0.0_f32;
            let mut n = 0u32;
            for &q in &outside_blips {
                if dist_sq(best_center, q) <= 14.0 * 14.0 {
                    sx += q.x;
                    sz += q.z;
                    n += 1;
                }
            }
            if n > 0 {
                self.intel.last_radar_cluster =
                    Some((Position { x: sx / n as f32, z: sz / n as f32 }, tick));
            }
        }

        // 5. Update exploration grid timestamps for any cells currently visible to the AI
        for (pos, visited_tick) in &mut self.explore_points {
            if world.is_pos_visible_to(self.owner, *pos) {
                *visited_tick = tick;
            }
        }
    }

    /// Prunes dead entities from role maps and assigns clear roles to any newly spawned units.
    fn sync_unit_roles(&mut self, world: &World, own_units: &[Entity]) {
        let alive_keys: Vec<(u32, u32)> = own_units.iter().map(|&e| entity_key(e)).collect();
        self.roles.retain(|k, _| alive_keys.contains(k));
        self.scout_targets.retain(|k, _| alive_keys.contains(k));

        let has_export_zone = !world.export_zones.is_empty();

        if !self.initialized_starting_roles && !own_units.is_empty() {
            self.initialized_starting_roles = true;
            let mut scouts_assigned = 0usize;
            let mut guards_assigned = 0usize;
            for &e in own_units {
                let kind = world.kinds.get(e).copied().unwrap_or(UnitKind::Soldier);
                let role = if kind == UnitKind::Scout && scouts_assigned < 2 {
                    scouts_assigned += 1;
                    UnitRole::Scout
                } else if has_export_zone
                    && matches!(kind, UnitKind::LightTank | UnitKind::MediumTank)
                    && guards_assigned < 2
                {
                    guards_assigned += 1;
                    UnitRole::ExportGuard
                } else {
                    UnitRole::AttackStaging
                };
                self.roles.insert(entity_key(e), role);
            }
            return;
        }

        // Assign roles to newly produced units
        for &e in own_units {
            let key = entity_key(e);
            if self.roles.contains_key(&key) {
                continue;
            }
            self.produced_unit_counter = self.produced_unit_counter.wrapping_add(1);
            let kind = world.kinds.get(e).copied().unwrap_or(UnitKind::Soldier);

            let scout_count = self.count_role(UnitRole::Scout);
            let export_count = self.count_role(UnitRole::Export);
            let guard_count = self.count_role(UnitRole::ExportGuard);
            let defense_count = self.count_role(UnitRole::Defense);
            let credits = world.credits(self.owner);
            let has_export_zone = !world.export_zones.is_empty();

            let top_demand_kind = world
                .export_market
                .quotes_by_demand()
                .first()
                .map(|q| q.kind);

            let role = if kind == UnitKind::Scout && scout_count < 2 {
                UnitRole::Scout
            } else if has_export_zone
                && kind != UnitKind::Artillery
                && ((credits < 320 && export_count < 2)
                    || (export_count < 3
                        && (Some(kind) == top_demand_kind
                            || self.produced_unit_counter % 3 == 0)))
            {
                UnitRole::Export
            } else if has_export_zone
                && guard_count < 2
                && !matches!(kind, UnitKind::Scout | UnitKind::Artillery)
            {
                UnitRole::ExportGuard
            } else if defense_count < 2 && kind != UnitKind::Scout {
                UnitRole::Defense
            } else {
                UnitRole::AttackStaging
            };

            self.roles.insert(key, role);
        }
    }

    fn count_role(&self, role: UnitRole) -> usize {
        self.roles.values().filter(|&&r| r == role).count()
    }

    /// Expands infrastructure continuously, sets rally points, and upgrades Observation Towers.
    fn manage_infrastructure(
        &mut self,
        world: &World,
        tick: u64,
        own_buildings: &[Entity],
        commands: &mut Vec<Command>,
    ) {
        let Some(anchor) = self.base_anchor else {
            return;
        };
        let staging = self.staging_point.unwrap_or(anchor);
        let export_focus = world
            .nearest_export_zone(anchor)
            .map_or(Position { x: 0.0, z: 0.0 }, |z| z.center);

        // 1. Set rally points on any Barracks / Factory that doesn't have one yet
        let unset_producers: Vec<Entity> = own_buildings
            .iter()
            .copied()
            .filter(|&e| {
                world.buildings.get(e).is_some_and(|b| b.kind.supports_rally_point())
                    && world.rally_points.get(e).is_none()
            })
            .collect();
        if !unset_producers.is_empty() {
            commands.push(Command::SetRallyPoint {
                buildings: unset_producers,
                target: staging,
            });
        }

        // 2. Upgrade completed Observation Towers with Machine Guns
        let upgradeable_towers: Vec<Entity> = own_buildings
            .iter()
            .copied()
            .filter(|&e| world.can_start_upgrade(e, BuildingUpgrade::MachineGun))
            .collect();
        if !upgradeable_towers.is_empty() {
            commands.push(Command::UpgradeBuilding {
                units: upgradeable_towers,
                upgrade: BuildingUpgrade::MachineGun,
            });
        }

        // 3. Respect build cadence and concurrency limits
        let elapsed_secs = tick as f32 * TICK_DURATION;
        let active_constructions = own_buildings
            .iter()
            .filter(|&&e| world.construction.get(e).is_some())
            .count();
        if active_constructions >= self.difficulty.max_concurrent_constructions(elapsed_secs) {
            return;
        }
        if let Some(last_tick) = self.last_build_tick {
            if tick.saturating_sub(last_tick) < self.difficulty.build_cooldown_ticks() {
                return;
            }
        }

        // Count current buildings (including under construction) by kind
        let mut counts = [0usize; 7];
        for &e in own_buildings {
            if let Some(b) = world.buildings.get(e) {
                counts[building_slot(b.kind)] += 1;
            }
        }
        let barracks = counts[building_slot(BuildingKind::Barracks)];
        let factories = counts[building_slot(BuildingKind::Factory)];
        let towers = counts[building_slot(BuildingKind::ObservationTower)];
        let depots = counts[building_slot(BuildingKind::Depot)];
        let turrets = counts[building_slot(BuildingKind::Turret)];
        let radars = counts[building_slot(BuildingKind::Radar)];

        // Progressive expansion targets that scale with elapsed time so the AI keeps expanding
        let desired_factories = (1 + (elapsed_secs / 140.0) as usize).min(5);
        let desired_barracks = (1 + (elapsed_secs / 180.0) as usize).min(3);
        let desired_turrets = (2 + factories).min(6);
        let desired_towers = (1 + (elapsed_secs / 200.0) as usize).min(3);
        let desired_depots = if factories >= 2 { 2 } else { 1 };

        let next_kind = if barracks < 1 {
            Some(BuildingKind::Barracks)
        } else if factories < 1 {
            Some(BuildingKind::Factory)
        } else if towers < 1 {
            Some(BuildingKind::ObservationTower)
        } else if depots < 1 {
            Some(BuildingKind::Depot)
        } else if turrets < 1 {
            Some(BuildingKind::Turret)
        } else if radars < 1 {
            Some(BuildingKind::Radar)
        } else if turrets < 2 {
            Some(BuildingKind::Turret)
        } else if factories < desired_factories {
            Some(BuildingKind::Factory)
        } else if barracks < desired_barracks {
            Some(BuildingKind::Barracks)
        } else if depots < desired_depots {
            Some(BuildingKind::Depot)
        } else if turrets < desired_turrets {
            Some(BuildingKind::Turret)
        } else if towers < desired_towers {
            Some(BuildingKind::ObservationTower)
        } else {
            None
        };

        let Some(kind) = next_kind else {
            return;
        };

        // Pick a strategic target area based on building role
        let (dx, dz) = normalize_dir(export_focus.x - anchor.x, export_focus.z - anchor.z);
        let (preferred, max_radius, prefer_high_ground) = match kind {
            BuildingKind::ObservationTower => {
                // Push slightly forward toward the Export Zone / flanks for maximum sight
                let forward_offset = 6.0 + towers as f32 * 3.0;
                let lateral = match towers % 3 {
                    1 => 7.0,
                    2 => -7.0,
                    _ => 0.0,
                };
                let p = Position {
                    x: anchor.x + dx * forward_offset - dz * lateral,
                    z: anchor.z + dz * forward_offset + dx * lateral,
                };
                (p, 16, true)
            }
            BuildingKind::Turret => {
                // Guard base front and flanks facing the Export Zone
                let lateral = match turrets % 4 {
                    0 => 3.5,
                    1 => -3.5,
                    2 => 8.0,
                    _ => -8.0,
                };
                let p = Position {
                    x: anchor.x + dx * 5.0 - dz * lateral,
                    z: anchor.z + dz * 5.0 + dx * lateral,
                };
                (p, 14, true)
            }
            BuildingKind::Depot => {
                // Near staging area so Rocket Launchers reload quickly without long detours
                (staging, 12, false)
            }
            BuildingKind::Radar => {
                // Slightly behind base anchor to keep intel infrastructure protected
                let p = Position {
                    x: anchor.x - dx * 5.0,
                    z: anchor.z - dz * 5.0,
                };
                (p, 16, false)
            }
            BuildingKind::Barracks | BuildingKind::Factory => {
                // Cluster cleanly around base with breathing room
                let p = Position {
                    x: anchor.x - dx * 2.0,
                    z: anchor.z - dz * 2.0,
                };
                (p, 18, false)
            }
            BuildingKind::Wall => (anchor, 12, false),
        };

        if let Some(origin) = self.find_build_origin(
            world,
            kind,
            preferred,
            max_radius,
            prefer_high_ground,
            own_buildings,
        ) {
            commands.push(Command::PlaceBuilding {
                kind,
                origin,
                owner: self.owner,
            });
            self.last_build_tick = Some(tick);
        }
    }

    /// Searches outward around `preferred` for a legal, explored, well-spaced building origin.
    fn find_build_origin(
        &self,
        world: &World,
        kind: BuildingKind,
        preferred: Position,
        max_radius_tiles: i32,
        prefer_high_ground: bool,
        own_buildings: &[Entity],
    ) -> Option<TileCoord> {
        let def = kind.def();
        let (fw, fd) = def.footprint;
        let clamped = world.map.clamp(preferred, TILE_SIZE);
        let center_origin = world.map.snap_footprint_origin(clamped, fw, fd);

        let min_spacing = if def.can_produce { 2.0 } else { 1.25 };
        let mut best: Option<(TileCoord, f32)> = None;

        for dz in -max_radius_tiles..=max_radius_tiles {
            for dx in -max_radius_tiles..=max_radius_tiles {
                if dx * dx + dz * dz > max_radius_tiles * max_radius_tiles {
                    continue;
                }
                let origin = TileCoord {
                    x: center_origin.x + dx,
                    z: center_origin.z + dz,
                };
                // Strictly fair placement check using `Some(self.owner)`
                if !world.can_place_building(kind, origin, Some(self.owner)) {
                    continue;
                }
                let pos = world.map.footprint_center(origin, fw, fd);
                // Only build on tiles the AI has actually explored
                if !world.fog.is_explored(self.owner, &world.map, pos) {
                    continue;
                }

                // Keep spacing between own structures so tanks and produced units never get boxed in
                let mut too_close = false;
                for &be in own_buildings {
                    if let Some(b) = world.buildings.get(be) {
                        let (bmin_x, bmax_x, bmin_z, bmax_z) =
                            world.map.footprint_world_bounds(b.origin, b.width, b.depth);
                        let (min_x, max_x, min_z, max_z) =
                            world.map.footprint_world_bounds(origin, fw, fd);
                        let gap_x = (min_x - bmax_x).max(bmin_x - max_x).max(0.0);
                        let gap_z = (min_z - bmax_z).max(bmin_z - max_z).max(0.0);
                        if gap_x.hypot(gap_z) < min_spacing {
                            too_close = true;
                            break;
                        }
                    }
                }
                if too_close {
                    continue;
                }

                // Ensure production buildings have open perimeter tiles for unit exits
                if def.can_produce && !has_open_exit_tiles(world, origin, fw, fd, 3) {
                    continue;
                }

                let d = dist(pos, preferred);
                let elev_bonus = if prefer_high_ground {
                    world.map.height_at(pos.x, pos.z) * 2.5
                } else {
                    0.0
                };
                let score = d - elev_bonus;

                if best.is_none_or(|(_, bs)| score < bs) {
                    best = Some((origin, score));
                }
            }
        }

        best.map(|(o, _)| o)
    }

    /// Trains a balanced, market-aware mix of scouts, export units, and combat forces.
    fn manage_production(
        &self,
        world: &World,
        own_units: &[Entity],
        own_buildings: &[Entity],
        commands: &mut Vec<Command>,
    ) {
        let mut available_credits = world.credits(self.owner);
        if available_credits < UnitKind::Soldier.def().cost {
            return;
        }

        let completed_barracks: Vec<Entity> = own_buildings
            .iter()
            .copied()
            .filter(|&e| {
                world.construction.get(e).is_none()
                    && world
                        .buildings
                        .get(e)
                        .is_some_and(|b| b.kind == BuildingKind::Barracks)
                    && world.production.get(e).map_or(0, |pq| pq.len()) < 2
            })
            .collect();

        let completed_factories: Vec<Entity> = own_buildings
            .iter()
            .copied()
            .filter(|&e| {
                world.construction.get(e).is_none()
                    && world
                        .buildings
                        .get(e)
                        .is_some_and(|b| b.kind == BuildingKind::Factory)
                    && world.production.get(e).map_or(0, |pq| pq.len()) < 2
            })
            .collect();

        let mut scouts_alive = 0usize;
        let mut light_tanks = 0usize;
        let mut medium_tanks = 0usize;
        let mut heavy_tanks = 0usize;
        let mut rocket_launchers = 0usize;
        for &e in own_units {
            match world.kinds.get(e) {
                Some(UnitKind::Scout) => scouts_alive += 1,
                Some(UnitKind::LightTank) => light_tanks += 1,
                Some(UnitKind::MediumTank) => medium_tanks += 1,
                Some(UnitKind::HeavyTank) => heavy_tanks += 1,
                Some(UnitKind::RocketLauncher) => rocket_launchers += 1,
                _ => {}
            }
        }
        let has_depot = own_buildings.iter().any(|&e| {
            world.construction.get(e).is_none()
                && world
                    .buildings
                    .get(e)
                    .is_some_and(|b| b.kind == BuildingKind::Depot)
        });
        let export_count = self.count_role(UnitRole::Export);

        // 1. Always maintain at least 2 Scouts so fog-of-war intel keeps flowing
        if !completed_barracks.is_empty() && scouts_alive < 2 {
            let cost = UnitKind::Scout.def().cost;
            if available_credits >= cost {
                commands.push(Command::ProduceUnit {
                    buildings: completed_barracks.clone(),
                    kind: UnitKind::Scout,
                });
                available_credits -= cost;
            }
        }

        // 2. Factory production: prefer high-demand export unit when economy needs fuel,
        //    otherwise build a balanced armor + rocket support composition
        for &factory in &completed_factories {
            if available_credits < UnitKind::LightTank.def().cost {
                break;
            }
            let chosen = if available_credits < 260 && export_count < 2 {
                // Economy boost: pick the best-ROI affordable factory unit on the current market
                best_market_unit(
                    world,
                    &[UnitKind::LightTank, UnitKind::RocketLauncher, UnitKind::MediumTank],
                    available_credits,
                )
            } else if available_credits >= UnitKind::HeavyTank.def().cost
                && heavy_tanks * 2 < medium_tanks + light_tanks
            {
                Some(UnitKind::HeavyTank)
            } else if has_depot
                && available_credits >= UnitKind::RocketLauncher.def().cost
                && rocket_launchers < 2
            {
                Some(UnitKind::RocketLauncher)
            } else if available_credits >= UnitKind::MediumTank.def().cost
                && medium_tanks <= light_tanks + 1
            {
                Some(UnitKind::MediumTank)
            } else if available_credits >= UnitKind::LightTank.def().cost {
                Some(UnitKind::LightTank)
            } else {
                None
            };

            if let Some(kind) = chosen {
                let cost = kind.def().cost;
                if available_credits >= cost {
                    commands.push(Command::ProduceUnit {
                        buildings: vec![factory],
                        kind,
                    });
                    available_credits -= cost;
                    match kind {
                        UnitKind::LightTank => light_tanks += 1,
                        UnitKind::MediumTank => medium_tanks += 1,
                        UnitKind::HeavyTank => heavy_tanks += 1,
                        UnitKind::RocketLauncher => rocket_launchers += 1,
                        _ => {}
                    }
                }
            }
        }

        // 3. Barracks production: train Soldiers or high-demand Scouts for steady export income
        //    and infantry screen (save credits if we have an idle Factory and are close to a tank)
        let should_save_for_factory = !completed_factories.is_empty()
            && available_credits >= 80
            && available_credits < UnitKind::LightTank.def().cost
            && export_count > 0;

        if !should_save_for_factory {
            for &barracks in &completed_barracks {
                let kind = best_market_unit(
                    world,
                    &[UnitKind::Soldier, UnitKind::Scout],
                    available_credits,
                );
                if let Some(kind) = kind {
                    let cost = kind.def().cost;
                    if available_credits >= cost {
                        commands.push(Command::ProduceUnit {
                            buildings: vec![barracks],
                            kind,
                        });
                        available_credits -= cost;
                    }
                }
            }
        }
    }

    /// Coordinates timed unit exports into the shared Export Zone ahead of each cargo helicopter pickup.
    fn manage_exports(
        &mut self,
        world: &World,
        own_units: &[Entity],
        commands: &mut Vec<Command>,
    ) {
        let Some(zone) = world.export_zones.first().copied() else {
            return;
        };

        // Bankruptcy safeguard: if credits are too low to train a LightTank and we have no
        // export units queued, promote one surplus non-Artillery unit to Export so income resumes.
        let credits = world.credits(self.owner);
        let export_count = self.count_role(UnitRole::Export);
        let staging_count = self.count_role(UnitRole::AttackStaging);
        let guard_count = self.count_role(UnitRole::ExportGuard);
        if credits < UnitKind::LightTank.def().cost
            && export_count == 0
            && (staging_count + guard_count) >= 3
            && self.intel.under_attack_pos.is_none()
        {
            // Pick the highest-demand eligible staging/guard unit (preferring AttackStaging first)
            let candidate = own_units
                .iter()
                .copied()
                .filter(|&e| {
                    matches!(
                        self.roles.get(&entity_key(e)),
                        Some(UnitRole::AttackStaging | UnitRole::ExportGuard)
                    ) && world.can_move(e)
                        && !matches!(
                            world.kinds.get(e),
                            Some(UnitKind::Artillery | UnitKind::HeavyTank)
                        )
                })
                .max_by_key(|&e| {
                    let kind = world.kinds.get(e).copied().unwrap_or(UnitKind::Soldier);
                    let prefer_staging =
                        u32::from(self.roles.get(&entity_key(e)) == Some(&UnitRole::AttackStaging));
                    (prefer_staging, world.export_market.price_for(kind))
                });
            if let Some(e) = candidate {
                self.roles.insert(entity_key(e), UnitRole::Export);
            }
        }

        let secs_until_pickup = world.cargo_helicopter.secs_until_pickup();
        let staging = self.staging_point.or(self.base_anchor);
        let mut to_extract = Vec::new();
        let mut to_stage = Vec::new();

        for &e in own_units {
            if self.roles.get(&entity_key(e)) != Some(&UnitRole::Export) || !world.can_move(e) {
                continue;
            }
            let Some(&pos) = world.positions.get(e) else {
                continue;
            };
            if zone.contains_export(pos) {
                continue;
            }
            // Don't re-issue Extract if already heading into the Export Zone
            if world
                .move_targets
                .get(e)
                .is_some_and(|mt| zone.contains_export(mt.0))
            {
                continue;
            }

            let speed = world.speeds.get(e).map_or(2.5, |s| s.0).max(0.5);
            let travel_secs = dist(pos, zone.center) / speed;
            // Launch export run so units arrive ~8–10s before the cargo helicopter collects
            let launch_window = (travel_secs + 10.0).min(45.0);
            if secs_until_pickup <= launch_window && secs_until_pickup >= 1.5 {
                to_extract.push(e);
            } else if let Some(sp) = staging {
                if dist(pos, sp) > 5.0 && world.move_targets.get(e).is_none() {
                    to_stage.push(e);
                }
            }
        }

        if !to_extract.is_empty() {
            commands.push(Command::Extract { units: to_extract });
        }
        if !to_stage.is_empty() {
            if let Some(sp) = staging {
                commands.push(Command::Move {
                    units: to_stage,
                    target: sp,
                    append: false,
                });
            }
        }
    }

    /// Sends Scouts to uncover unexplored fog cells, check the Export Zone, and verify Radar blips.
    fn manage_scouts(
        &mut self,
        world: &World,
        tick: u64,
        own_units: &[Entity],
        commands: &mut Vec<Command>,
    ) {
        let Some(anchor) = self.base_anchor else {
            return;
        };

        for &e in own_units {
            let key = entity_key(e);
            if self.roles.get(&key) != Some(&UnitRole::Scout) || !world.can_move(e) {
                continue;
            }
            let Some(&pos) = world.positions.get(e) else {
                continue;
            };

            // Self-preservation: if a dangerous enemy is right on top of the scout, disengage
            let close_danger = self
                .intel
                .visible_now
                .iter()
                .filter(|c| !c.is_building && !world.is_in_armistice_zone(c.pos))
                .find(|c| dist(pos, c.pos) < 7.5);
            if let Some(threat) = close_danger {
                let (rx, rz) = normalize_dir(pos.x - threat.pos.x, pos.z - threat.pos.z);
                let retreat = world.map.clamp(
                    Position { x: pos.x + rx * 9.0, z: pos.z + rz * 9.0 },
                    MAX_UNIT_RADIUS,
                );
                if let Some(dest) = world.map.nearest_passable(retreat) {
                    self.scout_targets.insert(key, dest);
                    commands.push(Command::Move {
                        units: vec![e],
                        target: dest,
                        append: false,
                    });
                }
                continue;
            }

            // Keep current route if still moving toward an unvisited destination
            let needs_target = match (world.move_targets.get(e), self.scout_targets.get(&key)) {
                (Some(mt), _) => {
                    dist(pos, mt.0) < 3.0 || world.is_pos_visible_to(self.owner, mt.0)
                }
                (None, _) => true,
            };
            if !needs_target {
                continue;
            }

            let other_targets: Vec<Position> = self
                .scout_targets
                .iter()
                .filter(|&(&ok, _)| ok != key)
                .map(|(_, &p)| p)
                .collect();

            if let Some(dest) = self.pick_scout_destination(world, tick, pos, anchor, &other_targets) {
                self.scout_targets.insert(key, dest);
                commands.push(Command::Move {
                    units: vec![e],
                    target: dest,
                    append: false,
                });
            }
        }
    }

    fn pick_scout_destination(
        &self,
        world: &World,
        tick: u64,
        scout_pos: Position,
        base_anchor: Position,
        other_targets: &[Position],
    ) -> Option<Position> {
        // 1. If the Export Zone hasn't been explored yet, send a scout to check the center first
        if let Some(zone) = world.export_zones.first() {
            if world.fog.state_at(self.owner, &world.map, zone.center) == FogState::Unexplored
                && !other_targets.iter().any(|&p| dist(p, zone.center) < 10.0)
            {
                let (dx, dz) =
                    normalize_dir(base_anchor.x - zone.center.x, base_anchor.z - zone.center.z);
                let edge = Position {
                    x: zone.center.x + dx * (zone.armistice_radius + 1.5),
                    z: zone.center.z + dz * (zone.armistice_radius + 1.5),
                };
                if let Some(dest) = world.map.nearest_passable(world.map.clamp(edge, MAX_UNIT_RADIUS))
                {
                    return Some(dest);
                }
            }
        }

        // 2. If Radar detects blips we haven't directly identified yet, approach at vision range
        if let Some((cluster, seen_tick)) = self.intel.last_radar_cluster {
            if tick.saturating_sub(seen_tick) <= 200
                && !world.is_pos_visible_to(self.owner, cluster)
                && self.intel.known_buildings.is_empty()
                && !other_targets.iter().any(|&p| dist(p, cluster) < 14.0)
            {
                let (dx, dz) = normalize_dir(scout_pos.x - cluster.x, scout_pos.z - cluster.z);
                let standoff = Position {
                    x: cluster.x + dx * 10.5,
                    z: cluster.z + dz * 10.5,
                };
                if let Some(dest) =
                    world.map.nearest_passable(world.map.clamp(standoff, MAX_UNIT_RADIUS))
                {
                    return Some(dest);
                }
            }
        }

        // 3. Otherwise sweep unexplored map cells first, then oldest-visited explored cells
        let mut best: Option<(Position, f32)> = None;
        for &(pt, last_visited) in &self.explore_points {
            let state = world.fog.state_at(self.owner, &world.map, pt);
            let d_scout = dist(scout_pos, pt);
            if d_scout < 4.0 {
                continue;
            }
            let d_base = dist(base_anchor, pt);
            let mut score = match state {
                FogState::Unexplored => 1000.0 - d_scout * 1.1 + d_base * 0.35,
                FogState::Explored => {
                    let age_secs = tick.saturating_sub(last_visited) as f32 * TICK_DURATION;
                    age_secs * 2.0 - d_scout * 0.8
                }
                FogState::Visible => -500.0,
            };
            if other_targets.iter().any(|&ot| dist(ot, pt) < 14.0) {
                score -= 400.0;
            }
            if best.is_none_or(|(_, bs)| score > bs) {
                best = Some((pt, score));
            }
        }

        best.map(|(p, _)| p)
    }

    /// Routes empty finite-ammo units (Rocket Launchers) back to a completed Depot to reload.
    fn manage_resupply(
        &mut self,
        world: &World,
        own_units: &[Entity],
        own_buildings: &[Entity],
        commands: &mut Vec<Command>,
    ) {
        let completed_depots: Vec<Position> = own_buildings
            .iter()
            .copied()
            .filter(|&e| {
                world.construction.get(e).is_none()
                    && world
                        .buildings
                        .get(e)
                        .is_some_and(|b| b.kind == BuildingKind::Depot)
            })
            .filter_map(|e| world.positions.get(e).copied())
            .collect();

        if completed_depots.is_empty() {
            return;
        }

        for &e in own_units {
            let Some(wpn) = world.weapons.get(e) else {
                continue;
            };
            if wpn.def.max_ammo.is_none() {
                continue;
            }
            let key = entity_key(e);
            let role = self.roles.get(&key).copied();

            if wpn.is_empty() && role != Some(UnitRole::Resupplying) {
                self.roles.insert(key, UnitRole::Resupplying);
            }

            if self.roles.get(&key) == Some(&UnitRole::Resupplying) {
                if !wpn.needs_ammo() {
                    self.roles.insert(key, UnitRole::AttackStaging);
                    if let Some(sp) = self.staging_point {
                        commands.push(Command::Move {
                            units: vec![e],
                            target: sp,
                            append: false,
                        });
                    }
                    continue;
                }

                let Some(&pos) = world.positions.get(e) else {
                    continue;
                };
                if world.is_near_friendly_depot(self.owner, pos) {
                    continue;
                }
                let nearest = completed_depots
                    .iter()
                    .copied()
                    .min_by(|&a, &b| dist_sq(pos, a).total_cmp(&dist_sq(pos, b)));
                if let Some(depot_pos) = nearest {
                    let already_heading = world
                        .move_targets
                        .get(e)
                        .is_some_and(|mt| dist(mt.0, depot_pos) <= 3.5);
                    if !already_heading {
                        let (dx, dz) = normalize_dir(pos.x - depot_pos.x, pos.z - depot_pos.z);
                        let stop = Position {
                            x: depot_pos.x + dx * 2.5,
                            z: depot_pos.z + dz * 2.5,
                        };
                        if let Some(dest) =
                            world.map.nearest_passable(world.map.clamp(stop, MAX_UNIT_RADIUS))
                        {
                            commands.push(Command::Move {
                                units: vec![e],
                                target: dest,
                                append: false,
                            });
                        }
                    }
                }
            }
        }
    }

    /// Detects threats to the AI base and rallies defenders + idle staging forces to intercept.
    /// Returns `true` if the base is actively threatened.
    fn manage_defense(
        &self,
        world: &World,
        tick: u64,
        own_units: &[Entity],
        own_buildings: &[Entity],
        commands: &mut Vec<Command>,
    ) -> bool {
        let Some(anchor) = self.base_anchor else {
            return false;
        };

        // Check for any visible enemy near the base anchor or any AI building
        let base_threats: Vec<VisibleContact> = self
            .intel
            .visible_now
            .iter()
            .copied()
            .filter(|c| !world.is_in_armistice_zone(c.pos))
            .filter(|c| {
                dist(c.pos, anchor) <= BASE_DEFENSE_RADIUS
                    || own_buildings.iter().any(|&be| {
                        world
                            .positions
                            .get(be)
                            .is_some_and(|&bp| dist(c.pos, bp) <= BASE_DEFENSE_RADIUS)
                    })
            })
            .collect();

        let recent_damage_pos = self.intel.under_attack_pos.and_then(|(p, t)| {
            (tick.saturating_sub(t) <= UNDER_ATTACK_MEMORY_TICKS).then_some(p)
        });

        let threatened = !base_threats.is_empty() || recent_damage_pos.is_some();

        for &e in own_units {
            let role = self.roles.get(&entity_key(e)).copied();
            let is_defender = match role {
                Some(UnitRole::Defense) => true,
                Some(UnitRole::AttackStaging) => threatened,
                _ => false,
            };
            if !is_defender {
                continue;
            }

            if threatened {
                if !base_threats.is_empty() {
                    self.command_unit_engage(world, e, &base_threats, anchor, commands);
                } else if let Some(alert_pos) = recent_damage_pos {
                    self.command_unit_advance(world, e, alert_pos, commands);
                }
            } else if role == Some(UnitRole::Defense) {
                // Return idle defenders to guard between base and staging point
                let guard_spot = self.staging_point.unwrap_or(anchor);
                if let Some(&pos) = world.positions.get(e) {
                    if dist(pos, guard_spot) > 7.0
                        && world.move_targets.get(e).is_none()
                        && world.attack_targets.get(e).is_none()
                    {
                        self.command_unit_advance(world, e, guard_spot, commands);
                    }
                }
            }
        }

        threatened
    }

    /// Positions a small detachment outside the Armistice Zone to protect exports and contest the center.
    fn manage_export_guards(
        &self,
        world: &World,
        own_units: &[Entity],
        base_under_threat: bool,
        commands: &mut Vec<Command>,
    ) {
        let Some(zone) = world.export_zones.first().copied() else {
            return;
        };
        let Some(guard_pos) = self.export_guard_point else {
            return;
        };

        let center_threats: Vec<VisibleContact> = self
            .intel
            .visible_now
            .iter()
            .copied()
            .filter(|c| !world.is_in_armistice_zone(c.pos))
            .filter(|c| dist(c.pos, zone.center) <= zone.armistice_radius + 11.0)
            .collect();

        for &e in own_units {
            if self.roles.get(&entity_key(e)) != Some(&UnitRole::ExportGuard) {
                continue;
            }
            if !center_threats.is_empty() {
                self.command_unit_engage(world, e, &center_threats, guard_pos, commands);
            } else if !base_under_threat {
                if let Some(&pos) = world.positions.get(e) {
                    if dist(pos, guard_pos) > 5.0
                        && world.move_targets.get(e).is_none()
                        && world.attack_targets.get(e).is_none()
                    {
                        commands.push(Command::Move {
                            units: vec![e],
                            target: guard_pos,
                            append: false,
                        });
                    }
                }
            }
        }
    }

    /// Stages combat units until a credible strike force is ready AND enemy intel has been
    /// gathered, then launches and directs coordinated offensive waves.
    fn manage_attack_waves(
        &mut self,
        world: &World,
        tick: u64,
        own_units: &[Entity],
        base_under_threat: bool,
        commands: &mut Vec<Command>,
    ) {
        let Some(anchor) = self.base_anchor else {
            return;
        };
        let staging = self.staging_point.unwrap_or(anchor);

        // 1. Update an already-active wave if one is in the field
        if let Some(mut wave) = self.active_wave {
            let wave_units: Vec<Entity> = own_units
                .iter()
                .copied()
                .filter(|&e| self.roles.get(&entity_key(e)) == Some(&UnitRole::AttackWave(wave.id)))
                .collect();

            if wave_units.is_empty() {
                self.active_wave = None;
                self.last_wave_end_tick = tick;
            } else {
                let remaining_hp: i32 = wave_units
                    .iter()
                    .filter_map(|&e| world.healths.get(e).map(|h| h.current.max(0)))
                    .sum();

                // Retreat & regroup if wave is heavily depleted and isn't finishing an obvious lone target
                let severely_depleted = remaining_hp * 100 < wave.initial_hp.max(1) * 30
                    && wave_units.len() <= 2;

                if severely_depleted {
                    for &e in &wave_units {
                        self.roles.insert(entity_key(e), UnitRole::AttackStaging);
                        if world
                            .anchors
                            .get(e)
                            .is_some_and(|a| a.phase == AnchorPhase::Anchored)
                        {
                            commands.push(Command::Detach { units: vec![e] });
                        }
                    }
                    let mobile: Vec<Entity> = wave_units
                        .iter()
                        .copied()
                        .filter(|&e| world.can_move(e))
                        .collect();
                    if !mobile.is_empty() {
                        commands.push(Command::Move {
                            units: mobile,
                            target: staging,
                            append: false,
                        });
                    }
                    self.active_wave = None;
                    self.last_wave_end_tick = tick;
                    return;
                }

                // Compute wave centroid
                let mut cx = 0.0_f32;
                let mut cz = 0.0_f32;
                let mut cn = 0u32;
                for &e in &wave_units {
                    if let Some(&p) = world.positions.get(e) {
                        cx += p.x;
                        cz += p.z;
                        cn += 1;
                    }
                }
                let centroid = if cn > 0 {
                    Position { x: cx / cn as f32, z: cz / cn as f32 }
                } else {
                    staging
                };

                // Direct wave members: actively engage nearby visible enemies, else advance to objective
                let nearby_enemies: Vec<VisibleContact> = self
                    .intel
                    .visible_now
                    .iter()
                    .copied()
                    .filter(|c| !world.is_in_armistice_zone(c.pos))
                    .filter(|c| dist(c.pos, centroid) <= 22.0 || dist(c.pos, wave.target_pos) <= 14.0)
                    .collect();

                if !nearby_enemies.is_empty() {
                    for &e in &wave_units {
                        self.command_unit_engage(
                            world,
                            e,
                            &nearby_enemies,
                            wave.target_pos,
                            commands,
                        );
                    }
                } else {
                    // Check if we arrived at the target area and found it cleared
                    let arrived = dist(centroid, wave.target_pos) <= 6.5
                        || (world.is_pos_visible_to(self.owner, wave.target_pos)
                            && dist(centroid, wave.target_pos) <= 10.0);
                    if arrived {
                        if let Some(next_target) =
                            self.intel.best_offensive_target(centroid, world, tick)
                        {
                            if dist(next_target, wave.target_pos) > 5.0 {
                                wave.target_pos = next_target;
                                self.active_wave = Some(wave);
                            } else {
                                // Area cleared, no further targets -> return to staging
                                for &e in &wave_units {
                                    self.roles.insert(entity_key(e), UnitRole::AttackStaging);
                                }
                                self.active_wave = None;
                                self.last_wave_end_tick = tick;
                                return;
                            }
                        } else {
                            // No more known targets -> return to staging to regroup
                            for &e in &wave_units {
                                self.roles.insert(entity_key(e), UnitRole::AttackStaging);
                                if world
                                    .anchors
                                    .get(e)
                                    .is_some_and(|a| a.phase == AnchorPhase::Anchored)
                                {
                                    commands.push(Command::Detach { units: vec![e] });
                                }
                            }
                            let mobile: Vec<Entity> = wave_units
                                .iter()
                                .copied()
                                .filter(|&e| world.can_move(e))
                                .collect();
                            if !mobile.is_empty() {
                                commands.push(Command::Move {
                                    units: mobile,
                                    target: staging,
                                    append: false,
                                });
                            }
                            self.active_wave = None;
                            self.last_wave_end_tick = tick;
                            return;
                        }
                    }

                    // Advance idle wave units toward target
                    for &e in &wave_units {
                        self.command_unit_advance(world, e, wave.target_pos, commands);
                    }
                }

                // Safety timeout: if a wave somehow got stuck for > 3 minutes with no combat, regroup
                if tick.saturating_sub(wave.launched_tick) > 3600 && nearby_enemies.is_empty() {
                    for &e in &wave_units {
                        self.roles.insert(entity_key(e), UnitRole::AttackStaging);
                    }
                    self.active_wave = None;
                    self.last_wave_end_tick = tick;
                }
            }
            return;
        }

        // 2. Keep idle AttackStaging units gathered neatly at the staging point
        let staging_units: Vec<Entity> = own_units
            .iter()
            .copied()
            .filter(|&e| self.roles.get(&entity_key(e)) == Some(&UnitRole::AttackStaging))
            .collect();

        if !base_under_threat {
            let mut stragglers = Vec::new();
            for &e in &staging_units {
                if !world.can_move(e) {
                    continue;
                }
                if let Some(&pos) = world.positions.get(e) {
                    if dist(pos, staging) > 6.5
                        && world.move_targets.get(e).is_none()
                        && world.attack_targets.get(e).is_none()
                    {
                        stragglers.push(e);
                    }
                }
            }
            if !stragglers.is_empty() {
                commands.push(Command::Move {
                    units: stragglers,
                    target: staging,
                    append: false,
                });
            }
        }

        // 3. Check if conditions are met to launch a new measured attack wave
        if base_under_threat {
            return;
        }
        let elapsed_secs = tick as f32 * TICK_DURATION;
        if elapsed_secs < FIRST_WAVE_MIN_SECS {
            return;
        }
        if self.waves_launched > 0
            && (tick.saturating_sub(self.last_wave_end_tick) as f32 * TICK_DURATION)
                < WAVE_COOLDOWN_SECS
        {
            return;
        }

        // Strictly fair: MUST have discovered a target via vision or Radar before launching!
        let Some(target_pos) = self.intel.best_offensive_target(staging, world, tick) else {
            return;
        };

        let ready_units: Vec<Entity> = staging_units
            .iter()
            .copied()
            .filter(|&e| world.weapons.get(e).is_none_or(|w| !w.is_empty()))
            .collect();

        let min_units = (6 + self.waves_launched as usize).min(10);
        let min_hp = (900 + self.waves_launched as i32 * 150).min(1650);
        let total_hp: i32 = ready_units
            .iter()
            .filter_map(|&e| world.healths.get(e).map(|h| h.current.max(0)))
            .sum();

        if ready_units.len() < min_units || total_hp < min_hp {
            return;
        }

        // Launch coordinated wave!
        let wave_id = self.next_wave_id;
        self.next_wave_id += 1;
        self.waves_launched += 1;

        let mut formation_vanguard = Vec::new();
        for &e in &ready_units {
            self.roles.insert(entity_key(e), UnitRole::AttackWave(wave_id));
            if world.anchors.get(e).is_none() && world.can_move(e) {
                formation_vanguard.push(e);
            } else {
                self.command_unit_advance(world, e, target_pos, commands);
            }
        }

        if formation_vanguard.len() >= 3 {
            commands.push(Command::SetFormation {
                units: formation_vanguard.clone(),
                kind: FormationKind::Wedge,
            });
            commands.push(Command::Move {
                units: formation_vanguard,
                target: target_pos,
                append: false,
            });
        } else if !formation_vanguard.is_empty() {
            commands.push(Command::Move {
                units: formation_vanguard,
                target: target_pos,
                append: false,
            });
        }

        self.active_wave = Some(ActiveWave {
            id: wave_id,
            target_pos,
            initial_hp: total_hp,
            launched_tick: tick,
        });
    }

    /// Directs a single unit to engage the highest-priority visible contact, with special
    /// anchor/standoff handling for deployable Artillery.
    fn command_unit_engage(
        &self,
        world: &World,
        e: Entity,
        threats: &[VisibleContact],
        fallback_pos: Position,
        commands: &mut Vec<Command>,
    ) {
        let Some(&pos) = world.positions.get(e) else {
            return;
        };
        let Some(wpn) = world.weapons.get(e) else {
            return;
        };
        if wpn.is_empty() {
            return;
        }

        // Deployable Artillery micro: anchor at long standoff range, detach if out of range or crowded
        if let Some(anchor) = world.anchors.get(e) {
            let max_range = wpn.def.range;
            let in_range_target = pick_best_target(pos, threats, max_range);
            let too_close = threats.iter().any(|t| !t.is_building && dist(pos, t.pos) < 5.0);

            match anchor.phase {
                AnchorPhase::Anchored => {
                    if let Some(target) = in_range_target {
                        if !too_close {
                            if !matches!(
                                world.attack_targets.get(e),
                                Some(AttackTarget::Unit(cur)) if *cur == target.entity
                            ) {
                                commands.push(Command::AttackUnit {
                                    units: vec![e],
                                    target: target.entity,
                                });
                            }
                        } else {
                            commands.push(Command::Detach { units: vec![e] });
                        }
                    } else {
                        commands.push(Command::Detach { units: vec![e] });
                    }
                }
                AnchorPhase::Mobile => {
                    if in_range_target.is_some() && !too_close {
                        commands.push(Command::Anchor { units: vec![e] });
                    } else if let Some(target) = pick_best_target(pos, threats, f32::INFINITY) {
                        let (dx, dz) = normalize_dir(pos.x - target.pos.x, pos.z - target.pos.z);
                        let standoff = Position {
                            x: target.pos.x + dx * (max_range - 2.5).max(8.0),
                            z: target.pos.z + dz * (max_range - 2.5).max(8.0),
                        };
                        self.issue_move_if_needed(world, e, standoff, commands);
                    } else {
                        self.issue_move_if_needed(world, e, fallback_pos, commands);
                    }
                }
                AnchorPhase::Anchoring { .. } | AnchorPhase::Detaching { .. } => {}
            }
            return;
        }

        // Mobile direct/rocket combat unit: pick best visible target and attack
        let Some(best) = pick_best_target(pos, threats, f32::INFINITY) else {
            return;
        };
        if !matches!(
            world.attack_targets.get(e),
            Some(AttackTarget::Unit(cur)) if *cur == best.entity
        ) {
            commands.push(Command::AttackUnit {
                units: vec![e],
                target: best.entity,
            });
        }
    }

    /// Advances a unit toward `dest`, detaching anchored Artillery first if needed.
    fn command_unit_advance(
        &self,
        world: &World,
        e: Entity,
        dest: Position,
        commands: &mut Vec<Command>,
    ) {
        if let Some(anchor) = world.anchors.get(e) {
            match anchor.phase {
                AnchorPhase::Anchored => {
                    commands.push(Command::Detach { units: vec![e] });
                    return;
                }
                AnchorPhase::Anchoring { .. } | AnchorPhase::Detaching { .. } => return,
                AnchorPhase::Mobile => {
                    // Artillery stops at standoff range rather than driving onto the front line
                    if let Some(&pos) = world.positions.get(e) {
                        let range = world
                            .weapons
                            .get(e)
                            .map_or(16.0, |w| (w.def.range - 3.0).max(10.0));
                        if dist(pos, dest) > range {
                            let (dx, dz) = normalize_dir(pos.x - dest.x, pos.z - dest.z);
                            let standoff = Position {
                                x: dest.x + dx * range,
                                z: dest.z + dz * range,
                            };
                            self.issue_move_if_needed(world, e, standoff, commands);
                        }
                    }
                    return;
                }
            }
        }

        self.issue_move_if_needed(world, e, dest, commands);
    }

    fn issue_move_if_needed(
        &self,
        world: &World,
        e: Entity,
        dest: Position,
        commands: &mut Vec<Command>,
    ) {
        if !world.can_move(e) {
            return;
        }
        let clamped = world.map.clamp(dest, MAX_UNIT_RADIUS);
        let Some(passable) = world.map.nearest_passable(clamped) else {
            return;
        };

        // Already moving in a formation toward a similar destination? Leave formation intact.
        if let Some(&fid) = world.formation_members.get(e) {
            if let Some(group) = world.formations.get(&fid) {
                if group.target.is_some_and(|gt| dist(gt, passable) <= 3.0) {
                    return;
                }
            }
        }
        if world
            .move_targets
            .get(e)
            .is_some_and(|mt| dist(mt.0, passable) <= 2.5)
        {
            return;
        }
        if world
            .positions
            .get(e)
            .is_some_and(|&pos| dist(pos, passable) <= 2.0)
        {
            return;
        }
        commands.push(Command::Move {
            units: vec![e],
            target: passable,
            append: false,
        });
    }
}

#[inline]
fn entity_key(e: Entity) -> (u32, u32) {
    (e.index, e.generation)
}

#[inline]
fn dist_sq(a: Position, b: Position) -> f32 {
    let dx = a.x - b.x;
    let dz = a.z - b.z;
    dx * dx + dz * dz
}

#[inline]
fn dist(a: Position, b: Position) -> f32 {
    dist_sq(a, b).sqrt()
}

fn normalize_dir(dx: f32, dz: f32) -> (f32, f32) {
    let len = dx.hypot(dz);
    if len <= 1e-4 {
        (-1.0, 0.0)
    } else {
        (dx / len, dz / len)
    }
}

fn building_slot(kind: BuildingKind) -> usize {
    match kind {
        BuildingKind::ObservationTower => 0,
        BuildingKind::Barracks => 1,
        BuildingKind::Factory => 2,
        BuildingKind::Turret => 3,
        BuildingKind::Wall => 4,
        BuildingKind::Depot => 5,
        BuildingKind::Radar => 6,
    }
}

fn has_open_exit_tiles(
    world: &World,
    origin: TileCoord,
    fw: u32,
    fd: u32,
    min_open: usize,
) -> bool {
    let mut open = 0usize;
    for tz in (origin.z - 1)..=(origin.z + fd as i32) {
        for tx in (origin.x - 1)..=(origin.x + fw as i32) {
            let inside = tx >= origin.x
                && tx < origin.x + fw as i32
                && tz >= origin.z
                && tz < origin.z + fd as i32;
            if inside {
                continue;
            }
            if world.map.is_tile_passable(TileCoord { x: tx, z: tz }) {
                open += 1;
                if open >= min_open {
                    return true;
                }
            }
        }
    }
    false
}

fn compute_threat_value(world: &World, e: Entity, is_building: bool, max_hp: i32) -> f32 {
    if is_building {
        if let Some(b) = world.buildings.get(e) {
            return match b.kind {
                BuildingKind::Turret => 35.0,
                BuildingKind::ObservationTower if b.machine_gun => 30.0,
                BuildingKind::Factory => 28.0,
                BuildingKind::Barracks => 24.0,
                BuildingKind::Radar => 20.0,
                _ => 12.0,
            };
        }
        return 10.0;
    }
    let weapon_bonus = world.weapons.get(e).map_or(0.0, |w| {
        (w.def.damage as f32 / w.def.cooldown.max(0.25)) * 1.5
    });
    weapon_bonus + max_hp as f32 * 0.05
}

fn pick_best_target(
    from: Position,
    threats: &[VisibleContact],
    max_range: f32,
) -> Option<VisibleContact> {
    let mut best: Option<(VisibleContact, f32)> = None;
    for &c in threats {
        let d = dist(from, c.pos);
        if d > max_range {
            continue;
        }
        // Prefer closer, high-threat, and already-damaged enemies for clean focus fire
        let damaged_bonus = (1.0 - (c.hp as f32 / c.max_hp.max(1) as f32).clamp(0.0, 1.0)) * 15.0;
        let score = c.threat_value + damaged_bonus - d * 2.2;
        if best.is_none_or(|(_, bs)| score > bs) {
            best = Some((c, score));
        }
    }
    best.map(|(c, _)| c)
}

/// Picks the affordable unit from `candidates` with the best export profit per second of build time.
fn best_market_unit(
    world: &World,
    candidates: &[UnitKind],
    available_credits: u32,
) -> Option<UnitKind> {
    let mut best: Option<(UnitKind, f32)> = None;
    for &kind in candidates {
        let def = kind.def();
        if def.cost > available_credits {
            continue;
        }
        let price = world.export_market.price_for(kind);
        let profit = price.saturating_sub(def.cost) as f32;
        let rate = profit / def.build_time().max(1.0);
        if best.is_none_or(|(_, br)| rate > br) {
            best = Some((kind, rate));
        }
    }
    best.map(|(k, _)| k)
}

/// Ensures build-speed multiplier from `difficulty` is applied to `world` for `ai.owner()`.
pub fn apply_ai_difficulty(world: &mut World, ai: &AiController) {
    world.set_build_speed(ai.owner(), ai.difficulty().build_speed_multiplier());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::export_zone::ExportZone;
    use crate::sim::map::{terrain::TerrainKind, Map};
    use crate::sim::Sim;

    fn flat_sim(w: u32, h: u32) -> Sim {
        let mut sim = Sim::new();
        let all: Vec<Entity> = sim.world.positions.iter().map(|(e, _)| e).collect();
        for e in all {
            sim.world.despawn(e);
        }
        sim.world.map = Map::from_tiles(w, h, vec![TerrainKind::Grass; (w * h) as usize]);
        sim.world.fog = crate::sim::fog::FogOfWar::new(&sim.world.map);
        sim.world.export_zones.clear();
        sim.world.credits.clear();
        sim.world.add_credits(0, 250);
        sim.world.add_credits(1, 250);
        sim
    }

    fn step_with_ai(sim: &mut Sim, ai: &mut AiController, ticks: u32) {
        for _ in 0..ticks {
            let cmds = ai.update(&sim.world, sim.tick_count);
            for cmd in cmds {
                sim.push_command(cmd);
            }
            sim.tick();
        }
    }

    #[test]
    fn difficulty_scales_structure_and_unit_build_times_for_ai_only() {
        let mut sim = flat_sim(32, 32);
        let easy_ai = AiController::new(1, AiDifficulty::Easy);
        let normal_ai = AiController::new(1, AiDifficulty::Normal);
        let hard_ai = AiController::new(1, AiDifficulty::Hard);

        // Human player stays at 1.0x
        let p0_barracks = sim
            .world
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 2, z: 2 }, 0)
            .unwrap();
        let p0_ticks = sim.world.construction.get(p0_barracks).unwrap().total_ticks;

        // Easy (< 1.0x -> slower, more ticks)
        apply_ai_difficulty(&mut sim.world, &easy_ai);
        let easy_b = sim
            .world
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 10, z: 2 }, 1)
            .unwrap();
        let easy_ticks = sim.world.construction.get(easy_b).unwrap().total_ticks;

        // Normal (> 1.0x -> slightly faster, fewer ticks)
        apply_ai_difficulty(&mut sim.world, &normal_ai);
        let norm_b = sim
            .world
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 18, z: 2 }, 1)
            .unwrap();
        let norm_ticks = sim.world.construction.get(norm_b).unwrap().total_ticks;

        // Hard (fastest)
        apply_ai_difficulty(&mut sim.world, &hard_ai);
        let hard_b = sim
            .world
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 24, z: 2 }, 1)
            .unwrap();
        let hard_ticks = sim.world.construction.get(hard_b).unwrap().total_ticks;

        assert!(easy_ticks > p0_ticks, "Easy ({easy_ticks}) should be slower than player ({p0_ticks})");
        assert!(norm_ticks < p0_ticks, "Normal ({norm_ticks}) should be slightly faster than player ({p0_ticks})");
        assert!(hard_ticks < norm_ticks, "Hard ({hard_ticks}) should be faster than Normal ({norm_ticks})");

        // Unit production also scales by build speed
        sim.world.construction.remove(p0_barracks);
        sim.world.construction.remove(norm_b);
        apply_ai_difficulty(&mut sim.world, &normal_ai);
        sim.world.queue_unit_production(&[p0_barracks], UnitKind::Soldier);
        sim.world.queue_unit_production(&[norm_b], UnitKind::Soldier);
        let p0_unit_ticks = sim.world.production.get(p0_barracks).unwrap().front().unwrap().total_ticks;
        let ai_unit_ticks = sim.world.production.get(norm_b).unwrap().front().unwrap().total_ticks;
        assert!(
            ai_unit_ticks < p0_unit_ticks,
            "Normal AI unit build time ({ai_unit_ticks}) should be slightly faster than player ({p0_unit_ticks})"
        );
    }

    #[test]
    fn ai_strictly_obeys_fog_and_never_attacks_undiscovered_player() {
        let mut sim = flat_sim(60, 60);
        // Player 0 sits far NW in unexplored fog
        sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -24.5, z: -24.5 }, 0);
        sim.world
            .spawn_building(BuildingKind::Factory, TileCoord { x: 8, z: 4 }, 0)
            .unwrap();

        // AI sits far SE with a large staging army (enough to launch a wave!) but NO scouts
        for i in 0..8 {
            sim.world.spawn_unit(
                UnitKind::MediumTank,
                Position { x: 20.5 + (i % 4) as f32 * 1.5, z: 20.5 + (i / 4) as f32 * 1.5 },
                1,
            );
        }

        let mut ai = AiController::new(1, AiDifficulty::Normal);
        apply_ai_difficulty(&mut sim.world, &ai);

        // Run past the 60s first-wave timer (80 seconds = 1600 ticks)
        step_with_ai(&mut sim, &mut ai, 1600);

        assert!(
            ai.intel.known_buildings.is_empty() && ai.intel.known_units.is_empty(),
            "AI must not have any knowledge of player entities concealed in fog"
        );
        assert!(
            ai.active_wave.is_none(),
            "AI must not launch an attack wave before legitimately discovering the player"
        );
    }

    #[test]
    fn ai_expands_infrastructure_scouts_and_uses_export_zone_on_bundled_map() {
        let mut sim = Sim::new();
        let mut ai = AiController::new(AI_PLAYER, AiDifficulty::Normal);
        apply_ai_difficulty(&mut sim.world, &ai);

        // Simulate 4 minutes (4800 ticks at 20 Hz)
        step_with_ai(&mut sim, &mut ai, 4800);

        // 1. AI expanded its building infrastructure (multiple structures placed)
        let ai_buildings: Vec<BuildingKind> = sim
            .world
            .buildings
            .iter()
            .filter(|&(e, _)| sim.world.owners.get(e).map(|o| o.0) == Some(AI_PLAYER))
            .map(|(_, b)| b.kind)
            .collect();
        assert!(
            ai_buildings.contains(&BuildingKind::Barracks),
            "AI should build a Barracks (built: {ai_buildings:?})"
        );
        assert!(
            ai_buildings.contains(&BuildingKind::Factory),
            "AI should build a Factory (built: {ai_buildings:?})"
        );
        assert!(
            ai_buildings.len() >= 3,
            "AI should steadily expand infrastructure over 4 minutes (built: {ai_buildings:?})"
        );

        // 2. Scouts actually explored new ground beyond the starting area
        let explored_count = ai
            .explore_points
            .iter()
            .filter(|(p, _)| sim.world.fog.is_explored(AI_PLAYER, &sim.world.map, *p))
            .count();
        assert!(
            explored_count >= 8,
            "AI scouts should explore the map (explored {explored_count} grid points)"
        );
    }

    #[test]
    fn ai_exports_units_to_earn_credits_before_helicopter_pickup() {
        let mut sim = flat_sim(40, 40);
        let zone = ExportZone::new(Position { x: 0.0, z: 0.0 }, 3.0, 7.5);
        sim.world.export_zones.push(zone);
        sim.world.credits.insert(1, 0); // start broke to verify export income!

        // Spawn AI Barracks (completed) + 4 units so bankruptcy safeguard / export triggers
        let barracks = sim
            .world
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 30, z: 20 }, 1)
            .unwrap();
        sim.world.construction.remove(barracks);
        for i in 0..4 {
            sim.world.spawn_unit(
                UnitKind::LightTank,
                Position { x: 11.5, z: -2.5 + i as f32 * 1.5 },
                1,
            );
        }

        let mut ai = AiController::new(1, AiDifficulty::Normal);
        apply_ai_difficulty(&mut sim.world, &ai);

        // Simulate slightly over 1 full 60s cargo helicopter cycle (65s = 1300 ticks)
        step_with_ai(&mut sim, &mut ai, 1300);

        assert!(
            sim.world.credits(1) > 0,
            "AI should drive an export unit into the Export Zone and earn credits from the cargo helicopter"
        );
    }

    #[test]
    fn ai_launches_wave_once_target_discovered_and_force_ready() {
        let mut sim = flat_sim(50, 50);
        // Player base in NW
        sim.world
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 8, z: 8 }, 0)
            .unwrap();
        // AI staging force in SE (7 Medium Tanks -> well above threshold) + 1 Scout already spotting player
        for i in 0..7 {
            sim.world.spawn_unit(
                UnitKind::MediumTank,
                Position { x: 14.5 + (i % 4) as f32 * 1.5, z: 14.5 + (i / 4) as f32 * 1.5 },
                1,
            );
        }
        sim.world
            .spawn_unit(UnitKind::Scout, Position { x: -12.0, z: -12.0 }, 1);

        let mut ai = AiController::new(1, AiDifficulty::Normal);
        apply_ai_difficulty(&mut sim.world, &ai);

        // Before 60s -> should NOT rush immediately
        step_with_ai(&mut sim, &mut ai, 400); // 20s
        assert!(
            ai.active_wave.is_none(),
            "AI should not rush before the measured opening window"
        );

        // Past 60s -> with player spotted and staging force ready, AI launches a coordinated wave
        step_with_ai(&mut sim, &mut ai, 1000); // +50s -> 70s total
        assert!(
            ai.waves_launched >= 1,
            "AI should launch an attack wave once target is spotted and army threshold is met"
        );
    }

    #[test]
    fn ai_defends_base_reloads_rocket_launcher_at_depot_and_anchors_artillery() {
        let mut sim = flat_sim(40, 40);
        // Completed Depot near AI base
        let depot = sim
            .world
            .spawn_building(BuildingKind::Depot, TileCoord { x: 28, z: 20 }, 1)
            .unwrap();
        sim.world.construction.remove(depot);

        // Empty RocketLauncher outside Depot resupply range (dist ~6.3 from (9, 1)) + MediumTank + Artillery defending base
        let rl = sim
            .world
            .spawn_unit(UnitKind::RocketLauncher, Position { x: 4.5, z: -3.5 }, 1);
        sim.world.weapons.get_mut(rl).unwrap().ammo = Some(0);
        let art = sim
            .world
            .spawn_unit(UnitKind::Artillery, Position { x: 8.5, z: 2.5 }, 1);
        sim.world
            .spawn_unit(UnitKind::MediumTank, Position { x: 5.5, z: 2.5 }, 1);

        // Player intruder close to AI base (within vision and artillery range)
        let intruder = sim
            .world
            .spawn_unit(UnitKind::HeavyTank, Position { x: 0.5, z: 2.5 }, 0);

        let mut ai = AiController::new(1, AiDifficulty::Normal);
        apply_ai_difficulty(&mut sim.world, &ai);

        step_with_ai(&mut sim, &mut ai, 260); // 13s

        // 1. Empty RocketLauncher should have driven back to the Depot and refilled rockets
        assert!(sim.world.entities.is_alive(rl), "RocketLauncher should survive to reload");
        let rl_ammo = sim.world.weapons.get(rl).and_then(|w| w.ammo).unwrap_or(0);
        assert!(
            rl_ammo > 0,
            "empty AI RocketLauncher should return to Depot to resupply (ammo = {rl_ammo})"
        );

        // 2. Defending tank & artillery should engage the intruder and damage it
        let intruder_damaged = !sim.world.entities.is_alive(intruder)
            || sim.world.healths.get(intruder).unwrap().current
                < UnitKind::HeavyTank.def().max_hp;
        assert!(
            intruder_damaged,
            "AI base defenders should actively engage visible intruders"
        );
        // Artillery should have deployed anchors to fire at the intruder (or started anchoring)
        let art_phase = sim.world.anchors.get(art).unwrap().phase;
        assert!(
            art_phase != AnchorPhase::Mobile || !sim.world.entities.is_alive(intruder),
            "AI Artillery should anchor to engage enemies in range (phase = {art_phase:?})"
        );
    }
}
