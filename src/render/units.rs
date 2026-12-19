use sola_raylib::prelude::*;

use crate::selection::Selection;
use crate::sim::components::Position;
use crate::sim::defs::UnitKind;
use crate::sim::ecs::Entity;
use crate::sim::World;

/// Local-space box centered at `(cx, cy, cz)` with size `(w, h, d)`.
/// Local `+Z` is the unit's forward ("front") direction.
#[derive(Clone, Copy)]
struct BoxPart {
    center: (f32, f32, f32),
    size: (f32, f32, f32),
}

impl BoxPart {
    fn to_obb(self, origin: Vector3, yaw: f32) -> Obb {
        let (cx, cy, cz) = self.center;
        let (w, h, d) = self.size;
        Obb {
            local_min: Vector3::new(cx - w / 2.0, cy - h / 2.0, cz - d / 2.0),
            local_max: Vector3::new(cx + w / 2.0, cy + h / 2.0, cz + d / 2.0),
            origin,
            yaw,
        }
    }
}

/// Body, optional turret, and optional forward-facing gun barrel, in local world units.
struct Look {
    body: BoxPart,
    turret: Option<BoxPart>,
    barrel: Option<BoxPart>,
}

fn look(kind: UnitKind) -> Look {
    match kind {
        UnitKind::Scout => Look {
            body: BoxPart { center: (0.0, 0.30, 0.0), size: (0.45, 0.60, 0.45) },
            turret: None,
            barrel: None,
        },
        UnitKind::Soldier => Look {
            body: BoxPart { center: (0.0, 0.40, 0.0), size: (0.50, 0.80, 0.50) },
            turret: None,
            barrel: None,
        },
        UnitKind::LightTank => Look {
            body: BoxPart { center: (0.0, 0.175, 0.0), size: (0.74, 0.35, 0.92) },
            turret: Some(BoxPart { center: (0.0, 0.45, -0.04), size: (0.40, 0.20, 0.42) }),
            barrel: Some(BoxPart { center: (0.0, 0.46, 0.39), size: (0.12, 0.10, 0.48) }),
        },
        UnitKind::MediumTank => Look {
            body: BoxPart { center: (0.0, 0.225, 0.0), size: (0.86, 0.45, 0.96) },
            turret: Some(BoxPart { center: (0.0, 0.575, -0.04), size: (0.50, 0.25, 0.50) }),
            barrel: Some(BoxPart { center: (0.0, 0.59, 0.45), size: (0.15, 0.13, 0.54) }),
        },
        UnitKind::HeavyTank => Look {
            body: BoxPart { center: (0.0, 0.30, 0.0), size: (0.95, 0.60, 0.98) },
            turret: Some(BoxPart { center: (0.0, 0.775, 0.0), size: (0.70, 0.35, 0.70) }),
            barrel: Some(BoxPart { center: (0.0, 0.79, 0.55), size: (0.22, 0.18, 0.60) }),
        },
    }
}

/// Yaw-oriented 3D bounding box: a local-space AABB placed at `origin` and rotated by `yaw`
/// radians around `+Y`.
#[derive(Clone, Copy, Debug)]
pub struct Obb {
    pub local_min: Vector3,
    pub local_max: Vector3,
    pub origin: Vector3,
    pub yaw: f32,
}

impl Obb {
    pub fn corners(self) -> [Vector3; 8] {
        let (mn, mx) = (self.local_min, self.local_max);
        let (s, c) = self.yaw.sin_cos();
        let xform = |lx: f32, ly: f32, lz: f32| {
            Vector3::new(
                self.origin.x + lx * c + lz * s,
                self.origin.y + ly,
                self.origin.z - lx * s + lz * c,
            )
        };
        [
            xform(mn.x, mn.y, mn.z),
            xform(mx.x, mn.y, mn.z),
            xform(mn.x, mx.y, mn.z),
            xform(mx.x, mx.y, mn.z),
            xform(mn.x, mn.y, mx.z),
            xform(mx.x, mn.y, mx.z),
            xform(mn.x, mx.y, mx.z),
            xform(mx.x, mx.y, mx.z),
        ]
    }

