use crate::config::{LOCAL_PLAYER, TICK_DURATION, TICK_RATE, TILE_SIZE};
use crate::sim::components::Position;
use crate::sim::defs::UnitKind;
use crate::sim::ecs::Entity;
use crate::sim::map::{Map, TileCoord};
use crate::sim::systems::construction::{MAX_BUILD_FOOTPRINT_HEIGHT_SPAN, MAX_BUILD_TILE_SLOPE};
use crate::sim::World;

/// Default center for the shared Export Zone on the bundled 60x60 map (flat central plain,
/// roughly equidistant between both teams and outside starting footprints).
pub const DEFAULT_EXPORT_CENTER: Position = Position { x: 0.0, z: 7.0 };
/// Inner Export Zone radius (world units) where either team can export units.
pub const DEFAULT_EXPORT_RADIUS: f32 = 3.0;
/// Outer Armistice Zone radius (world units) encompassing the Export Zone where no shooting is allowed.
pub const DEFAULT_ARMISTICE_RADIUS: f32 = 7.5;

/// Dynamic export price swing around each unit's base `export_value` (±20%, e.g. 200 -> 160..=240).
pub const EXPORT_PRICE_SPREAD: f32 = 0.20;
pub const EXPORT_MIN_MULT: f32 = 1.0 - EXPORT_PRICE_SPREAD;
pub const EXPORT_MAX_MULT: f32 = 1.0 + EXPORT_PRICE_SPREAD;
/// Per-unit supply-pressure drop applied to a unit's multiplier on the cycle after it is exported.
const EXPORT_SUPPLY_DROP: f32 = 0.08;

/// Cadence between cargo helicopter collections: 1 minute (60s = 1200 ticks at 20 Hz).
pub const HELICOPTER_INTERVAL_SECS: f32 = 60.0;
pub const HELICOPTER_INTERVAL_TICKS: u32 = (HELICOPTER_INTERVAL_SECS * TICK_RATE) as u32;
/// Inbound flight duration from outside the west map border to the Export Zone (5s).
pub const HELICOPTER_APPROACH_TICKS: u32 = (5.0 * TICK_RATE) as u32;
/// Hover duration over the Export Zone before collecting units (1s).
pub const HELICOPTER_PRE_PICKUP_HOVER_TICKS: u32 = (1.0 * TICK_RATE) as u32;
/// Hover duration over the Export Zone after collecting units before liftoff (1s).
pub const HELICOPTER_POST_PICKUP_HOVER_TICKS: u32 = (1.0 * TICK_RATE) as u32;
/// Outbound flight duration from the Export Zone past the east map border (5s).
pub const HELICOPTER_DEPART_TICKS: u32 = (5.0 * TICK_RATE) as u32;
/// Ticks before the 1-minute pickup mark when the cargo helicopter enters from outside the map.
pub const HELICOPTER_LAUNCH_LEAD_TICKS: u32 =
    HELICOPTER_APPROACH_TICKS + HELICOPTER_PRE_PICKUP_HOVER_TICKS;
/// Off-map spawn/despawn margin beyond the map edges (world units).
const HELICOPTER_EDGE_MARGIN: f32 = 10.0;
/// Hover altitude above ground at the Export Zone.
const HELICOPTER_HOVER_CLEARANCE: f32 = 3.2;
/// Cruise altitude clearance above the map's highest elevation.
const HELICOPTER_CRUISE_CLEARANCE: f32 = 9.0;
/// Main rotor spin speed (radians per second).
const HELICOPTER_ROTOR_SPEED: f32 = 18.0;
/// Duration of the golden Export Zone flash right after units are collected (1.2s).
pub const PICKUP_FLASH_TICKS: u32 = (1.2 * TICK_RATE) as u32;
/// Duration to display the local player's recent `+$XXX` export payout in the HUD (3.5s).
pub const PAYOUT_DISPLAY_TICKS: u32 = (3.5 * TICK_RATE) as u32;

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

/// Flight phase of an active neutral cargo helicopter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelicopterPhase {
    Inbound { elapsed_ticks: u32 },
    Hovering { elapsed_ticks: u32, collected: bool },
    Outbound { elapsed_ticks: u32 },
}

