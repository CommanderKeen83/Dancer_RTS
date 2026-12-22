use sola_raylib::prelude::*;

use crate::config::LOCAL_PLAYER;
use crate::sim::components::Position;
use crate::sim::defs::ProjectileKind;
use crate::sim::projectile::{ImpactEffect, Projectile, Vec3};
use crate::sim::World;

const SHELL_BLACK: Color = Color::new(16, 16, 20, 255);

struct ShellStyle {
    /// Core projectile size (width, height, length) in world units.
    core: (f32, f32, f32),
    /// Bright trail color near the shell.
    trail_hot: (u8, u8, u8),
    /// Cooler / dimmer trail color near the tail.
    trail_tail: (u8, u8, u8),
    /// Max world-space length of the trail behind the shell.
    trail_length: f32,
    /// Width of trail puffs right behind the shell.
    trail_width: f32,
}

fn style(kind: ProjectileKind) -> ShellStyle {
    match kind {
        ProjectileKind::MachineGunBullet => ShellStyle {
            core: (0.06, 0.06, 0.16),
            trail_hot: (255, 240, 80),   // bright tracer yellow (low damage)
            trail_tail: (235, 190, 36),
            trail_length: 1.4,
            trail_width: 0.07,
        },
        ProjectileKind::Rocket => ShellStyle {
            core: (0.09, 0.09, 0.28),    // slender dark barrage rocket
            trail_hot: (255, 206, 78),   // bright rocket motor flame
            trail_tail: (210, 128, 86),  // warm smoky exhaust tail
            trail_length: 2.8,
            trail_width: 0.12,
        },
        ProjectileKind::LightShell => ShellStyle {
            core: (0.11, 0.11, 0.16),
            trail_hot: (238, 222, 145),  // yellowish-beige
            trail_tail: (196, 180, 118),
            trail_length: 1.6,
            trail_width: 0.09,
        },
        ProjectileKind::MediumShell => ShellStyle {
            core: (0.16, 0.16, 0.22),
            trail_hot: (248, 142, 32),   // vivid orange
            trail_tail: (202, 88, 18),
            trail_length: 2.2,
            trail_width: 0.14,
        },
        ProjectileKind::HeavyShell => ShellStyle {
            core: (0.24, 0.24, 0.30),    // fat heavy shell
            trail_hot: (238, 40, 40),    // bold red (high damage impact)
            trail_tail: (168, 20, 20),
            trail_length: 3.0,
            trail_width: 0.21,
        },
        ProjectileKind::ArtilleryShell => ShellStyle {
            core: (0.26, 0.26, 0.34),    // heavy artillery shell
            trail_hot: (245, 36, 36),    // intense red high-arc trail
            trail_tail: (165, 16, 16),
            trail_length: 3.6,
            trail_width: 0.23,
        },
    }
}

/// Draws all active projectiles, their colored trails, and splash impact bursts
/// that occur inside the local player's visible Fog of War range.
pub fn draw_projectiles(d3: &mut impl RaylibDraw3D, world: &World, alpha: f32) {
    for p in &world.projectiles {
        draw_projectile(d3, world, p, alpha);
    }
    for imp in &world.impacts {
        if !world.is_pos_visible_to(LOCAL_PLAYER, Position { x: imp.pos.x, z: imp.pos.z }) {
            continue;
        }
        let ground_y = world.map.height_at(imp.pos.x, imp.pos.z);
        draw_impact(d3, imp, ground_y, alpha);
    }
}

fn draw_projectile(d3: &mut impl RaylibDraw3D, world: &World, p: &Projectile, alpha: f32) {
    let s = style(p.kind);
    let head = p.prev_pos.lerp(p.pos, alpha);

    // 1. Continuous arc-length-sampled trail behind `head` (only puffs in visible range)
    draw_trail(d3, world, p, head, &s);

    // 2. Black projectile core oriented along its flight vector (only if in visible range)
    if world.is_pos_visible_to(LOCAL_PLAYER, Position { x: head.x, z: head.z }) {
        let (yaw, pitch) = velocity_angles(p.vel);
        with_projectile_transform(head, yaw, pitch, || {
            d3.draw_cube(Vector3::zero(), s.core.0, s.core.1, s.core.2, SHELL_BLACK);
        });
    }
}

