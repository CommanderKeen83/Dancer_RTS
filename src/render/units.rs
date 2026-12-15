use sola_raylib::prelude::*;

use crate::selection::Selection;
use crate::sim::components::Position;
use crate::sim::ecs::Entity;
use crate::sim::World;

/// Draws all units, interpolated between the last two sim ticks.
/// `alpha` is 0..1: how far we are into the current tick (computed in Application).
pub fn draw_units(d3: &mut impl RaylibDraw3D, world: &World, alpha: f32, selection: &Selection) {
    for (e, _) in world.positions.iter() {
        let at = render_position(world, e, alpha);
        let color = if selection.contains(e) { Color::GREEN } else { owner_color(world, e) };
        d3.draw_cube(Vector3::new(at.x, 0.5, at.z), 1.0, 1.0, 1.0, color);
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

fn owner_color(world: &World, e: Entity) -> Color {
    match world.owners.get(e).map(|o| o.0) {
        Some(0) => Color::ORANGE,
        Some(1) => Color::SKYBLUE,
        _ => Color::LIGHTGRAY,
    }
}