/// Live physical/visual state of a cargo helicopter currently traversing the map.
#[derive(Clone, Copy, Debug)]
pub struct ActiveHelicopter {
    pub phase: HelicopterPhase,
    pub start_x: f32,
    pub end_x: f32,
    pub target_x: f32,
    pub z: f32,
    pub cruise_y: f32,
    pub hover_y: f32,
    pub pos: Position,
    pub prev_pos: Position,
    pub altitude: f32,
    pub prev_altitude: f32,
    pub pitch_deg: f32,
    pub prev_pitch_deg: f32,
    pub rotor_angle: f32,
    pub prev_rotor_angle: f32,
}

impl ActiveHelicopter {
    fn spawn(map: &Map, zone: ExportZone) -> Self {
        let start_x = map.min_x() - HELICOPTER_EDGE_MARGIN;
        let end_x = map.max_x() + HELICOPTER_EDGE_MARGIN;
        let ground_y = map.height_at(zone.center.x, zone.center.z);
        let cruise_y = map.max_height().max(ground_y) + HELICOPTER_CRUISE_CLEARANCE;
        let hover_y = ground_y + HELICOPTER_HOVER_CLEARANCE;
        let pos = Position { x: start_x, z: zone.center.z };
        Self {
            phase: HelicopterPhase::Inbound { elapsed_ticks: 0 },
            start_x,
            end_x,
            target_x: zone.center.x,
            z: zone.center.z,
            cruise_y,
            hover_y,
            pos,
            prev_pos: pos,
            altitude: cruise_y,
            prev_altitude: cruise_y,
            pitch_deg: -10.0,
            prev_pitch_deg: -10.0,
            rotor_angle: 0.0,
            prev_rotor_angle: 0.0,
        }
    }

    /// Rear cargo ramp open fraction in `[0, 1]` while hovering over the Export Zone.
    pub fn ramp_open(&self) -> f32 {
        match self.phase {
            HelicopterPhase::Hovering { elapsed_ticks, .. } => {
                let total = HELICOPTER_PRE_PICKUP_HOVER_TICKS + HELICOPTER_POST_PICKUP_HOVER_TICKS;
                let open_in = (elapsed_ticks as f32 / 8.0).clamp(0.0, 1.0);
                let close_out = (total.saturating_sub(elapsed_ticks) as f32 / 8.0).clamp(0.0, 1.0);
                open_in.min(close_out)
            }
            HelicopterPhase::Inbound { .. } | HelicopterPhase::Outbound { .. } => 0.0,
        }
    }
}

/// World-level schedule and state for the periodic cargo helicopter that collects exported units.
#[derive(Clone, Copy, Debug)]
pub struct CargoHelicopterState {
    /// Ticks remaining until the next pickup at the Export Zone (counts down from 1200 = 60s).
    pub ticks_until_pickup: u32,
    /// Currently flying cargo helicopter, if one is inbound, hovering, or outbound.
    pub active: Option<ActiveHelicopter>,
    /// Remaining ticks for the golden Export Zone collection flash effect.
    pub pickup_flash_ticks: u32,
    /// Recent local-player payout `(credits, remaining_ticks)` for HUD delta feedback.
    pub last_local_payout: Option<(u32, u32)>,
}

impl CargoHelicopterState {
    pub fn new() -> Self {
        Self {
            ticks_until_pickup: HELICOPTER_INTERVAL_TICKS,
            active: None,
            pickup_flash_ticks: 0,
            last_local_payout: None,
        }
    }

    /// Seconds remaining until the next collection pickup.
    pub fn secs_until_pickup(&self) -> f32 {
        self.ticks_until_pickup as f32 * TICK_DURATION
    }
}

