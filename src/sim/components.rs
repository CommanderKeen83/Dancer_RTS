use std::collections::VecDeque;
use std::f32::consts::{PI, TAU};

use crate::config::TICK_RATE;
use crate::sim::defs::WeaponDef;
use crate::sim::ecs::Entity;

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

/// Mounted weapon state on an armed unit.
#[derive(Clone, Copy, Debug)]
pub struct Weapon {
    pub def: WeaponDef,
    /// Ticks remaining before this weapon may fire again (`0` = ready).
    pub cooldown_ticks: u32,
    /// True while this unit is actively aiming at a target (prevents idle formations from overriding facing).
    pub engaged: bool,
}

impl Weapon {
    pub fn new(def: WeaponDef) -> Self {
        Self { def, cooldown_ticks: 0, engaged: false }
    }

    /// Cooldown duration in whole simulation ticks (exact, drift-free).
    pub fn reload_ticks(&self) -> u32 {
        (self.def.cooldown * TICK_RATE).round().max(1.0) as u32
    }
}

/// Explicit attack order issued by the player (Attack command or right-clicking an enemy).
#[derive(Clone, Copy, Debug)]
pub enum AttackTarget {
    /// Chase and attack a specific enemy unit until it is destroyed.
    Unit(Entity),
    /// Drive until within weapon range and line of sight, then stop and fire at this ground position.
    Ground(Position),
}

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