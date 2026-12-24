use std::collections::VecDeque;
use std::f32::consts::{PI, TAU};

use crate::config::{TICK_DURATION, TICK_RATE};
use crate::sim::defs::{BuildingKind, UnitKind, WeaponDef};
use crate::sim::ecs::Entity;
use crate::sim::map::TileCoord;

#[derive(Clone, Copy, Debug)]
pub struct Position {
    pub x: f32,
    pub z: f32,
}

#[derive(Clone, Copy)]
pub struct PrevPosition(pub Position);

/// Yaw in radians around +Y in the XZ plane.
/// `0` faces `+Z` (south), `+PI/2` faces `+X` (east), `PI` faces `-Z` (north), `-PI/2` faces `-X` (west).
/// Matches OpenGL / Raylib right-handed rotation around `+Y` with local forward along `+Z`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Facing(pub f32);

impl Facing {
    /// Normalizes an angle in radians into `(-PI, PI]`.
    pub fn wrap(angle: f32) -> f32 {
        let a = (angle + PI).rem_euclid(TAU) - PI;
        if a <= -PI { a + TAU } else { a }
    }

    /// Facing that points in the XZ direction `(dx, dz)`.
    pub fn from_dir(dx: f32, dz: f32) -> Self {
        Self(Self::wrap(dx.atan2(dz)))
    }

    /// Unit XZ forward vector `(dx, dz)` for this facing.
    pub fn dir(self) -> (f32, f32) {
        self.0.sin_cos()
    }

    /// Signed shortest angular delta in `(-PI, PI]` from `self` to `target`.
    pub fn shortest_diff(self, target: Self) -> f32 {
        Self::wrap(target.0 - self.0)
    }

    /// Smoothly interpolates from `self` to `target` along the shortest arc.
    pub fn lerp(self, target: Self, alpha: f32) -> Self {
        Self(Self::wrap(self.0 + self.shortest_diff(target) * alpha))
    }

    /// Rotates toward `target` by at most `max_step` radians.
    /// Returns `(new_facing, angle_turned, remaining_abs_error)`.
    pub fn step_toward(self, target: Self, max_step: f32) -> (Self, f32, f32) {
        let diff = self.shortest_diff(target);
        let abs_diff = diff.abs();
        if abs_diff <= max_step {
            (Self(Self::wrap(target.0)), abs_diff, 0.0)
        } else {
            let next = Self(Self::wrap(self.0 + diff.signum() * max_step));
            (next, max_step, abs_diff - max_step)
        }
    }
}

/// Previous tick's facing, used for smooth render interpolation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrevFacing(pub Facing);

/// Maximum turning rate in radians per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TurnSpeed(pub f32);

/// How long (in seconds) a unit remains in retaliatory auto-fire mode after taking damage
/// before returning to normal command-only attack behavior.
pub const RETALIATE_DURATION_SECS: f32 = 10.0;

/// Seconds required near a friendly completed Depot to refill one round of finite ammunition.
pub const RESUPPLY_INTERVAL_SECS: f32 = 0.5;

/// Mounted weapon state on an armed unit.
#[derive(Clone, Copy, Debug)]
pub struct Weapon {
    pub def: WeaponDef,
    /// Ticks remaining before this weapon may fire again (`0` = ready).
    pub cooldown_ticks: u32,
    /// True while this unit is actively aiming at a target (prevents idle formations from overriding facing).
    pub engaged: bool,
    /// Ticks remaining in retaliatory auto-fire mode (triggered by taking damage; `0` = command-only).
    pub retaliate_ticks: u32,
    /// Remaining ammunition for finite-ammo weapons (`None` = unlimited).
    pub ammo: Option<u32>,
    /// Monotonic counter of shots fired (drives deterministic spread and launcher tube cycling).
    pub shots_fired: u32,
    /// Ticks accumulated toward refilling the next round near a friendly completed Depot.
    pub resupply_ticks: u32,
    /// True while actively refilling near a friendly completed Depot.
    pub resupplying: bool,
    /// True when this unit automatically fires at visible approaching enemies without explicit orders.
    pub auto_attack: bool,
    /// Yaw angle (radians, matching `Facing`) of the last shot fired, for rendering agile units.
    pub aim_yaw: Option<f32>,
}

impl Weapon {
    pub fn new(def: WeaponDef) -> Self {
        Self::new_with_auto_attack(def, true)
    }