fn smoothstep(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Snapshots the active cargo helicopter's previous-tick transform for smooth frame interpolation.
pub fn snapshot_helicopter(w: &mut World) {
    if let Some(heli) = &mut w.cargo_helicopter.active {
        heli.prev_pos = heli.pos;
        heli.prev_altitude = heli.altitude;
        heli.prev_pitch_deg = heli.pitch_deg;
        heli.prev_rotor_angle = heli.rotor_angle;
    }
}

/// Advances the 1-minute cargo helicopter schedule, updates its flight trajectory, and collects
/// all alive units inside the Export Zone's yellow ring when the helicopter reaches pickup.
pub fn update_helicopter(w: &mut World) {
    if w.cargo_helicopter.pickup_flash_ticks > 0 {
        w.cargo_helicopter.pickup_flash_ticks -= 1;
    }
    if let Some((amount, rem)) = w.cargo_helicopter.last_local_payout {
        if rem <= 1 {
            w.cargo_helicopter.last_local_payout = None;
        } else {
            w.cargo_helicopter.last_local_payout = Some((amount, rem - 1));
        }
    }

    let Some(zone) = w.export_zones.first().copied() else {
        return;
    };

    w.cargo_helicopter.ticks_until_pickup =
        w.cargo_helicopter.ticks_until_pickup.saturating_sub(1);

    // Launch a new cargo helicopter from outside the map so it arrives right on the 1-minute mark.
    if w.cargo_helicopter.active.is_none()
        && w.cargo_helicopter.ticks_until_pickup <= HELICOPTER_LAUNCH_LEAD_TICKS
    {
        w.cargo_helicopter.active = Some(ActiveHelicopter::spawn(&w.map, zone));
        return;
    }

    let mut trigger_pickup = false;
    let mut despawn_heli = false;

    if let Some(heli) = &mut w.cargo_helicopter.active {
        heli.rotor_angle += HELICOPTER_ROTOR_SPEED * TICK_DURATION;

        match heli.phase {
            HelicopterPhase::Inbound { elapsed_ticks } => {
                let next = elapsed_ticks + 1;
                let t = (next as f32 / HELICOPTER_APPROACH_TICKS as f32).clamp(0.0, 1.0);
                let ease_x = 1.0 - (1.0 - t).powi(3);
                heli.pos = Position {
                    x: heli.start_x + (heli.target_x - heli.start_x) * ease_x,
                    z: heli.z,
                };
                let desc = smoothstep((t - 0.30) / 0.70);
                heli.altitude = heli.cruise_y + (heli.hover_y - heli.cruise_y) * desc;
                heli.pitch_deg = if t < 0.55 {
                    -10.0
                } else {
                    let u = (t - 0.55) / 0.45;
                    let cruise = -10.0 * (1.0 - smoothstep(u));
                    let flare = (u * std::f32::consts::PI).sin() * 11.0;
                    cruise + flare
                };

                if next >= HELICOPTER_APPROACH_TICKS {
                    heli.pos = Position { x: heli.target_x, z: heli.z };
                    heli.altitude = heli.hover_y;
                    heli.pitch_deg = 0.0;
                    heli.phase = HelicopterPhase::Hovering { elapsed_ticks: 0, collected: false };
                } else {
                    heli.phase = HelicopterPhase::Inbound { elapsed_ticks: next };
                }
            }
            HelicopterPhase::Hovering { elapsed_ticks, mut collected } => {
                let next = elapsed_ticks + 1;
                heli.pos = Position { x: heli.target_x, z: heli.z };
                heli.altitude = heli.hover_y + (next as f32 * 0.25).sin() * 0.08;
                heli.pitch_deg = 0.0;

                if !collected && next >= HELICOPTER_PRE_PICKUP_HOVER_TICKS {
                    collected = true;
                    trigger_pickup = true;
                }

                let total_hover =
                    HELICOPTER_PRE_PICKUP_HOVER_TICKS + HELICOPTER_POST_PICKUP_HOVER_TICKS;
                if next >= total_hover {
                    heli.phase = HelicopterPhase::Outbound { elapsed_ticks: 0 };
                } else {
                    heli.phase = HelicopterPhase::Hovering { elapsed_ticks: next, collected };
                }
            }
            HelicopterPhase::Outbound { elapsed_ticks } => {
                let next = elapsed_ticks + 1;
                let t = (next as f32 / HELICOPTER_DEPART_TICKS as f32).clamp(0.0, 1.0);
                let ease_x = t.powi(3);
                heli.pos = Position {
                    x: heli.target_x + (heli.end_x - heli.target_x) * ease_x,
                    z: heli.z,
                };
                let climb = smoothstep(t / 0.65);
                heli.altitude = heli.hover_y + (heli.cruise_y - heli.hover_y) * climb;
                heli.pitch_deg = -11.0 * smoothstep(t / 0.35);

                if next >= HELICOPTER_DEPART_TICKS {
                    despawn_heli = true;
                } else {
                    heli.phase = HelicopterPhase::Outbound { elapsed_ticks: next };
                }
            }
        }
    }

    if trigger_pickup {
        collect_export_zone_units(w, zone);
        w.cargo_helicopter.ticks_until_pickup = HELICOPTER_INTERVAL_TICKS;
    }

    if despawn_heli {
        w.cargo_helicopter.active = None;
    }
}

/// Single unit's current dynamic export contract quote for UI display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportContractQuote {
    pub kind: UnitKind,
    pub price: u32,
    pub base_price: u32,
    /// Percentage delta relative to `base_price` (e.g. `+18` or `-14`).
    pub delta_pct: i32,
}