    /// Slab-method ray-OBB intersection. Returns distance `t >= 0.0` to the nearest hit, if any.
    pub fn ray_hit(self, ray_origin: Vector3, ray_dir: Vector3) -> Option<f32> {
        let (s, c) = self.yaw.sin_cos();
        let ox = ray_origin.x - self.origin.x;
        let oz = ray_origin.z - self.origin.z;
        let lo = Vector3::new(ox * c - oz * s, ray_origin.y - self.origin.y, ox * s + oz * c);
        let ld = Vector3::new(
            ray_dir.x * c - ray_dir.z * s,
            ray_dir.y,
            ray_dir.x * s + ray_dir.z * c,
        );

        let mut tmin = 0.0_f32;
        let mut tmax = f32::INFINITY;

        for (orig, dir, bmin, bmax) in [
            (lo.x, ld.x, self.local_min.x, self.local_max.x),
            (lo.y, ld.y, self.local_min.y, self.local_max.y),
            (lo.z, ld.z, self.local_min.z, self.local_max.z),
        ] {
            if dir.abs() < 1e-8 {
                if orig < bmin || orig > bmax {
                    return None;
                }
            } else {
                let inv = 1.0 / dir;
                let mut t1 = (bmin - orig) * inv;
                let mut t2 = (bmax - orig) * inv;
                if t1 > t2 {
                    std::mem::swap(&mut t1, &mut t2);
                }
                tmin = tmin.max(t1);
                tmax = tmax.min(t2);
                if tmin > tmax {
                    return None;
                }
            }
        }

        Some(tmin)
    }
}

/// World-space bounding boxes matching the cubes drawn by `draw_unit_model`
/// (body, plus optional turret and barrel), oriented by `yaw`.
pub fn unit_bounds(kind: UnitKind, ground: Vector3, yaw: f32) -> [Option<Obb>; 3] {
    let l = look(kind);
    [
        Some(l.body.to_obb(ground, yaw)),
        l.turret.map(|t| t.to_obb(ground, yaw)),
        l.barrel.map(|b| b.to_obb(ground, yaw)),
    ]
}

/// Visual height of a unit, used to frame the portrait camera.
pub fn model_height(kind: UnitKind) -> f32 {
    let l = look(kind);
    l.body.size.1 + l.turret.map_or(0.0, |t| t.size.1)
}

/// Height at which selection projects a unit's center for tie-breaking.
pub fn visual_center(kind: UnitKind) -> f32 {
    model_height(kind) / 2.0
}

fn darken(c: Color) -> Color {
    Color::new(c.r / 2 + c.r / 4, c.g / 2 + c.g / 4, c.b / 2 + c.b / 4, c.a)
}

fn darken_more(c: Color) -> Color {
    Color::new(c.r / 2, c.g / 2, c.b / 2, c.a)
}

fn with_yaw_transform(ground: Vector3, yaw: f32, draw: impl FnOnce()) {
    use sola_raylib::ffi;
    unsafe {
        ffi::rlPushMatrix();
        ffi::rlTranslatef(ground.x, ground.y, ground.z);
        ffi::rlRotatef(yaw.to_degrees(), 0.0, 1.0, 0.0);
    }
    draw();
    unsafe {
        ffi::rlPopMatrix();
    }
}

fn draw_part(d3: &mut impl RaylibDraw3D, p: BoxPart, color: Color) {
    d3.draw_cube(
        Vector3::new(p.center.0, p.center.1, p.center.2),
        p.size.0,
        p.size.1,
        p.size.2,
        color,
    );
}

fn draw_part_wires(d3: &mut impl RaylibDraw3D, p: BoxPart, pad: f32, color: Color) {
    d3.draw_cube_wires(
        Vector3::new(p.center.0, p.center.1, p.center.2),
        p.size.0 + pad,
        p.size.1 + pad,
        p.size.2 + pad,
        color,
    );
}

/// Draws all units, interpolated between the last two sim ticks.
/// `alpha` is 0..1: how far we are into the current tick (computed in Application).
pub fn draw_units(
    d3: &mut impl RaylibDraw3D,
    world: &World,
    alpha: f32,
    selection: &Selection,
    hovered: Option<(UnitKind, u8)>,
) {
    for (e, _) in world.positions.iter() {
        let at = render_position(world, e, alpha);
        let yaw = render_facing(world, e, alpha);
        let is_selected = selection.contains(e);
        let kind = world.kinds.get(e).copied().unwrap_or(UnitKind::MediumTank);
        let owner = world.owners.get(e).map(|o| o.0);
        let color = if is_selected { Color::GREEN } else { owner_color(world, e) };
        let ground = Vector3::new(at.x, 0.0, at.z);
        draw_unit_model(d3, kind, ground, yaw, color);
        if is_selected && hovered == owner.map(|o| (kind, o)) {
            draw_unit_outline(d3, kind, ground, yaw, Color::YELLOW);
        }
    }
}