    pub fn new_with_auto_attack(def: WeaponDef, auto_attack: bool) -> Self {
        Self {
            def,
            cooldown_ticks: 0,
            engaged: false,
            retaliate_ticks: 0,
            ammo: def.max_ammo,
            shots_fired: 0,
            resupply_ticks: 0,
            resupplying: false,
            auto_attack,
            aim_yaw: None,
        }
    }

    /// Cooldown duration in whole simulation ticks (exact, drift-free).
    pub fn reload_ticks(&self) -> u32 {
        (self.def.cooldown * TICK_RATE).round().max(1.0) as u32
    }

    /// Duration of retaliatory auto-fire mode in whole simulation ticks.
    pub fn retaliation_ticks() -> u32 {
        (RETALIATE_DURATION_SECS * TICK_RATE).round().max(1.0) as u32
    }

    /// Simulation ticks required near a friendly Depot to refill one round.
    pub fn resupply_interval_ticks() -> u32 {
        (RESUPPLY_INTERVAL_SECS * TICK_RATE).round().max(1.0) as u32
    }

    /// True if this weapon has unlimited ammo or at least one round remaining.
    pub fn has_ammo(&self) -> bool {
        self.ammo.is_none_or(|a| a > 0)
    }

    /// True if this weapon uses finite ammo and is currently completely empty (`0` rounds left).
    pub fn is_empty(&self) -> bool {
        self.ammo == Some(0)
    }

    /// True if this weapon uses finite ammo and is below maximum capacity.
    pub fn needs_ammo(&self) -> bool {
        matches!((self.ammo, self.def.max_ammo), (Some(cur), Some(max)) if cur < max)
    }

    /// Activates or refreshes retaliatory auto-fire mode after taking damage.
    pub fn trigger_retaliation(&mut self) {
        self.retaliate_ticks = Self::retaliation_ticks();
    }
}

/// Deployment phase for units that must anchor to the ground before firing (e.g. Artillery).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorPhase {
    /// Free to move; cannot fire.
    Mobile,
    /// Deploying ground anchors (`ticks_remaining` counts down to 0, then becomes `Anchored`).
    Anchoring { ticks_remaining: u32, total_ticks: u32 },
    /// Anchored to the ground; cannot move, can rotate in place and fire.
    Anchored,
    /// Retracting ground anchors (`ticks_remaining` counts down to 0, then becomes `Mobile`).
    Detaching { ticks_remaining: u32, total_ticks: u32 },
}

/// Anchor / Detach state component on deployable units.
#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    pub phase: AnchorPhase,
    pub deploy_ticks: u32,
}

impl Anchor {
    pub fn new(deploy_secs: f32) -> Self {
        let deploy_ticks = (deploy_secs * TICK_RATE).round().max(1.0) as u32;
        Self { phase: AnchorPhase::Mobile, deploy_ticks }
    }

    /// Progress of ground anchor deployment in `[0.0, 1.0]` (0 = Mobile, 1 = Anchored).
    pub fn deploy_progress(&self) -> f32 {
        match self.phase {
            AnchorPhase::Mobile => 0.0,
            AnchorPhase::Anchoring { ticks_remaining, total_ticks } => {
                1.0 - (ticks_remaining as f32 / total_ticks.max(1) as f32)
            }
            AnchorPhase::Anchored => 1.0,
            AnchorPhase::Detaching { ticks_remaining, total_ticks } => {
                ticks_remaining as f32 / total_ticks.max(1) as f32
            }
        }
    }
}

/// Explicit attack order issued by the player (Attack command or right-clicking an enemy).
#[derive(Clone, Copy, Debug)]
pub enum AttackTarget {
    /// Chase and attack a specific unit (enemy or friendly) until it is destroyed.
    Unit(Entity),
    /// Drive until within weapon range and line of sight, then stop and fire at this ground position.
    Ground(Position),
}

/// Soldier currently manning a Scout's roof-mounted .50-cal machine gun.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MountedGunner {
    pub hp: i32,
    pub max_hp: i32,
    pub auto_attack: bool,
}

/// Soldier carried inside a Transporter's armored troop bay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransportedSoldier {
    pub hp: i32,
    pub max_hp: i32,
    pub auto_attack: bool,
}