/// Dynamic export market fluctuating every cargo helicopter cycle around each unit's base
/// `export_value` (±20%, e.g. Light Tank avg 200 -> 160..=240), reacting to exported supply.
#[derive(Clone, Copy, Debug)]
pub struct ExportMarket {
    multipliers: [f32; UnitKind::ALL.len()],
    cycle: u64,
    seed: u64,
}

impl ExportMarket {
    pub fn new(seed: u64) -> Self {
        let mut market = Self {
            multipliers: [1.0; UnitKind::ALL.len()],
            cycle: 0,
            seed,
        };
        market.roll_initial();
        market
    }

    pub fn min_price(kind: UnitKind) -> u32 {
        (kind.def().export_value as f32 * EXPORT_MIN_MULT).round() as u32
    }

    pub fn max_price(kind: UnitKind) -> u32 {
        (kind.def().export_value as f32 * EXPORT_MAX_MULT).round() as u32
    }

    fn slot_index(kind: UnitKind) -> usize {
        UnitKind::ALL
            .iter()
            .position(|&k| k == kind)
            .expect("UnitKind::ALL must contain every UnitKind")
    }

    /// Current dynamic export price for `kind`, strictly bounded within `[min_price, max_price]`.
    pub fn price_for(&self, kind: UnitKind) -> u32 {
        let base = kind.def().export_value as f32;
        let mult = self.multipliers[Self::slot_index(kind)].clamp(EXPORT_MIN_MULT, EXPORT_MAX_MULT);
        (base * mult)
            .round()
            .clamp(Self::min_price(kind) as f32, Self::max_price(kind) as f32) as u32
    }

    /// Current contract quotes for all unit types, sorted from highest demand (`+delta_pct`) first.
    pub fn quotes_by_demand(&self) -> Vec<ExportContractQuote> {
        let mut quotes: Vec<ExportContractQuote> = UnitKind::ALL
            .iter()
            .map(|&kind| {
                let base_price = kind.def().export_value;
                let price = self.price_for(kind);
                let delta_pct =
                    (((price as f32 - base_price as f32) / base_price.max(1) as f32) * 100.0)
                        .round() as i32;
                ExportContractQuote { kind, price, base_price, delta_pct }
            })
            .collect();
        quotes.sort_by(|a, b| {
            b.delta_pct
                .cmp(&a.delta_pct)
                .then_with(|| b.price.cmp(&a.price))
                .then_with(|| a.kind.cmp(&b.kind))
        });
        quotes
    }

    fn roll_initial(&mut self) {
        for (idx, mult) in self.multipliers.iter_mut().enumerate() {
            let u = unit_noise(self.seed, 0, idx as u64); // [-1, 1]
            *mult = (1.0 + u * EXPORT_PRICE_SPREAD).clamp(EXPORT_MIN_MULT, EXPORT_MAX_MULT);
        }
        self.ensure_desired_highlight(&[]);
    }

    /// Advances the market to the next cargo cycle after a helicopter pickup:
    /// mean-reverts previous prices, applies supply pressure to units just exported,
    /// adds fresh demand swings, and guarantees at least one high-demand desired unit.
    pub fn advance_cycle(&mut self, exported_counts: &[(UnitKind, u32)]) {
        self.cycle = self.cycle.wrapping_add(1);
        for (idx, &kind) in UnitKind::ALL.iter().enumerate() {
            let exported = exported_counts
                .iter()
                .find_map(|&(k, c)| (k == kind).then_some(c))
                .unwrap_or(0);
            let cur = self.multipliers[idx];
            // Partial mean-reversion toward 1.0, minus supply saturation, plus deterministic swing
            let reverted = 1.0 + (cur - 1.0) * 0.35;
            let supply_drop = exported as f32 * EXPORT_SUPPLY_DROP;
            let swing = unit_noise(self.seed, self.cycle, idx as u64) * 0.16;
            self.multipliers[idx] =
                (reverted - supply_drop + swing).clamp(EXPORT_MIN_MULT, EXPORT_MAX_MULT);
        }
        self.ensure_desired_highlight(exported_counts);
    }