/// Visual representation of a single unit kind. Reused by portraits and HUD previews.
pub fn draw_unit_model(
    d3: &mut impl RaylibDraw3D,
    kind: UnitKind,
    ground: Vector3,
    yaw: f32,
    color: Color,
) {
    let l = look(kind);
    with_yaw_transform(ground, yaw, || {
        draw_part(d3, l.body, color);
        if let Some(turret) = l.turret {
            draw_part(d3, turret, darken(color));
        }
        if let Some(barrel) = l.barrel {
            draw_part(d3, barrel, darken_more(color));
        }
    });
}

/// Wireframe highlight slightly inflated around a unit's silhouette to avoid z-fighting.
fn draw_unit_outline(
    d3: &mut impl RaylibDraw3D,
    kind: UnitKind,
    ground: Vector3,
    yaw: f32,
    color: Color,
) {
    const PAD: f32 = 0.08;
    let l = look(kind);
    with_yaw_transform(ground, yaw, || {
        draw_part_wires(d3, l.body, PAD, color);
        if let Some(turret) = l.turret {
            draw_part_wires(d3, turret, PAD, color);
        }
        if let Some(barrel) = l.barrel {
            draw_part_wires(d3, barrel, PAD, color);
        }
    });
}

pub fn draw_paths(d3: &mut impl RaylibDraw3D, world: &World, alpha: f32, selection: &Selection) {
    let move_color = Color::new(80, 210, 110, 255);
    let attack_color = Color::new(230, 82, 82, 255);
    for (e, path) in world.paths.iter() {
        if !selection.contains(e) || world.attack_targets.get(e).is_some() {
            continue;
        }
        let at = render_position(world, e, alpha);
        let mut from = Vector3::new(at.x, 0.05, at.z);
        let remaining = &path.waypoints[path.next.min(path.waypoints.len())..];
        for wp in remaining {
            let to = Vector3::new(wp.x, 0.05, wp.z);
            d3.draw_line_3D(from, to, move_color);
            from = to;
        }
        if let Some(dest) = remaining.last() {
            d3.draw_cube(Vector3::new(dest.x, 0.08, dest.z), 0.24, 0.12, 0.24, move_color);
        }
        if let Some(queue) = world.move_queues.get(e) {
            for wp in &queue.0 {
                let to = Vector3::new(wp.x, 0.05, wp.z);
                d3.draw_line_3D(from, to, move_color);
                d3.draw_cube(Vector3::new(wp.x, 0.08, wp.z), 0.2, 0.12, 0.2, move_color);
                from = to;
            }
        }
    }

    for (e, target) in world.attack_targets.iter() {
        if !selection.contains(e) {
            continue;
        }
        let at = render_position(world, e, alpha);
        let mut from = Vector3::new(at.x, 0.06, at.z);

        // If approaching out of range, follow the single A* route; otherwise draw directly to target
        if let Some(path) = world.paths.get(e) {
            let remaining = &path.waypoints[path.next.min(path.waypoints.len())..];
            for wp in remaining {
                let to = Vector3::new(wp.x, 0.06, wp.z);
                d3.draw_line_3D(from, to, attack_color);
                from = to;
            }
        }

        match *target {
            crate::sim::components::AttackTarget::Ground(gpos) => {
                let to = Vector3::new(gpos.x, 0.06, gpos.z);
                let dx = to.x - from.x;
                let dz = to.z - from.z;
                if dx * dx + dz * dz > 0.05 * 0.05 {
                    d3.draw_line_3D(from, to, attack_color);
                }
                d3.draw_cube(Vector3::new(gpos.x, 0.08, gpos.z), 0.24, 0.12, 0.24, attack_color);
            }
            crate::sim::components::AttackTarget::Unit(enemy) => {
                if world.entities.is_alive(enemy) {
                    let epos = render_position(world, enemy, alpha);
                    let to = Vector3::new(epos.x, 0.06, epos.z);
                    let dx = to.x - from.x;
                    let dz = to.z - from.z;
                    if dx * dx + dz * dz > 0.05 * 0.05 {
                        d3.draw_line_3D(from, to, attack_color);
                    }
                }
            }
        }
    }

    for group in world.formations.values() {
        if !group.members.iter().any(|m| selection.contains(m.entity)) {
            continue;
        }
        let Some(path) = &group.path else {
            continue;
        };
        let ax = group.prev_anchor.x + (group.anchor.x - group.prev_anchor.x) * alpha;
        let az = group.prev_anchor.z + (group.anchor.z - group.prev_anchor.z) * alpha;
        let mut from = Vector3::new(ax, 0.05, az);
        let remaining = &path.waypoints[path.next.min(path.waypoints.len())..];
        for wp in remaining {
            let to = Vector3::new(wp.x, 0.05, wp.z);
            d3.draw_line_3D(from, to, move_color);
            from = to;
        }
        if let Some(dest) = remaining.last() {
            d3.draw_cube(Vector3::new(dest.x, 0.08, dest.z), 0.24, 0.12, 0.24, move_color);
        }
        for wp in &group.queue {
            let to = Vector3::new(wp.x, 0.05, wp.z);
            d3.draw_line_3D(from, to, move_color);
            d3.draw_cube(Vector3::new(wp.x, 0.08, wp.z), 0.2, 0.12, 0.2, move_color);
            from = to;
        }
    }
}