/// Boarded infantry carried by a `UnitKind::Transporter` (up to `TRANSPORTER_CAPACITY`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransportCargo {
    pub passengers: Vec<TransportedSoldier>,
}

/// Active order for a Soldier to walk over and board an allied unmounted Scout or non-full Transporter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MountTarget(pub Entity);

#[derive(Clone, Copy)]
pub struct MoveTarget(pub Position);

#[derive(Clone, Copy)]
pub struct Speed(pub f32); // world units per second

#[derive(Clone, Copy)]
pub struct Owner(pub u8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Health {
    pub current: i32,
    pub max: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Radius(pub f32);

/// The route to a unit's MoveTarget. Derived data: delete it and routing rebuilds it.
#[derive(Clone)]
pub struct Path {
    pub waypoints: Vec<Position>,
    pub next: usize, // index of the waypoint being walked to
}

/// Queued destinations (Shift-click waypoints) waiting after the current MoveTarget.
#[derive(Clone, Default)]
pub struct MoveQueue(pub VecDeque<Position>);

/// Footprint and kind metadata attached to placed structure entities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Building {
    pub kind: BuildingKind,
    pub origin: TileCoord,
    pub width: u32,
    pub depth: u32,
    pub machine_gun: bool,
}

impl Building {
    pub fn has_upgrade(&self, upgrade: crate::sim::defs::BuildingUpgrade) -> bool {
        match upgrade {
            crate::sim::defs::BuildingUpgrade::MachineGun => self.machine_gun,
        }
    }

    pub fn apply_upgrade(&mut self, upgrade: crate::sim::defs::BuildingUpgrade) {
        match upgrade {
            crate::sim::defs::BuildingUpgrade::MachineGun => self.machine_gun = true,
        }
    }
}

/// Active construction progress on an unfinished building. Removed once complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Construction {
    pub elapsed_ticks: u32,
    pub total_ticks: u32,
    pub start_hp: i32,
}

impl Construction {
    #[allow(dead_code)]
    pub fn new(build_secs: f32, max_hp: i32) -> Self {
        Self::new_scaled(build_secs, max_hp, 1.0)
    }

    /// Creates construction state with build duration scaled by `speed_mult` (`> 1.0` = faster).
    pub fn new_scaled(build_secs: f32, max_hp: i32, speed_mult: f32) -> Self {
        let effective_secs = build_secs / speed_mult.max(0.1);
        let total_ticks = (effective_secs * TICK_RATE).round().max(1.0) as u32;
        let start_hp = (max_hp / 10).max(1).min(max_hp.max(1));
        Self { elapsed_ticks: 0, total_ticks, start_hp }
    }

    /// Completion fraction in `[0.0, 1.0]`.
    pub fn progress(&self) -> f32 {
        (self.elapsed_ticks as f32 / self.total_ticks.max(1) as f32).clamp(0.0, 1.0)
    }

    /// Remaining construction time in seconds.
    pub fn remaining_secs(&self) -> f32 {
        self.total_ticks.saturating_sub(self.elapsed_ticks) as f32 * TICK_DURATION
    }

    /// Exact cumulative construction HP at a given elapsed tick count.
    pub fn hp_at_tick(&self, max_hp: i32, ticks: u32) -> i32 {
        let clamped = ticks.min(self.total_ticks) as i64;
        let span = (max_hp - self.start_hp).max(0) as i64;
        self.start_hp + ((span * clamped) / self.total_ticks.max(1) as i64) as i32
    }

    pub fn is_complete(&self) -> bool {
        self.elapsed_ticks >= self.total_ticks
    }
}

/// Active upgrade being installed on a completed building. Removed once complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveUpgrade {
    pub upgrade: crate::sim::defs::BuildingUpgrade,
    pub elapsed_ticks: u32,
    pub total_ticks: u32,
}

impl ActiveUpgrade {
    #[allow(dead_code)]
    pub fn new(upgrade: crate::sim::defs::BuildingUpgrade) -> Self {
        Self::new_scaled(upgrade, 1.0)
    }

    /// Creates upgrade state with install duration scaled by `speed_mult` (`> 1.0` = faster).
    pub fn new_scaled(upgrade: crate::sim::defs::BuildingUpgrade, speed_mult: f32) -> Self {
        let effective_secs = upgrade.def().build_time / speed_mult.max(0.1);
        let total_ticks = (effective_secs * TICK_RATE).round().max(1.0) as u32;
        Self { upgrade, elapsed_ticks: 0, total_ticks }
    }

