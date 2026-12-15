use std::collections::HashSet;

use sola_raylib::prelude::*;

use crate::input::FrameInput;
use crate::render::{units::render_position, Renderer};
use crate::sim::{ecs::Entity, World};

const DRAG_THRESHOLD: f32 = 4.0;     // px; below this a drag counts as a click
const CLICK_PICK_RADIUS: f32 = 10.0; // px around the cursor for click-select

pub struct Selection {
    selected: HashSet<Entity>,
    drag_start: Option<Vector2>,
    mouse_now: Vector2,
}

impl Selection {
    pub fn new() -> Self {
        Self { selected: HashSet::new(), drag_start: None, mouse_now: Vector2::zero() }
    }

    pub fn contains(&self, e: Entity) -> bool {
        self.selected.contains(&e)
    }

    /// Selected entities in a stable order (use this when turning selection into commands).
    pub fn sorted(&self) -> Vec<Entity> {
        let mut v: Vec<Entity> = self.selected.iter().copied().collect();
        v.sort_by_key(|e| (e.index, e.generation));
        v
    }

    /// The rectangle to draw while dragging, as (min, max) in window pixels.
    pub fn drag_rect(&self) -> Option<(Vector2, Vector2)> {
        let start = self.drag_start?;
        let (min, max) = min_max(start, self.mouse_now);
        if max.x - min.x < DRAG_THRESHOLD && max.y - min.y < DRAG_THRESHOLD {
            return None;
        }
        Some((min, max))
    }

    pub fn update(&mut self, input: &FrameInput, world: &World, renderer: &Renderer, alpha: f32) {
        // forget units that died
        self.selected.retain(|e| world.entities.is_alive(*e));

        self.mouse_now = input.mouse_pos;
        if input.left_pressed {
            self.drag_start = Some(input.mouse_pos);
        }

        if input.left_released {
            if let Some(start) = self.drag_start.take() {
                let (mut min, mut max) = min_max(start, input.mouse_pos);
                if max.x - min.x < DRAG_THRESHOLD && max.y - min.y < DRAG_THRESHOLD {
                    // a click: pick whatever is near the cursor
                    let r = CLICK_PICK_RADIUS;
                    min = Vector2::new(input.mouse_pos.x - r, input.mouse_pos.y - r);
                    max = Vector2::new(input.mouse_pos.x + r, input.mouse_pos.y + r);
                }

                if !input.shift_down {
                    self.selected.clear();
                }
                for e in units_in_rect(world, renderer, input.window_size, alpha, min, max) {
                    self.selected.insert(e);
                }
            }
        }
    }
}

fn min_max(a: Vector2, b: Vector2) -> (Vector2, Vector2) {
    (Vector2::new(a.x.min(b.x), a.y.min(b.y)), Vector2::new(a.x.max(b.x), a.y.max(b.y)))
}

fn units_in_rect(
    world: &World,
    renderer: &Renderer,
    win: Vector2,
    alpha: f32,
    min: Vector2,
    max: Vector2,
) -> Vec<Entity> {
    let mut hits = Vec::new();
    for (e, _) in world.positions.iter() {
        let at = render_position(world, e, alpha);
        let Some(s) = renderer.world_to_window(Vector3::new(at.x, 0.5, at.z), win) else {
            continue;
        };
        if s.x >= min.x && s.x <= max.x && s.y >= min.y && s.y <= max.y {
            hits.push(e);
        }
    }
    hits
}
