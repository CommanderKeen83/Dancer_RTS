use std::collections::HashSet;

use sola_raylib::prelude::*;

use crate::config::LOCAL_PLAYER;
use crate::input::FrameInput;
use crate::render::{
    camera::GameCamera,
    units::{render_position, visual_center},
    world_to_window,
};
use crate::sim::{defs::UnitKind, ecs::Entity, World};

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

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.selected.len()
    }

    /// Keep only units of this group.
    pub fn narrow_to(&mut self, world: &World, kind: UnitKind, owner: u8) {
        self.selected.retain(|&e| is_group(world, e, kind, owner));
    }

    /// Drop units of this group.
    pub fn remove_group(&mut self, world: &World, kind: UnitKind, owner: u8) {
        self.selected.retain(|&e| !is_group(world, e, kind, owner));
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

    pub fn update(&mut self, input: &FrameInput, world: &World, camera: &GameCamera, alpha: f32) {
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
                for e in units_in_rect(world, camera, input.window_size, alpha, min, max) {
                    self.selected.insert(e);
                }
            }
        }
    }
}

fn is_group(world: &World, e: Entity, kind: UnitKind, owner: u8) -> bool {
    world.kinds.get(e) == Some(&kind) && world.owners.get(e).map(|o| o.0) == Some(owner)
}

fn min_max(a: Vector2, b: Vector2) -> (Vector2, Vector2) {
    (Vector2::new(a.x.min(b.x), a.y.min(b.y)), Vector2::new(a.x.max(b.x), a.y.max(b.y)))
}

fn units_in_rect(
    world: &World,
    camera: &GameCamera,
    win: Vector2,
    alpha: f32,
    min: Vector2,
    max: Vector2,
) -> Vec<Entity> {
    let mut hits = Vec::new();
    for (e, _) in world.positions.iter() {
        if world.owners.get(e).map(|o| o.0) != Some(LOCAL_PLAYER) {
            continue;
        }
        let at = render_position(world, e, alpha);
        let kind = world.kinds.get(e).copied().unwrap_or(UnitKind::MediumTank);
        let y = visual_center(kind);
        let Some(s) = world_to_window(camera, Vector3::new(at.x, y, at.z), win) else {
            continue;
        };
        if s.x >= min.x && s.x <= max.x && s.y >= min.y && s.y <= max.y {
            hits.push(e);
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{WINDOW_HEIGHT, WINDOW_WIDTH};
    use crate::sim::{commands::Command, components::Position, Sim};

    fn blank_input(mouse_pos: Vector2) -> FrameInput {
        FrameInput {
            mouse_pos,
            window_size: Vector2::new(WINDOW_WIDTH as f32, WINDOW_HEIGHT as f32),
            pan: Vector2::zero(),
            scroll: 0.0,
            left_pressed: false,
            left_down: false,
            left_released: false,
            right_pressed: false,
            shift_down: false,
            debug_damage_pressed: false,
        }
    }

    fn drag_select_all(sel: &mut Selection, world: &World, cam: &GameCamera) {
        let mut press = blank_input(Vector2::new(0.0, 0.0));
        press.left_pressed = true;
        sel.update(&press, world, cam, 0.0);

        let mut release = blank_input(Vector2::new(WINDOW_WIDTH as f32, WINDOW_HEIGHT as f32));
        release.left_released = true;
        sel.update(&release, world, cam, 0.0);
    }

    #[test]
    fn selection_box_filters_to_local_player_only() {
        let sim = Sim::new();
        let cam = GameCamera::new();
        let mut sel = Selection::new();

        drag_select_all(&mut sel, &sim.world, &cam);

        let expected = sim
            .world
            .owners
            .iter()
            .filter(|(_, o)| o.0 == LOCAL_PLAYER)
            .count();
        let picked = sel.sorted();
        assert_eq!(picked.len(), expected, "should select all local player units and no enemies");
        for e in picked {
            assert_eq!(sim.world.owners.get(e).unwrap().0, LOCAL_PLAYER);
        }
    }

    #[test]
    fn selection_drops_dead_units_after_cleanup() {
        let mut sim = Sim::new();
        let cam = GameCamera::new();
        let mut sel = Selection::new();

        drag_select_all(&mut sel, &sim.world, &cam);
        let victim = sel.sorted()[0];
        assert!(sel.contains(victim));

        sim.push_command(Command::DebugDamage { units: vec![victim], amount: 1000 });
        sim.tick();

        sel.update(&blank_input(Vector2::zero()), &sim.world, &cam, 0.0);
        assert!(!sel.contains(victim));
    }

    #[test]
    fn narrow_and_remove_group() {
        let mut w = World::new();
        let p = Position { x: -10.0, z: -8.0 };
        let s = w.spawn_unit(UnitKind::Scout, p, 0);
        let t = w.spawn_unit(UnitKind::MediumTank, p, 0);

        let mut sel = Selection::new();
        sel.selected.insert(s);
        sel.selected.insert(t);

        sel.narrow_to(&w, UnitKind::MediumTank, 0);
        assert!(sel.contains(t) && !sel.contains(s));

        sel.selected.insert(s);
        sel.remove_group(&w, UnitKind::MediumTank, 0);
        assert!(sel.contains(s) && !sel.contains(t));
    }
}