    pub fn progress(&self) -> f32 {
        (self.elapsed_ticks as f32 / self.total_ticks.max(1) as f32).clamp(0.0, 1.0)
    }

    pub fn remaining_secs(&self) -> f32 {
        self.total_ticks.saturating_sub(self.elapsed_ticks) as f32 * TICK_DURATION
    }

    pub fn is_complete(&self) -> bool {
        self.elapsed_ticks >= self.total_ticks
    }
}

/// Collection / rally point where newly produced units from a Barracks or Factory traverse.
#[derive(Clone, Copy, Debug)]
pub struct RallyPoint(pub Position);

/// Maximum queued production orders per Barracks or Factory.
pub const MAX_PRODUCTION_QUEUE: usize = 8;

/// Single unit currently being trained/built or waiting in a production building's queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProductionOrder {
    pub kind: UnitKind,
    pub elapsed_ticks: u32,
    pub total_ticks: u32,
}

impl ProductionOrder {
    #[allow(dead_code)]
    pub fn new(kind: UnitKind) -> Self {
        Self::new_scaled(kind, 1.0)
    }

    /// Creates a unit production order with build duration scaled by `speed_mult` (`> 1.0` = faster).
    pub fn new_scaled(kind: UnitKind, speed_mult: f32) -> Self {
        let effective_secs = kind.def().build_time() / speed_mult.max(0.1);
        let total_ticks = (effective_secs * TICK_RATE).round().max(1.0) as u32;
        Self { kind, elapsed_ticks: 0, total_ticks }
    }

    pub fn progress(&self) -> f32 {
        (self.elapsed_ticks as f32 / self.total_ticks.max(1) as f32).clamp(0.0, 1.0)
    }

    pub fn remaining_secs(&self) -> f32 {
        self.total_ticks.saturating_sub(self.elapsed_ticks) as f32 * TICK_DURATION
    }

    pub fn remaining_ticks(&self) -> u32 {
        self.total_ticks.saturating_sub(self.elapsed_ticks)
    }

    pub fn is_complete(&self) -> bool {
        self.elapsed_ticks >= self.total_ticks
    }
}

/// Active unit production queue attached to a completed Barracks or Factory.
#[derive(Clone, Debug, Default)]
pub struct ProductionQueue {
    pub queue: VecDeque<ProductionOrder>,
}

impl ProductionQueue {
    pub fn front(&self) -> Option<&ProductionOrder> {
        self.queue.front()
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn count_of(&self, kind: UnitKind) -> usize {
        self.queue.iter().filter(|o| o.kind == kind).count()
    }

    pub fn total_remaining_ticks(&self) -> u32 {
        self.queue.iter().map(ProductionOrder::remaining_ticks).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    #[test]
    fn facing_from_dir_and_dir_roundtrip_cardinals() {
        for (dx, dz, expected_yaw) in [
            (0.0, 1.0, 0.0),
            (1.0, 0.0, FRAC_PI_2),
            (0.0, -1.0, PI),
            (-1.0, 0.0, -FRAC_PI_2),
        ] {
            let f = Facing::from_dir(dx, dz);
            assert!((f.0 - expected_yaw).abs() < 1e-5, "dir ({dx},{dz}) -> {}", f.0);
            let (fx, fz) = f.dir();
            assert!((fx - dx).abs() < 1e-5 && (fz - dz).abs() < 1e-5);
        }
    }

    #[test]
    fn facing_lerp_and_step_take_shortest_arc_across_pi_seam() {
        let a = Facing(170.0_f32.to_radians());
        let b = Facing(-170.0_f32.to_radians());
        assert!((a.shortest_diff(b) - 20.0_f32.to_radians()).abs() < 1e-5);

        let mid = a.lerp(b, 0.5);
        assert!((mid.0.abs() - PI).abs() < 1e-5, "midpoint across ±PI seam should be ±PI, got {}", mid.0);

        let (stepped, turned, rem) = a.step_toward(b, 15.0_f32.to_radians());
        assert!((stepped.0 - (-175.0_f32.to_radians())).abs() < 1e-5);
        assert!((turned - 15.0_f32.to_radians()).abs() < 1e-5);
        assert!((rem - 5.0_f32.to_radians()).abs() < 1e-5);
    }
}