fn draw_trail(d3: &mut impl RaylibDraw3D, world: &World, p: &Projectile, head: Vec3, s: &ShellStyle) {
    // Build polyline from `head` back through historical trail points (newest -> oldest).
    // `p.trail.back()` equals `p.pos`, so skip it when `p.trail` has older points and start from `p.prev_pos`.
    let mut points = Vec::with_capacity(p.trail.len() + 2);
    points.push(head);
    if dist3(head, p.prev_pos) > 1e-4 {
        points.push(p.prev_pos);
    }
    for &pt in p.trail.iter().rev().skip(1) {
        if points.last().is_none_or(|&last| dist3(last, pt) > 1e-4) {
            points.push(pt);
        }
    }
    if points.len() < 2 {
        return;
    }

    let step = (s.trail_width * 0.72).max(0.06);
    let mut next_sample_dist = s.core.2 * 0.55; // start just behind the shell tail
    let mut accum = 0.0_f32;

    for seg in points.windows(2) {
        let a = seg[0];
        let b = seg[1];
        let seg_len = dist3(a, b);
        if seg_len <= 1e-5 {
            continue;
        }
        while next_sample_dist <= accum + seg_len && next_sample_dist <= s.trail_length {
            let local_t = ((next_sample_dist - accum) / seg_len).clamp(0.0, 1.0);
            let pos = a.lerp(b, local_t);
            if world.is_pos_visible_to(LOCAL_PLAYER, Position { x: pos.x, z: pos.z }) {
                let frac = (next_sample_dist / s.trail_length).clamp(0.0, 1.0);
                let size = s.trail_width * (1.0 - 0.68 * frac);
                let color = blend_trail_color(s.trail_hot, s.trail_tail, frac);
                d3.draw_cube(Vector3::new(pos.x, pos.y, pos.z), size, size, size, color);
            }
            next_sample_dist += step;
        }
        accum += seg_len;
        if accum >= s.trail_length {
            break;
        }
    }
}

fn draw_impact(d3: &mut impl RaylibDraw3D, imp: &ImpactEffect, ground_y: f32, alpha: f32) {
    let s = style(imp.kind);
    let age = imp.prev_age + (imp.age - imp.prev_age) * alpha;
    let t = (age / imp.duration).clamp(0.0, 1.0);
    let inv = 1.0 - t;

    // Expanding ground splash ring / flash
    let radius = (0.25 + 0.75 * t) * imp.splash_radius.max(0.5);
    let ring_alpha = (inv * 190.0).round() as u8;
    let ring_color = Color::new(s.trail_hot.0, s.trail_hot.1, s.trail_hot.2, ring_alpha);
    d3.draw_cylinder(
        Vector3::new(imp.pos.x, ground_y + 0.03, imp.pos.z),
        radius,
        radius,
        0.05,
        12,
        ring_color,
    );

    // Hot central impact burst cube
    let core_size = s.core.2 * (1.1 + 1.6 * t) * inv.max(0.2);
    let core_alpha = (inv * 245.0).round() as u8;
    let core_color = Color::new(s.trail_hot.0, s.trail_hot.1, s.trail_hot.2, core_alpha);
    d3.draw_cube(
        Vector3::new(imp.pos.x, imp.pos.y.max(ground_y + core_size * 0.5), imp.pos.z),
        core_size,
        core_size,
        core_size,
        core_color,
    );
}

fn blend_trail_color(hot: (u8, u8, u8), tail: (u8, u8, u8), frac: f32) -> Color {
    let lerp_u8 = |a: u8, b: u8| -> u8 {
        (a as f32 + (b as f32 - a as f32) * frac).round().clamp(0.0, 255.0) as u8
    };
    let alpha = (240.0 * (1.0 - 0.72 * frac)).round().clamp(30.0, 240.0) as u8;
    Color::new(lerp_u8(hot.0, tail.0), lerp_u8(hot.1, tail.1), lerp_u8(hot.2, tail.2), alpha)
}

fn velocity_angles(vel: Vec3) -> (f32, f32) {
    let horiz = (vel.x * vel.x + vel.z * vel.z).sqrt();
    let yaw = vel.x.atan2(vel.z);
    // Negative pitch around local +X tilts local +Z upward when vel.y > 0
    let pitch = -vel.y.atan2(horiz.max(1e-4));
    (yaw, pitch)
}

fn with_projectile_transform(pos: Vec3, yaw: f32, pitch: f32, draw: impl FnOnce()) {
    use sola_raylib::ffi;
    unsafe {
        ffi::rlPushMatrix();
        ffi::rlTranslatef(pos.x, pos.y, pos.z);
        ffi::rlRotatef(yaw.to_degrees(), 0.0, 1.0, 0.0);
        ffi::rlRotatef(pitch.to_degrees(), 1.0, 0.0, 0.0);
    }
    draw();
    unsafe {
        ffi::rlPopMatrix();
    }
}

fn dist3(a: Vec3, b: Vec3) -> f32 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let dz = b.z - a.z;
    (dx * dx + dy * dy + dz * dz).sqrt()
}
