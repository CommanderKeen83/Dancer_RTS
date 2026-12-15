use sola_raylib::prelude::*;

use crate::selection::Selection;
use crate::sim::components::Position;
use crate::sim::defs::UnitKind;
use crate::sim::ecs::Entity;
use crate::sim::World;

/// Draws all units, interpolated between the last two sim ticks.
/// `alpha` is 0..1: how far we are into the current tick (computed in Application).
pub fn draw_units(d3: &mut impl RaylibDraw3D, world: &World, alpha: f32, selection: &Selection) {
    for (e, _) in world.positions.iter() {
        let at = render_position(world, e, alpha);
        let kind = world.kinds.get(e).copied().unwrap_or(UnitKind::Tank);
        let color = if selection.contains(e) { Color::GREEN } else { owner_color(world, e) };
        draw_unit_model(d3, kind, at, color);
    }
}

/// Visual representation of a single unit kind. Reused by portraits and HUD previews.
pub fn draw_unit_model(d3: &mut impl RaylibDraw3D, kind: UnitKind, at: Position, color: Color) {
    let size = visual_size(kind);
    d3.draw_cube(
        Vector3::new(at.x, size.y * 0.5, at.z),
        size.x,
        size.y,
        size.z,
        color,
    );
}

/// Visual center height for screen projection / selection picking.
pub fn unit_center_height(kind: UnitKind) -> f32 {
    visual_size(kind).y * 0.5
}

/// Visual height of a unit, used to frame the portrait camera.
pub fn model_height(kind: UnitKind) -> f32 {
    visual_size(kind).y
}

fn visual_size(kind: UnitKind) -> Vector3 {
    match kind {
        UnitKind::Scout => Vector3::new(0.65, 0.4, 0.65),
        UnitKind::Tank => Vector3::new(0.95, 0.85, 0.95),
    }
}

pub fn draw_paths(d3: &mut impl RaylibDraw3D, world: &World, alpha: f32, selection: &Selection) {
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
