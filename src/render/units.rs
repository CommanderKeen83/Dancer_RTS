use sola_raylib::prelude::*;

use crate::selection::Selection;
use crate::sim::components::Position;
use crate::sim::defs::UnitKind;
use crate::sim::ecs::Entity;
use crate::sim::World;

/// Body size (x, y, z) and optional turret size (x, y, z), in world units.
struct Look {
    body: (f32, f32, f32),
    turret: Option<(f32, f32, f32)>,
}

fn look(kind: UnitKind) -> Look {
    match kind {
        UnitKind::Scout => Look { body: (0.45, 0.6, 0.45), turret: None },
        UnitKind::Soldier => Look { body: (0.5, 0.8, 0.5), turret: None },
        UnitKind::LightTank => Look { body: (0.8, 0.35, 0.9), turret: Some((0.4, 0.2, 0.4)) },
        UnitKind::MediumTank => Look { body: (0.9, 0.45, 0.95), turret: Some((0.5, 0.25, 0.5)) },
        UnitKind::HeavyTank => Look { body: (0.95, 0.6, 0.98), turret: Some((0.7, 0.35, 0.7)) },
    }
}

/// World-space axis-aligned bounding box.
#[derive(Clone, Copy, Debug)]
pub struct Aabb {
    pub min: Vector3,
    pub max: Vector3,
}

impl Aabb {
    pub fn corners(self) -> [Vector3; 8] {
        let (mn, mx) = (self.min, self.max);
        [
            Vector3::new(mn.x, mn.y, mn.z),
            Vector3::new(mx.x, mn.y, mn.z),
            Vector3::new(mn.x, mx.y, mn.z),
            Vector3::new(mx.x, mx.y, mn.z),
            Vector3::new(mn.x, mn.y, mx.z),
            Vector3::new(mx.x, mn.y, mx.z),
            Vector3::new(mn.x, mx.y, mx.z),
            Vector3::new(mx.x, mx.y, mx.z),
        ]
    }
}

/// World-space bounding boxes matching the cubes drawn by `draw_unit_model`
/// (body, plus optional turret).
pub fn unit_bounds(kind: UnitKind, ground: Vector3) -> [Option<Aabb>; 2] {
    let l = look(kind);
    let (bw, bh, bd) = l.body;
    let body = Aabb {
        min: Vector3::new(ground.x - bw / 2.0, ground.y, ground.z - bd / 2.0),
        max: Vector3::new(ground.x + bw / 2.0, ground.y + bh, ground.z + bd / 2.0),
    };
    let turret = l.turret.map(|(tw, th, td)| Aabb {
        min: Vector3::new(ground.x - tw / 2.0, ground.y + bh, ground.z - td / 2.0),
        max: Vector3::new(ground.x + tw / 2.0, ground.y + bh + th, ground.z + td / 2.0),
    });
    [Some(body), turret]
}

/// Visual height of a unit, used to frame the portrait camera.
pub fn model_height(kind: UnitKind) -> f32 {
    let l = look(kind);
    l.body.1 + l.turret.map_or(0.0, |t| t.1)
}

/// Height at which selection projects a unit's center for tie-breaking.
pub fn visual_center(kind: UnitKind) -> f32 {
    model_height(kind) / 2.0
}

fn darken(c: Color) -> Color {
    Color::new(c.r / 2 + c.r / 4, c.g / 2 + c.g / 4, c.b / 2 + c.b / 4, c.a)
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
        let is_selected = selection.contains(e);
        let kind = world.kinds.get(e).copied().unwrap_or(UnitKind::MediumTank);
        let owner = world.owners.get(e).map(|o| o.0);
        let color = if is_selected { Color::GREEN } else { owner_color(world, e) };
        let ground = Vector3::new(at.x, 0.0, at.z);
        draw_unit_model(d3, kind, ground, color);
        if is_selected && hovered == owner.map(|o| (kind, o)) {
            draw_unit_outline(d3, kind, ground, Color::YELLOW);
        }
    }
}

/// Visual representation of a single unit kind. Reused by portraits and HUD previews.
pub fn draw_unit_model(d3: &mut impl RaylibDraw3D, kind: UnitKind, ground: Vector3, color: Color) {
    let l = look(kind);
    let (bw, bh, bd) = l.body;
    d3.draw_cube(Vector3::new(ground.x, ground.y + bh / 2.0, ground.z), bw, bh, bd, color);
    if let Some((tw, th, td)) = l.turret {
        d3.draw_cube(
            Vector3::new(ground.x, ground.y + bh + th / 2.0, ground.z),
            tw,
            th,
            td,
            darken(color),
        );
    }
}

/// Wireframe highlight slightly inflated around a unit's silhouette to avoid z-fighting.
fn draw_unit_outline(d3: &mut impl RaylibDraw3D, kind: UnitKind, ground: Vector3, color: Color) {
    const PAD: f32 = 0.08;
    let l = look(kind);
    let (bw, bh, bd) = l.body;
    d3.draw_cube_wires(
        Vector3::new(ground.x, ground.y + bh / 2.0, ground.z),
        bw + PAD,
        bh + PAD,
        bd + PAD,
        color,
    );
    if let Some((tw, th, td)) = l.turret {
        d3.draw_cube_wires(
            Vector3::new(ground.x, ground.y + bh + th / 2.0, ground.z),
            tw + PAD,
            th + PAD,
            td + PAD,
            color,
        );
    }
}

pub fn draw_paths(d3: &mut impl RaylibDraw3D, world: &World, alpha: f32, selection: &Selection) {
    let queue_color = Color::new(80, 210, 110, 255);
    for (e, path) in world.paths.iter() {
        if !selection.contains(e) {
            continue;
        }
        let at = render_position(world, e, alpha);
        let mut from = Vector3::new(at.x, 0.05, at.z);
        for wp in &path.waypoints[path.next.min(path.waypoints.len())..] {
            let to = Vector3::new(wp.x, 0.05, wp.z);
            d3.draw_line_3D(from, to, Color::YELLOW);
            from = to;
        }
        if let Some(queue) = world.move_queues.get(e) {
            for wp in &queue.0 {
                let to = Vector3::new(wp.x, 0.05, wp.z);
                d3.draw_line_3D(from, to, queue_color);
                d3.draw_cube(Vector3::new(wp.x, 0.08, wp.z), 0.2, 0.12, 0.2, queue_color);
                from = to;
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
        for wp in &path.waypoints[path.next.min(path.waypoints.len())..] {
            let to = Vector3::new(wp.x, 0.05, wp.z);
            d3.draw_line_3D(from, to, Color::YELLOW);
            from = to;
        }
        for wp in &group.queue {
            let to = Vector3::new(wp.x, 0.05, wp.z);
            d3.draw_line_3D(from, to, queue_color);
            d3.draw_cube(Vector3::new(wp.x, 0.08, wp.z), 0.2, 0.12, 0.2, queue_color);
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