/// Where to draw an entity this frame: a blend of its previous and current sim position.
pub fn render_position(world: &World, e: Entity, alpha: f32) -> Position {
    let Some(pos) = world.positions.get(e) else {
        return Position { x: 0.0, z: 0.0 };
    };
    match world.prev_positions.get(e) {
        Some(prev) => Position {
            x: prev.0.x + (pos.x - prev.0.x) * alpha,
            z: prev.0.z + (pos.z - prev.0.z) * alpha,
        },
        None => *pos,
    }
}

/// Yaw angle to draw an entity at this frame: shortest-arc blend of previous and current facing.
/// Returns `0.0` for units that do not rotate (e.g. Scout, Soldier).
pub fn render_facing(world: &World, e: Entity, alpha: f32) -> f32 {
    let Some(&facing) = world.facings.get(e) else {
        return 0.0;
    };
    match world.prev_facings.get(e) {
        Some(&prev) => prev.0.lerp(facing, alpha).0,
        None => facing.0,
    }
}

pub fn owner_color_by_id(owner: u8) -> Color {
    match owner {
        0 => Color::ORANGE,
        1 => Color::SKYBLUE,
        _ => Color::LIGHTGRAY,
    }
}

fn owner_color(world: &World, e: Entity) -> Color {
    world
        .owners
        .get(e)
        .map_or(Color::LIGHTGRAY, |o| owner_color_by_id(o.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::components::{Facing, PrevFacing};
    use std::f32::consts::{FRAC_PI_4, PI};

    #[test]
    fn obb_corners_match_raylib_rotate_y() {
        let yaw = 1.1_f32;
        let origin = Vector3::new(3.0, 0.0, -2.0);
        let obb = Obb {
            local_min: Vector3::new(-0.4, 0.0, -0.5),
            local_max: Vector3::new(0.4, 0.6, 0.8),
            origin,
            yaw,
        };
        let rot = Matrix::rotate_y(yaw);
        let (mn, mx) = (obb.local_min, obb.local_max);
        let local_corners = [
            Vector3::new(mn.x, mn.y, mn.z),
            Vector3::new(mx.x, mn.y, mn.z),
            Vector3::new(mn.x, mx.y, mn.z),
            Vector3::new(mx.x, mx.y, mn.z),
            Vector3::new(mn.x, mn.y, mx.z),
            Vector3::new(mx.x, mn.y, mx.z),
            Vector3::new(mn.x, mx.y, mx.z),
            Vector3::new(mx.x, mx.y, mx.z),
        ];

        for (got, lc) in obb.corners().into_iter().zip(local_corners) {
            let expected = lc.transform_with(rot) + origin;
            assert!(
                (got.x - expected.x).abs() < 1e-5
                    && (got.y - expected.y).abs() < 1e-5
                    && (got.z - expected.z).abs() < 1e-5,
                "got {got:?}, expected {expected:?}"
            );
        }
    }

    #[test]
    fn render_facing_interpolates_shortest_arc_and_defaults_to_zero_for_scouts() {
        let mut w = World::new();
        let scout = w.spawn_unit(UnitKind::Scout, Position { x: 0.0, z: 0.0 }, 0);
        assert_eq!(render_facing(&w, scout, 0.5), 0.0);

        let tank = w.spawn_unit(UnitKind::LightTank, Position { x: 0.0, z: 0.0 }, 0);
        w.prev_facings.insert(tank, PrevFacing(Facing(PI - FRAC_PI_4 * 0.5)));
        w.facings.insert(tank, Facing(-PI + FRAC_PI_4 * 0.5));
        let mid = render_facing(&w, tank, 0.5);
        assert!(
            (mid.abs() - PI).abs() < 1e-5,
            "halfway across ±PI seam should be ±PI, got {mid}"
        );
    }
}
