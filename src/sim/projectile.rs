use std::collections::VecDeque;

use crate::config::TICK_DURATION;
use crate::sim::defs::{ProjectileKind, WeaponDef};
use crate::sim::ecs::Entity;

/// Maximum historical trail points retained per projectile (newest at back).
pub const MAX_TRAIL_POINTS: usize = 16;

/// Sim-side 3D point/vector (raylib-free so simulation stays headless-testable).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            x: self.x + (other.x - self.x) * t,
            y: self.y + (other.y - self.y) * t,
            z: self.z + (other.z - self.z) * t,
        }
    }
}

/// Active shell in flight along a ballistic arc.
#[derive(Clone, Debug)]
pub struct Projectile {
    pub kind: ProjectileKind,
    #[allow(dead_code)]
    pub owner: u8,
    pub shooter: Option<Entity>,
    pub pos: Vec3,
    pub prev_pos: Vec3,
    pub vel: Vec3,
    pub gravity: f32,
    pub damage: i32,
    pub splash_radius: f32,
    pub hit_radius: f32,
    pub age_ticks: u32,
    pub trail: VecDeque<Vec3>,
}

impl Projectile {
    /// Launches a ballistic shell from `muzzle` so its arc passes through `target`.
    pub fn launch(
        owner: u8,
        shooter: Option<Entity>,
        weapon: WeaponDef,
        muzzle: Vec3,
        target: Vec3,
    ) -> Self {
        let dx = target.x - muzzle.x;
        let dz = target.z - muzzle.z;
        let horiz_dist = (dx * dx + dz * dz).sqrt();
        let flight_time = (horiz_dist / weapon.projectile_speed).max(TICK_DURATION);

        let natural_lift = 0.125 * weapon.gravity * flight_time * flight_time;
        let clamped_lift = natural_lift.clamp(weapon.min_arc_height, weapon.max_arc_height);
        let gravity = if (clamped_lift - natural_lift).abs() > 1e-5 {
            8.0 * clamped_lift / (flight_time * flight_time)
        } else {
            weapon.gravity
        };

        let vx = dx / flight_time;
        let vz = dz / flight_time;
        // Exact vertical launch velocity so `y(T) = muzzle.y + vy*T - 0.5*g*T^2 == target.y`
        let vy = (target.y - muzzle.y) / flight_time + 0.5 * gravity * flight_time;

        let mut trail = VecDeque::with_capacity(MAX_TRAIL_POINTS);
        trail.push_back(muzzle);

        Self {
            kind: weapon.projectile,
            owner,
            shooter,
            pos: muzzle,
            prev_pos: muzzle,
            vel: Vec3::new(vx, vy, vz),
            gravity,
            damage: weapon.damage,
            splash_radius: weapon.splash_radius,
            hit_radius: weapon.hit_radius,
            age_ticks: 0,
            trail,
        }
    }

    /// Advances the projectile by one fixed tick using exact constant-gravity kinematics.
    pub fn step(&mut self, dt: f32) {
        self.pos.x += self.vel.x * dt;
        self.pos.y += self.vel.y * dt - 0.5 * self.gravity * dt * dt;
        self.pos.z += self.vel.z * dt;
        self.vel.y -= self.gravity * dt;
        self.age_ticks += 1;

        if self.trail.len() >= MAX_TRAIL_POINTS {
            self.trail.pop_front();
        }
        self.trail.push_back(self.pos);
    }
}

/// Short-lived visual impact burst spawned when a projectile detonates.
#[derive(Clone, Copy, Debug)]
pub struct ImpactEffect {
    pub kind: ProjectileKind,
    pub pos: Vec3,
    pub splash_radius: f32,
    pub age: f32,
    pub prev_age: f32,
    pub duration: f32,
}

impl ImpactEffect {
    pub fn new(kind: ProjectileKind, pos: Vec3, splash_radius: f32) -> Self {
        let duration = match kind {
            ProjectileKind::ArtilleryShell => 0.44,
            ProjectileKind::HeavyShell => 0.36,
            ProjectileKind::MediumShell => 0.28,
            ProjectileKind::Rocket => 0.26,
            ProjectileKind::LightShell => 0.22,
            ProjectileKind::MachineGunBullet => 0.12,
        };
        Self { kind, pos, splash_radius, age: 0.0, prev_age: 0.0, duration }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::defs::UnitKind;

    #[test]
    fn ballistic_launch_arcs_above_line_and_lands_on_target() {
        let weapon = UnitKind::HeavyTank.def().weapon.unwrap();
        let muzzle = Vec3::new(0.0, weapon.muzzle_height, 0.0);
        let target = Vec3::new(6.5, 0.3, 0.0); // 6.5 units / 6.5 u/s = exactly 1.0s (20 ticks)

        let mut p = Projectile::launch(0, None, weapon, muzzle, target);
        let mut max_y = muzzle.y;
        for _ in 0..20 {
            p.prev_pos = p.pos;
            p.step(TICK_DURATION);
            max_y = max_y.max(p.pos.y);
        }

        assert!(max_y > muzzle.y + 0.2, "shell should follow an upward ballistic arc (max_y={max_y})");
        assert!((p.pos.x - target.x).abs() < 1e-3, "x={} != {}", p.pos.x, target.x);
        assert!((p.pos.y - target.y).abs() < 1e-3, "y={} != {}", p.pos.y, target.y);
        assert!((p.pos.z - target.z).abs() < 1e-3, "z={} != {}", p.pos.z, target.z);
    }

    #[test]
    fn artillery_shell_flies_in_high_arc_and_lands_accurately() {
        let weapon = UnitKind::Artillery.def().weapon.unwrap();
        let muzzle = Vec3::new(0.0, weapon.muzzle_height, 0.0);
        let target = Vec3::new(13.0, 0.0, 0.0); // 13.0 / 6.5 = exactly 2.0s (40 ticks)

        let mut p = Projectile::launch(0, None, weapon, muzzle, target);
        let mut max_y = muzzle.y;
        for _ in 0..40 {
            p.prev_pos = p.pos;
            p.step(TICK_DURATION);
            max_y = max_y.max(p.pos.y);
        }

        assert!(max_y > 3.5, "artillery shell should fly in a high arc (max_y={max_y})");
        assert!((p.pos.x - target.x).abs() < 1e-2, "x={} != {}", p.pos.x, target.x);
        assert!((p.pos.y - target.y).abs() < 1e-2, "y={} != {}", p.pos.y, target.y);
    }
}