    fn ensure_desired_highlight(&mut self, exported_counts: &[(UnitKind, u32)]) {
        if self.multipliers.iter().any(|&m| m >= 1.12) {
            return;
        }
        // Pick a deterministic unit not just flooded this cycle and boost it into high demand (+12%..+20%)
        let n = UnitKind::ALL.len();
        let start = (splitmix64(self.seed ^ self.cycle.wrapping_mul(0x517C_C1B7_2722_0A95)) as usize) % n;
        let pick = (0..n)
            .map(|o| (start + o) % n)
            .find(|&i| {
                let k = UnitKind::ALL[i];
                !exported_counts.iter().any(|&(ek, c)| ek == k && c > 0)
            })
            .unwrap_or(start);
        let boost = 1.12 + (unit_noise(self.seed ^ 0x9E37, self.cycle, pick as u64) * 0.5 + 0.5) * 0.08;
        self.multipliers[pick] = boost.clamp(EXPORT_MIN_MULT, EXPORT_MAX_MULT);
    }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Deterministic pseudo-random float in `[-1.0, 1.0]`.
fn unit_noise(seed: u64, cycle: u64, slot: u64) -> f32 {
    let h = splitmix64(
        seed ^ cycle.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ slot.wrapping_mul(0xBF58_476D_1CE4_E5B9),
    );
    let u01 = ((h >> 40) as f32) / ((1u32 << 24) as f32); // [0, 1)
    u01 * 2.0 - 1.0
}

/// Collects every alive mobile unit standing inside the yellow Export Zone ring,
/// crediting each unit's current dynamic market price to its owning player, despawning it,
/// and then advancing the dynamic export market for the next cargo cycle.
fn collect_export_zone_units(w: &mut World, zone: ExportZone) {
    let mut to_collect: Vec<(Entity, u8, UnitKind, u32)> = Vec::new();
    for (e, &kind) in w.kinds.iter() {
        if !w.entities.is_alive(e) || w.healths.get(e).is_some_and(|h| h.current <= 0) {
            continue;
        }
        let Some(&pos) = w.positions.get(e) else {
            continue;
        };
        if !zone.contains_export(pos) {
            continue;
        }
        let Some(owner) = w.owners.get(e).map(|o| o.0) else {
            continue;
        };
        let price = w.export_market.price_for(kind);
        to_collect.push((e, owner, kind, price));
    }

    let mut exported_counts: Vec<(UnitKind, u32)> = Vec::new();
    let mut local_payout = 0u32;
    let collected_count = to_collect.len();
    for (e, owner, kind, value) in to_collect {
        w.add_credits(owner, value);
        if owner == LOCAL_PLAYER {
            local_payout += value;
        }
        if let Some(entry) = exported_counts.iter_mut().find(|(k, _)| *k == kind) {
            entry.1 += 1;
        } else {
            exported_counts.push((kind, 1));
        }
        w.despawn(e);
    }

    if collected_count > 0 {
        w.cargo_helicopter.pickup_flash_ticks = PICKUP_FLASH_TICKS;
    }
    if local_payout > 0 {
        w.cargo_helicopter.last_local_payout = Some((local_payout, PAYOUT_DISPLAY_TICKS));
    }

    w.export_market.advance_cycle(&exported_counts);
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
            .export_zones
            .first()
            .copied()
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
        let zone = sim.world.export_zones[0];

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

    #[test]
    fn cargo_helicopter_flies_in_every_minute_collects_yellow_ring_units_and_credits_owners() {
        let mut sim = Sim {
            world: World::new(),
            tick_count: 0,
            pending_commands: Vec::new(),
        };
        let zone = sim.world.export_zones[0];

        // Team 0 units inside yellow Export Zone ring
        let p0_scout = sim.world.spawn_unit(
            UnitKind::Scout,
            Position { x: zone.center.x - 1.2, z: zone.center.z },
            0,
        );
        let p0_tank = sim.world.spawn_unit(
            UnitKind::LightTank,
            Position { x: zone.center.x + 0.8, z: zone.center.z - 0.8 },
            0,
        );
        // Team 1 unit also inside the shared yellow Export Zone ring
        let p1_heavy = sim.world.spawn_unit(
            UnitKind::HeavyTank,
            Position { x: zone.center.x + 1.2, z: zone.center.z + 1.0 },
            1,
        );
        // Unit inside the outer cyan Armistice Zone, OUTSIDE the yellow Export Zone ring -> must NOT be collected
        let armistice_only = sim.world.spawn_unit(
            UnitKind::Transporter,
            Position { x: zone.center.x - 5.0, z: zone.center.z },
            0,
        );
        // Unit completely outside both zones -> must NOT be collected
        let far_unit = sim.world.spawn_unit(
            UnitKind::Artillery,
            Position { x: zone.center.x - 12.0, z: zone.center.z },
            1,
        );

        assert!(sim.world.is_entity_in_export_zone(p0_scout));
        assert!(sim.world.is_entity_in_export_zone(p0_tank));
        assert!(sim.world.is_entity_in_export_zone(p1_heavy));
        assert!(!sim.world.is_entity_in_export_zone(armistice_only));
        assert!(sim.world.is_entity_in_armistice_zone(armistice_only));

        // 1. Just before launch lead time: no helicopter active yet
        let launch_tick = HELICOPTER_INTERVAL_TICKS - HELICOPTER_LAUNCH_LEAD_TICKS;
        for _ in 0..(launch_tick - 1) {
            sim.tick();
        }
        assert!(sim.world.cargo_helicopter.active.is_none());
        assert_eq!(sim.world.credits(0), 0);
        assert_eq!(sim.world.credits(1), 0);

        // 2. On launch tick: helicopter spawns outside the western map border
        sim.tick();
        let spawned = sim
            .world
            .cargo_helicopter
            .active
            .expect("helicopter should spawn before 1-minute pickup");
        assert!(
            spawned.pos.x < sim.world.map.min_x(),
            "helicopter must start outside the map (x={}, min_x={})",
            spawned.pos.x,
            sim.world.map.min_x()
        );
        assert!(matches!(spawned.phase, HelicopterPhase::Inbound { .. }));

        // 3. Advance to 1 tick before the 1-minute mark: hovering above Export Zone, not collected yet
        for _ in launch_tick..(HELICOPTER_INTERVAL_TICKS - 1) {
            sim.tick();
        }
        let hovering = sim.world.cargo_helicopter.active.expect("helicopter hovering");
        assert!(matches!(hovering.phase, HelicopterPhase::Hovering { collected: false, .. }));
        assert!((hovering.pos.x - zone.center.x).abs() < 1e-3);
        assert!(sim.world.entities.is_alive(p0_scout));
        assert!(sim.world.entities.is_alive(p1_heavy));

        // 4. Exact 1-minute mark (tick 1200): collects all units in yellow ring and credits each owner
        let expected_p0 = sim.world.export_market.price_for(UnitKind::Scout)
            + sim.world.export_market.price_for(UnitKind::LightTank);
        let expected_p1 = sim.world.export_market.price_for(UnitKind::HeavyTank);
        sim.tick();
        assert_eq!(sim.tick_count, HELICOPTER_INTERVAL_TICKS as u64);

        assert_eq!(sim.world.credits(0), expected_p0);
        assert_eq!(sim.world.credits(1), expected_p1);

        assert!(!sim.world.entities.is_alive(p0_scout));
        assert!(!sim.world.entities.is_alive(p0_tank));
        assert!(!sim.world.entities.is_alive(p1_heavy));
        assert!(
            sim.world.entities.is_alive(armistice_only),
            "unit outside yellow Export ring (even in Armistice Zone) must not be collected"
        );
        assert!(sim.world.entities.is_alive(far_unit));
        assert!(sim.world.cargo_helicopter.pickup_flash_ticks > 0);
        assert_eq!(
            sim.world.cargo_helicopter.last_local_payout.map(|(amt, _)| amt),
            Some(expected_p0)
        );

        // 5. Helicopter finishes hover, flies past eastern map border, and despawns
        for _ in 0..(HELICOPTER_POST_PICKUP_HOVER_TICKS + HELICOPTER_DEPART_TICKS - 1) {
            sim.tick();
        }
        let departing = sim.world.cargo_helicopter.active.expect("still departing near edge");
        assert!(matches!(departing.phase, HelicopterPhase::Outbound { .. }));
        assert!(departing.pos.x > sim.world.map.max_x());

        sim.tick();
        assert!(
            sim.world.cargo_helicopter.active.is_none(),
            "helicopter should despawn after exiting the map"
        );

        // 6. Second 1-minute cycle (tick 2400): collects a newly arrived unit at the updated cycle's market price
        let second_unit = sim.world.spawn_unit(UnitKind::Artillery, zone.center, 0);
        let expected_second = sim.world.export_market.price_for(UnitKind::Artillery);
        let remaining_to_2min = (HELICOPTER_INTERVAL_TICKS as u64 * 2) - sim.tick_count;
        for _ in 0..remaining_to_2min {
            sim.tick();
        }
        assert!(!sim.world.entities.is_alive(second_unit));
        assert_eq!(sim.world.credits(0), expected_p0 + expected_second);
    }

    #[test]
    fn cargo_helicopter_does_not_clear_fog_of_war() {
        let mut sim = Sim {
            world: World::new(),
            tick_count: 0,
            pending_commands: Vec::new(),
        };
        let zone = sim.world.export_zones[0];
        assert_eq!(
            sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, zone.center),
            FogState::Unexplored
        );

        // Run through a full cargo helicopter arrival, hover, and departure with no player units
        for _ in 0..(HELICOPTER_INTERVAL_TICKS + HELICOPTER_POST_PICKUP_HOVER_TICKS + HELICOPTER_DEPART_TICKS) {
            sim.tick();
        }

        assert_eq!(
            sim.world.fog.state_at(LOCAL_PLAYER, &sim.world.map, zone.center),
            FogState::Unexplored,
            "neutral cargo helicopter must never clear Fog of War"
        );
    }

