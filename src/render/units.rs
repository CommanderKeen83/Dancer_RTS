use sola_raylib::prelude::*;

use super::unit_models::{ScoutAnimState, SoldierAnimState, UnitModels};
use crate::config::{LOCAL_PLAYER, TICK_DURATION};
use crate::selection::Selection;
use crate::sim::components::{AnchorPhase, Position, Weapon};
use crate::sim::defs::{EntityKind, UnitKind};
use crate::sim::ecs::Entity;
use crate::sim::World;

/// Local-space box centered at `(cx, cy, cz)` with size `(w, h, d)`.
/// Local `+Z` is the unit's forward ("front") direction.
#[derive(Clone, Copy)]
struct BoxPart {
    center: (f32, f32, f32),
    size: (f32, f32, f32),
    /// Optional pitch around local `+X` in degrees (negative tilts `+Z` upward).
    pitch_deg: f32,
}

impl BoxPart {
    const fn flat(center: (f32, f32, f32), size: (f32, f32, f32)) -> Self {
        Self { center, size, pitch_deg: 0.0 }
    }

    fn to_obb(self, origin: Vector3, yaw: f32) -> Obb {
        let (cx, cy, cz) = self.center;
        let (w, h, d) = self.size;
        // Expand vertical/longitudinal local bounds slightly if pitched so picking covers the full elevated barrel
        let (eff_h, eff_d) = if self.pitch_deg.abs() > 1e-3 {
            let rad = self.pitch_deg.abs().to_radians();
            let (s, c) = rad.sin_cos();
            (h * c + d * s, d * c + h * s)
        } else {
            (h, d)
        };
        Obb {
            local_min: Vector3::new(cx - w / 2.0, cy - eff_h / 2.0, cz - eff_d / 2.0),
            local_max: Vector3::new(cx + w / 2.0, cy + eff_h / 2.0, cz + eff_d / 2.0),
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
            body: BoxPart::flat((0.0, 0.21, 0.035), (0.67, 0.42, 1.02)),
            turret: Some(BoxPart::flat((0.0, 0.51, -0.04), (0.25, 0.18, 0.35))),
            barrel: None,
        },
        UnitKind::RocketLauncher => Look {
            body: BoxPart::flat((0.0, 0.18, 0.04), (0.82, 0.36, 1.30)),
            turret: Some(BoxPart::flat((0.0, 0.57, 0.42), (0.82, 0.42, 0.53))),
            barrel: Some(BoxPart {
                center: (0.0, 0.58, -0.23),
                size: (0.52, 0.38, 0.72),
                pitch_deg: -28.0,
            }),
        },
        UnitKind::Soldier => Look {
            body: BoxPart::flat((0.0, 0.27, 0.0), (0.34, 0.54, 0.34)),
            turret: None,
            barrel: None,
        },
        UnitKind::LightTank => Look {
            body: BoxPart::flat((0.0, 0.17, 0.02), (0.72, 0.34, 1.09)),
            turret: Some(BoxPart::flat((0.0, 0.465, -0.02), (0.46, 0.25, 0.55))),
            barrel: Some(BoxPart::flat((0.0, 0.45, 0.48), (0.13, 0.13, 0.55))),
        },
        UnitKind::Artillery => Look {
            body: BoxPart::flat((0.0, 0.14, 0.03), (1.02, 0.28, 1.02)),
            turret: Some(BoxPart::flat((0.0, 0.46, -0.14), (0.59, 0.49, 0.59))),
            barrel: Some(BoxPart {
                center: (0.0, 0.62, 0.58),
                size: (0.20, 0.20, 1.15),
                pitch_deg: -28.0,
            }),
        },
        UnitKind::Transporter => Look {
            body: BoxPart::flat((0.0, 0.31, 0.0), (0.80, 0.62, 1.40)),
            turret: None,
            barrel: None,
        },
        UnitKind::HeavyTank => Look {
            body: BoxPart::flat((0.0, 0.23, -0.04), (1.05, 0.46, 1.47)),
            turret: Some(BoxPart::flat((0.0, 0.65, -0.04), (0.71, 0.46, 0.80))),
            barrel: Some(BoxPart::flat((0.0, 0.58, 0.82), (0.22, 0.22, 1.02))),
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

/// Maximum horizontal reach from the unit's local origin across hull, turret, and barrel.
/// Used to keep long-barreled models framed inside the orbiting portrait camera.
pub fn unit_portrait_extent(kind: UnitKind) -> f32 {
    let l = look(kind);
    let mut reach = 0.0_f32;
    for part in [Some(l.body), l.turret, l.barrel].into_iter().flatten() {
        let rx = part.center.0.abs() + part.size.0 * 0.5;
        let rz = part.center.2.abs() + part.size.2 * 0.5;
        reach = reach.max(rx).max(rz);
    }
    reach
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
    if p.pitch_deg.abs() > 1e-3 {
        use sola_raylib::ffi;
        unsafe {
            ffi::rlPushMatrix();
            ffi::rlTranslatef(p.center.0, p.center.1, p.center.2);
            ffi::rlRotatef(p.pitch_deg, 1.0, 0.0, 0.0);
        }
        d3.draw_cube(Vector3::zero(), p.size.0, p.size.1, p.size.2, color);
        unsafe {
            ffi::rlPopMatrix();
        }
    } else {
        d3.draw_cube(
            Vector3::new(p.center.0, p.center.1, p.center.2),
            p.size.0,
            p.size.1,
            p.size.2,
            color,
        );
    }
}

fn draw_part_wires(d3: &mut impl RaylibDraw3D, p: BoxPart, pad: f32, color: Color) {
    if p.pitch_deg.abs() > 1e-3 {
        use sola_raylib::ffi;
        unsafe {
            ffi::rlPushMatrix();
            ffi::rlTranslatef(p.center.0, p.center.1, p.center.2);
            ffi::rlRotatef(p.pitch_deg, 1.0, 0.0, 0.0);
        }
        d3.draw_cube_wires(
            Vector3::zero(),
            p.size.0 + pad,
            p.size.1 + pad,
            p.size.2 + pad,
            color,
        );
        unsafe {
            ffi::rlPopMatrix();
        }
    } else {
        d3.draw_cube_wires(
            Vector3::new(p.center.0, p.center.1, p.center.2),
            p.size.0 + pad,
            p.size.1 + pad,
            p.size.2 + pad,
            color,
        );
    }
}

/// Draws 4 stabilizer outrigger legs extending from the hull corners as ground anchors deploy
/// (and retracting back into the hull in reverse when detaching).
fn draw_anchor_legs(
    d3: &mut impl RaylibDraw3D,
    ground: Vector3,
    yaw: f32,
    progress: f32,
    locked: bool,
) {
    let p = progress.clamp(0.0, 1.0);
    if p <= 0.01 {
        return;
    }
    let leg_color = Color::new(72, 76, 86, 255);
    let pad_color = Color::new(235, 160, 55, 255);
    let reach = 0.42 + 0.24 * p;
    let height = 0.06 + 0.14 * (1.0 - p);
    with_yaw_transform(ground, yaw, || {
        for &(sx, sz) in &[(-1.0_f32, -1.0_f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            d3.draw_cube(
                Vector3::new(sx * reach, height, sz * reach),
                0.16,
                0.12,
                0.16,
                leg_color,
            );
            if locked {
                d3.draw_cube(
                    Vector3::new(sx * reach, 0.04, sz * reach),
                    0.22,
                    0.06,
                    0.22,
                    pad_color,
                );
            }
        }
    });
}

/// Draws a small world-space progress bar above a unit while it is anchoring or detaching.
fn draw_anchor_bar(
    d3: &mut impl RaylibDraw3D,
    ground: Vector3,
    kind: UnitKind,
    progress: f32,
    color: Color,
) {
    let y = ground.y + model_height(kind) + 0.48;
    let total_w = 0.9;
    let filled_w = (total_w * progress.clamp(0.0, 1.0)).max(0.04);
    d3.draw_cube(
        Vector3::new(ground.x, y, ground.z),
        total_w + 0.06,
        0.10,
        0.10,
        Color::new(20, 24, 32, 220),
    );
    let fill_x = ground.x - (total_w - filled_w) * 0.5;
    d3.draw_cube(
        Vector3::new(fill_x, y + 0.01, ground.z),
        filled_w,
        0.08,
        0.12,
        color,
    );
}

/// Smooth sub-tick anchor deployment progress in `[0.0, 1.0]` for rendering articulated anchors.
fn render_deploy_progress(anchor: &crate::sim::components::Anchor, alpha: f32) -> f32 {
    let a = alpha.clamp(0.0, 1.0);
    match anchor.phase {
        AnchorPhase::Mobile | AnchorPhase::Anchored => anchor.deploy_progress(),
        AnchorPhase::Anchoring { ticks_remaining, total_ticks } => {
            let rem = (ticks_remaining as f32 - a).max(0.0);
            (1.0 - rem / total_ticks.max(1) as f32).clamp(0.0, 1.0)
        }
        AnchorPhase::Detaching { ticks_remaining, total_ticks } => {
            let rem = (ticks_remaining as f32 - a).max(0.0);
            (rem / total_ticks.max(1) as f32).clamp(0.0, 1.0)
        }
    }
}

/// Draws all units, interpolated between the last two sim ticks.
/// `alpha` is 0..1: how far we are into the current tick (computed in Application).
pub fn draw_units(
    d3: &mut impl RaylibDraw3D,
    world: &World,
    alpha: f32,
    selection: &Selection,
    hovered: Option<(EntityKind, u8)>,
    models: &UnitModels,
) {
    for (e, _) in world.positions.iter() {
        let Some(&kind) = world.kinds.get(e) else {
            continue;
        };
        if !world.is_unit_visible_to_local(e) {
            continue;
        }
        let at = render_position(world, e, alpha);
        let (yaw, soldier_anim, scout_anim) = if kind == UnitKind::Soldier {
            let (vis_yaw, moving, run_phase) = models.soldier_visual(e);
            let anim = if let Some(wpn) = world.weapons.get(e) {
                if wpn.cooldown_ticks > 0 {
                    // Sync recoil & muzzle flash burst (~0.16s) directly to each bullet fired.
                    let reload = wpn.reload_ticks().max(1);
                    let elapsed = ((reload.saturating_sub(wpn.cooldown_ticks)) as f32 + alpha)
                        * TICK_DURATION;
                    SoldierAnimState::Shooting {
                        progress: (elapsed / 0.16).clamp(0.0, 1.0),
                    }
                } else if moving {
                    SoldierAnimState::Running { phase: run_phase }
                } else {
                    SoldierAnimState::Idle
                }
            } else if moving {
                SoldierAnimState::Running { phase: run_phase }
            } else {
                SoldierAnimState::Idle
            };
            (vis_yaw, anim, ScoutAnimState::EMPTY)
        } else if kind == UnitKind::Scout {
            let (hull_yaw, wheel_angle, turret_yaw, mount_progress) = models.scout_visual(e);
            let shoot_progress = world.weapons.get(e).and_then(|wpn| {
                if wpn.cooldown_ticks > 0 {
                    // Sync MG recoil & glowing pixel muzzle flash (~0.14s) to each 0.25s round.
                    let reload = wpn.reload_ticks().max(1);
                    let elapsed = ((reload.saturating_sub(wpn.cooldown_ticks)) as f32 + alpha)
                        * TICK_DURATION;
                    Some((elapsed / 0.14).clamp(0.0, 1.0))
                } else {
                    None
                }
            });
            (
                hull_yaw,
                SoldierAnimState::Idle,
                ScoutAnimState {
                    wheel_angle,
                    turret_yaw,
                    mount_progress,
                    shoot_progress,
                },
            )
        } else {
            (render_facing(world, e, alpha), SoldierAnimState::Idle, ScoutAnimState::EMPTY)
        };
        let is_selected = selection.contains(e);
        let owner = world.owners.get(e).map(|o| o.0);
        let color = if is_selected { Color::GREEN } else { owner_color(world, e) };
        let ground = Vector3::new(at.x, world.map.height_at(at.x, at.z), at.z);
        let ammo = world.weapons.get(e).and_then(|w| w.ammo);
        let deploy_progress = world
            .anchors
            .get(e)
            .map_or(0.0, |a| render_deploy_progress(a, alpha));
        let transporter_wheel_angle = if kind == UnitKind::Transporter {
            models.transporter_wheel_angle(e)
        } else {
            0.0
        };
        draw_unit_model_with_ammo(
            d3,
            kind,
            ground,
            yaw,
            color,
            is_selected,
            ammo,
            deploy_progress,
            soldier_anim,
            scout_anim,
            transporter_wheel_angle,
            models,
        );
        if kind == UnitKind::Transporter && owner == Some(LOCAL_PLAYER) {
            let count = world.transport_passenger_count(e);
            if count > 0 {
                let frac = count as f32 / crate::sim::defs::TRANSPORTER_CAPACITY as f32;
                draw_anchor_bar(d3, ground, kind, frac, Color::new(98, 218, 128, 255));
            }
        }
        if let Some(anchor) = world.anchors.get(e) {
            if kind != UnitKind::Artillery && deploy_progress > 0.0 {
                let locked = anchor.phase == AnchorPhase::Anchored;
                draw_anchor_legs(d3, ground, yaw, deploy_progress, locked);
            }
            match anchor.phase {
                AnchorPhase::Anchoring { .. } => {
                    draw_anchor_bar(d3, ground, kind, deploy_progress, Color::new(235, 160, 55, 255));
                }
                AnchorPhase::Detaching { .. } => {
                    draw_anchor_bar(d3, ground, kind, deploy_progress, Color::new(95, 200, 210, 255));
                }
                AnchorPhase::Mobile | AnchorPhase::Anchored => {}
            }
        }
        if let Some(wpn) = world.weapons.get(e) {
            if let (Some(cur), Some(max)) = (wpn.ammo, wpn.def.max_ammo) {
                if wpn.resupplying && max > 0 {
                    let frac = (cur as f32
                        + wpn.resupply_ticks as f32 / Weapon::resupply_interval_ticks().max(1) as f32)
                        / max as f32;
                    draw_anchor_bar(d3, ground, kind, frac, Color::new(235, 195, 75, 255));
                } else if cur == 0 && owner == Some(LOCAL_PLAYER) {
                    draw_anchor_bar(d3, ground, kind, 0.0, Color::new(225, 68, 68, 255));
                }
            }
        }
        if is_selected && hovered == owner.map(|o| (EntityKind::Unit(kind), o)) {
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
    models: &UnitModels,
) {
    let default_ammo = kind.def().weapon.and_then(|w| w.max_ammo);
    // Showcase Artillery in its anchored firing stance (elevated barrel & deployed anchors) in portraits.
    let portrait_deploy = if kind == UnitKind::Artillery { 1.0 } else { 0.0 };
    draw_unit_model_with_ammo(
        d3,
        kind,
        ground,
        yaw,
        color,
        false,
        default_ammo,
        portrait_deploy,
        SoldierAnimState::Idle,
        ScoutAnimState::PORTRAIT,
        0.0,
        models,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_unit_model_with_ammo(
    d3: &mut impl RaylibDraw3D,
    kind: UnitKind,
    ground: Vector3,
    yaw: f32,
    color: Color,
    selected: bool,
    ammo: Option<u32>,
    deploy_progress: f32,
    soldier_anim: SoldierAnimState,
    scout_anim: ScoutAnimState,
    transporter_wheel_angle: f32,
    models: &UnitModels,
) {
    if kind == UnitKind::Scout {
        models.draw_scout(d3, ground, yaw, color, selected, scout_anim);
        return;
    }
    if kind == UnitKind::Soldier {
        models.draw_soldier(d3, ground, yaw, color, selected, soldier_anim);
        return;
    }
    if kind == UnitKind::LightTank {
        models.draw_light_tank(d3, ground, yaw, color, selected);
        return;
    }
    if kind == UnitKind::Transporter {
        models.draw_transporter(d3, ground, yaw, color, selected, transporter_wheel_angle);
        return;
    }
    if kind == UnitKind::HeavyTank {
        models.draw_heavy_tank(d3, ground, yaw, color, selected);
        return;
    }
    if kind == UnitKind::Artillery {
        models.draw_artillery(d3, ground, yaw, color, selected, deploy_progress);
        return;
    }
    if kind == UnitKind::RocketLauncher {
        models.draw_rocket_launcher(d3, ground, yaw, color, selected, ammo.unwrap_or(12));
        return;
    }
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

/// Draws a terrain-hugging line between `(ax, az)` and `(bx, bz)` slightly above the surface.
pub(crate) fn draw_ground_line(
    d3: &mut impl RaylibDraw3D,
    map: &crate::sim::map::Map,
    a: (f32, f32),
    b: (f32, f32),
    y_off: f32,
    color: Color,
) {
    let dx = b.0 - a.0;
    let dz = b.1 - a.1;
    let len = (dx * dx + dz * dz).sqrt();
    if len <= 1e-4 {
        return;
    }
    let steps = (len / 0.75).ceil().max(1.0) as usize;
    let mut prev = Vector3::new(a.0, map.height_at(a.0, a.1) + y_off, a.1);
    for s in 1..=steps {
        let t = s as f32 / steps as f32;
        let x = a.0 + dx * t;
        let z = a.1 + dz * t;
        let next = Vector3::new(x, map.height_at(x, z) + y_off, z);
        d3.draw_line_3D(prev, next, color);
        prev = next;
    }
}

pub fn draw_paths(d3: &mut impl RaylibDraw3D, world: &World, alpha: f32, selection: &Selection) {
    let move_color = Color::new(80, 210, 110, 255);
    let attack_color = Color::new(230, 82, 82, 255);
    let map = &world.map;
    for (e, path) in world.paths.iter() {
        if !selection.contains(e) || world.attack_targets.get(e).is_some() {
            continue;
        }
        let at = render_position(world, e, alpha);
        let mut from = (at.x, at.z);
        let remaining = &path.waypoints[path.next.min(path.waypoints.len())..];
        for wp in remaining {
            let to = (wp.x, wp.z);
            draw_ground_line(d3, map, from, to, 0.07, move_color);
            from = to;
        }
        if let Some(dest) = remaining.last() {
            let y = map.height_at(dest.x, dest.z) + 0.08;
            d3.draw_cube(Vector3::new(dest.x, y, dest.z), 0.24, 0.12, 0.24, move_color);
        }
        if let Some(queue) = world.move_queues.get(e) {
            for wp in &queue.0 {
                let to = (wp.x, wp.z);
                draw_ground_line(d3, map, from, to, 0.07, move_color);
                let y = map.height_at(wp.x, wp.z) + 0.08;
                d3.draw_cube(Vector3::new(wp.x, y, wp.z), 0.2, 0.12, 0.2, move_color);
                from = to;
            }
        }
    }

    for (e, target) in world.attack_targets.iter() {
        if !selection.contains(e) {
            continue;
        }
        let at = render_position(world, e, alpha);
        let mut from = (at.x, at.z);

        // If approaching out of range, follow the single A* route; otherwise draw directly to target
        if let Some(path) = world.paths.get(e) {
            let remaining = &path.waypoints[path.next.min(path.waypoints.len())..];
            for wp in remaining {
                let to = (wp.x, wp.z);
                draw_ground_line(d3, map, from, to, 0.08, attack_color);
                from = to;
            }
        }

        match *target {
            crate::sim::components::AttackTarget::Ground(gpos) => {
                let to = (gpos.x, gpos.z);
                let dx = to.0 - from.0;
                let dz = to.1 - from.1;
                if dx * dx + dz * dz > 0.05 * 0.05 {
                    draw_ground_line(d3, map, from, to, 0.08, attack_color);
                }
                let y = map.height_at(gpos.x, gpos.z) + 0.08;
                d3.draw_cube(Vector3::new(gpos.x, y, gpos.z), 0.24, 0.12, 0.24, attack_color);
            }
            crate::sim::components::AttackTarget::Unit(enemy) => {
                if world.is_unit_visible_to_local(enemy) {
                    let epos = render_position(world, enemy, alpha);
                    let to = (epos.x, epos.z);
                    let dx = to.0 - from.0;
                    let dz = to.1 - from.1;
                    if dx * dx + dz * dz > 0.05 * 0.05 {
                        draw_ground_line(d3, map, from, to, 0.08, attack_color);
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
        let mut from = (ax, az);
        let remaining = &path.waypoints[path.next.min(path.waypoints.len())..];
        for wp in remaining {
            let to = (wp.x, wp.z);
            draw_ground_line(d3, map, from, to, 0.07, move_color);
            from = to;
        }
        if let Some(dest) = remaining.last() {
            let y = map.height_at(dest.x, dest.z) + 0.08;
            d3.draw_cube(Vector3::new(dest.x, y, dest.z), 0.24, 0.12, 0.24, move_color);
        }
        for wp in &group.queue {
            let to = (wp.x, wp.z);
            draw_ground_line(d3, map, from, to, 0.07, move_color);
            let y = map.height_at(wp.x, wp.z) + 0.08;
            d3.draw_cube(Vector3::new(wp.x, y, wp.z), 0.2, 0.12, 0.2, move_color);
            from = to;
        }
    }
}

/// Draws weapon-range indicator circles on the ground around selected long-range indirect-fire
/// units (e.g. anchored Artillery, loaded Rocket Launcher) and armed buildings while Attack mode is active.
pub fn draw_attack_ranges(
    d3: &mut impl RaylibDraw3D,
    world: &World,
    alpha: f32,
    selection: &Selection,
) {
    const SEGMENTS: usize = 96;
    let ring_color = Color::new(235, 78, 78, 225);
    let min_x = world.map.min_x();
    let max_x = world.map.max_x();
    let min_z = world.map.min_z();
    let max_z = world.map.max_z();

    for (e, weapon) in world.weapons.iter() {
        if !selection.contains(e)
            || !weapon.has_ammo()
            || world.construction.get(e).is_some()
            || world.is_entity_in_armistice_zone(e)
        {
            continue;
        }
        let show = world
            .anchors
            .get(e)
            .is_some_and(|a| a.phase == AnchorPhase::Anchored)
            || world.buildings.get(e).is_some()
            || (weapon.def.indirect_fire && world.anchors.get(e).is_none());
        if !show {
            continue;
        }
        let at = render_position(world, e, alpha);
        let r = weapon.def.range;

        for i in 0..SEGMENTS {
            let a0 = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
            let a1 = ((i + 1) as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
            let p0 = (at.x + a0.cos() * r, at.z + a0.sin() * r);
            let p1 = (at.x + a1.cos() * r, at.z + a1.sin() * r);
            if let Some(((x0, z0), (x1, z1))) = clip_segment_to_rect(p0, p1, min_x, max_x, min_z, max_z) {
                let y0 = world.map.height_at(x0, z0) + 0.09;
                let y1 = world.map.height_at(x1, z1) + 0.09;
                d3.draw_line_3D(
                    Vector3::new(x0, y0, z0),
                    Vector3::new(x1, y1, z1),
                    ring_color,
                );
            }
        }
    }
}

/// Liang-Barsky 2D segment clipping against an axis-aligned rectangle `[min_x, max_x] x [min_z, max_z]`.
fn clip_segment_to_rect(
    p0: (f32, f32),
    p1: (f32, f32),
    min_x: f32,
    max_x: f32,
    min_z: f32,
    max_z: f32,
) -> Option<((f32, f32), (f32, f32))> {
    let dx = p1.0 - p0.0;
    let dz = p1.1 - p0.1;
    let mut t0 = 0.0_f32;
    let mut t1 = 1.0_f32;

    for (p, q) in [
        (-dx, p0.0 - min_x),
        (dx, max_x - p0.0),
        (-dz, p0.1 - min_z),
        (dz, max_z - p0.1),
    ] {
        if p.abs() < 1e-8 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
            if t0 > t1 {
                return None;
            }
        }
    }

    Some(((p0.0 + dx * t0, p0.1 + dz * t0), (p0.0 + dx * t1, p0.1 + dz * t1)))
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

    #[test]
    fn clip_segment_to_rect_clips_at_map_edges() {
        // Segment crossing west edge x = -16.0
        let clipped = clip_segment_to_rect((-20.0, 0.0), (-10.0, 0.0), -16.0, 16.0, -16.0, 16.0)
            .expect("segment crossing border should remain visible inside map");
        assert!((clipped.0 .0 - (-16.0)).abs() < 1e-5 && (clipped.1 .0 - (-10.0)).abs() < 1e-5);

        // Segment completely outside map
        assert!(clip_segment_to_rect((-25.0, 0.0), (-18.0, 5.0), -16.0, 16.0, -16.0, 16.0).is_none());
    }
}