    #[test]
    fn export_market_fluctuates_within_plus_minus_20_percent_and_reacts_to_supply() {
        // Light Tank average is 200 -> must fluctuate strictly within 160..=240
        assert_eq!(ExportMarket::min_price(UnitKind::LightTank), 160);
        assert_eq!(ExportMarket::max_price(UnitKind::LightTank), 240);

        let mut market = ExportMarket::new(0xD4AC_E001);
        let mut seen_lt_prices = std::collections::BTreeSet::new();

        for cycle in 0..24 {
            let quotes = market.quotes_by_demand();
            assert_eq!(quotes.len(), UnitKind::ALL.len());
            // Quotes are sorted highest demand first
            for pair in quotes.windows(2) {
                assert!(pair[0].delta_pct >= pair[1].delta_pct);
            }
            // Every cycle has at least one desired high-demand unit (+12% or higher)
            assert!(
                quotes[0].delta_pct >= 12,
                "cycle {cycle} should feature at least one desired unit, top was {}%",
                quotes[0].delta_pct
            );
            for q in &quotes {
                let mn = ExportMarket::min_price(q.kind);
                let mx = ExportMarket::max_price(q.kind);
                assert!(
                    q.price >= mn && q.price <= mx,
                    "{:?} price {} outside {mn}..={mx}",
                    q.kind,
                    q.price
                );
                // Every unit stays strictly profitable even at minimum export demand
                assert!(q.price > q.kind.def().cost);
            }
            seen_lt_prices.insert(market.price_for(UnitKind::LightTank));
            market.advance_cycle(&[]);
        }

        assert!(
            seen_lt_prices.len() >= 5,
            "Light Tank export price should vary dynamically across cycles (saw {:?})",
            seen_lt_prices
        );

        // Flooding Light Tanks pushes next-cycle Light Tank price below a quiet market
        let mut quiet = market;
        let mut flooded = market;
        quiet.advance_cycle(&[]);
        flooded.advance_cycle(&[(UnitKind::LightTank, 5)]);
        assert!(
            flooded.price_for(UnitKind::LightTank) < quiet.price_for(UnitKind::LightTank),
            "exporting many Light Tanks should reduce next cycle's Light Tank price ({} vs {})",
            flooded.price_for(UnitKind::LightTank),
            quiet.price_for(UnitKind::LightTank)
        );
    }
}
