use std::collections::HashSet;

use sola_raylib::prelude::*;

use crate::config::LOCAL_PLAYER;
use crate::input::FrameInput;
use crate::render::{
    buildings::{building_bounds, building_visual_center},
    camera::{GameCamera, PickRay},
    units::{render_facing, render_position, unit_bounds, visual_center, Obb},
    viewport_rect, viewport_scale, window_to_ray, window_to_texel_ray, world_to_window,
};
use crate::sim::{defs::EntityKind, ecs::Entity, World};

pub const DRAG_THRESHOLD: f32 = 6.0;         // px; below this a drag counts as a click
pub const DOUBLE_CLICK_TIME: f32 = 0.4;      // seconds between clicks to trigger double-click
const DOUBLE_CLICK_DIST: f32 = 12.0;         // px tolerance for overlapping same-kind entities
const CLICK_PICK_MARGIN_INTERNAL: f32 = 2.0; // low-res px around a unit's rendered bounds

#[derive(Clone, Copy)]
struct LastClick {
    entity: Entity,
    kind: EntityKind,
    pos: Vector2,
    elapsed: f32,
}

pub struct Selection {
    selected: HashSet<Entity>,
    drag_start: Option<Vector2>,
    press_hit: Option<Entity>,
    mouse_now: Vector2,
    last_click: Option<LastClick>,
}

impl Selection {
    pub fn new() -> Self {
        Self {
            selected: HashSet::new(),
            drag_start: None,
            press_hit: None,
            mouse_now: Vector2::zero(),
            last_click: None,
        }
    }

    pub fn contains(&self, e: Entity) -> bool {
        self.selected.contains(&e)
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.selected.len()
    }

    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    /// Keep only entities of this group.
    pub fn narrow_to(&mut self, world: &World, kind: EntityKind, owner: u8) {
        self.selected.retain(|&e| is_group(world, e, kind, owner));
        self.last_click = None;
    }

    /// Drop entities of this group.
    pub fn remove_group(&mut self, world: &World, kind: EntityKind, owner: u8) {
        self.selected.retain(|&e| !is_group(world, e, kind, owner));
        self.last_click = None;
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

    /// Cancel an in-progress mouse press/drag so releasing the button does not
    /// select, deselect, or box-select (e.g. when a long-press opens a context menu).
    pub fn cancel_drag(&mut self) {
        self.drag_start = None;
        self.press_hit = None;
        self.last_click = None;
    }

    pub fn update(
        &mut self,
        dt: f32,
        input: &FrameInput,
        world: &World,
        camera: &GameCamera,
        alpha: f32,
    ) {
        // forget units that died
        self.selected.retain(|e| world.entities.is_alive(*e));
        if self.press_hit.is_some_and(|e| !world.entities.is_alive(e)) {
            self.press_hit = None;
        }

        if let Some(last) = &mut self.last_click {
            last.elapsed += dt;
            if last.elapsed > DOUBLE_CLICK_TIME {
                self.last_click = None;
            }
        }
        if input.right_pressed {
            self.last_click = None;
        }

        self.mouse_now = input.mouse_pos;
        if input.left_pressed {
            self.drag_start = Some(input.mouse_pos);
            self.press_hit = pick_unit_at(world, camera, input.window_size, alpha, input.mouse_pos);
        }

        if input.left_released {
            if let Some(start) = self.drag_start.take() {
                let press_hit = self.press_hit.take();
                let (min, max) = min_max(start, input.mouse_pos);
                let is_click = max.x - min.x < DRAG_THRESHOLD && max.y - min.y < DRAG_THRESHOLD;

                if !input.shift_down {
                    self.selected.clear();
                }

                if is_click {
                    let hit = pick_unit_at(world, camera, input.window_size, alpha, input.mouse_pos)
                        .or_else(|| press_hit.filter(|&e| is_selectable(world, e)));
                    if let Some(e) = hit {
                        let kind = world.entity_kind(e);
                        let is_double_click = kind.is_some_and(|k| {
                            self.last_click.is_some_and(|last| {
                                last.elapsed <= DOUBLE_CLICK_TIME
                                    && last.kind == k
                                    && (last.entity == e
                                        || dist_sq(last.pos, input.mouse_pos)
                                            <= DOUBLE_CLICK_DIST * DOUBLE_CLICK_DIST)
                            })
                        });

                        if is_double_click {
                            self.last_click = None;
                            self.selected.insert(e);
                            if let Some(k) = kind {
                                for other in same_kind_in_viewport(
                                    world,
                                    camera,
                                    input.window_size,
                                    alpha,
                                    k,
                                ) {
                                    self.selected.insert(other);
                                }
                            }
                        } else {
                            self.selected.insert(e);
                            self.last_click = kind.map(|k| LastClick {
                                entity: e,
                                kind: k,
                                pos: input.mouse_pos,
                                elapsed: 0.0,
                            });
                        }
                    } else {
                        self.last_click = None;
                    }
                } else {
                    self.last_click = None;
                    for e in units_in_rect(world, camera, input.window_size, alpha, min, max) {
                        self.selected.insert(e);
                    }
                }
            } else {
                // Release without a tracked map press (e.g. click consumed by UI or cancelled)
                self.last_click = None;
            }
        }
    }
}

fn is_selectable(world: &World, e: Entity) -> bool {
    world.entities.is_alive(e) && world.owners.get(e).map(|o| o.0) == Some(LOCAL_PLAYER)
}

fn is_group(world: &World, e: Entity, kind: EntityKind, owner: u8) -> bool {
    world.entity_kind(e) == Some(kind) && world.owners.get(e).map(|o| o.0) == Some(owner)
}

fn entity_pick_geometry(world: &World, e: Entity, alpha: f32) -> Option<([Option<Obb>; 3], Vector3)> {
    let at = render_position(world, e, alpha);
    let ground_y = world.map.height_at(at.x, at.z);
    let ground = Vector3::new(at.x, ground_y, at.z);
    if let Some(&kind) = world.kinds.get(e) {
        let yaw = render_facing(world, e, alpha);
        let boxes = unit_bounds(kind, ground, yaw);
        let center = Vector3::new(at.x, ground_y + visual_center(kind), at.z);
        Some((boxes, center))
    } else if let Some(b) = world.buildings.get(e) {
        let boxes = [Some(building_bounds(b.kind, ground)), None, None];
        let center = Vector3::new(at.x, ground_y + building_visual_center(b.kind), at.z);
        Some((boxes, center))
    } else {
        None
    }
}

fn min_max(a: Vector2, b: Vector2) -> (Vector2, Vector2) {
    (Vector2::new(a.x.min(b.x), a.y.min(b.y)), Vector2::new(a.x.max(b.x), a.y.max(b.y)))
}

/// Picks the single best local-player unit or building under `mouse`:
/// 1. Direct 3D ray hit against model boxes, preferring the frontmost hit.
///    Tests the rendered low-res texel center first, then the exact cursor ray.
/// 2. If no direct hit, falls back to the nearest entity whose projected screen bounds lie within
///    a small screen-space margin (keeps small zoomed-out units easy to click).
fn pick_unit_at(
    world: &World,
    camera: &GameCamera,
    win: Vector2,
    alpha: f32,
    mouse: Vector2,
) -> Option<Entity> {
    pick_unit_matching(world, camera, win, alpha, mouse, |owner| owner == LOCAL_PLAYER)
}

/// Picks the single best local-player unit or building under `mouse`, for friendly right-click actions (e.g. mounting a Scout).
pub fn pick_friendly_at(
    world: &World,
    camera: &GameCamera,
    win: Vector2,
    alpha: f32,
    mouse: Vector2,
) -> Option<Entity> {
    pick_unit_at(world, camera, win, alpha, mouse)
}

/// Picks the single best enemy (non-local-player) unit or building under `mouse`, for right-click targeting.
pub fn pick_enemy_at(
    world: &World,
    camera: &GameCamera,
    win: Vector2,
    alpha: f32,
    mouse: Vector2,
) -> Option<Entity> {
    pick_unit_matching(world, camera, win, alpha, mouse, |owner| owner != LOCAL_PLAYER)
}

/// Picks the single best unit or building of any party under `mouse`, for explicit Attack command targeting.
pub fn pick_any_unit_at(
    world: &World,
    camera: &GameCamera,
    win: Vector2,
    alpha: f32,
    mouse: Vector2,
) -> Option<Entity> {
    pick_unit_matching(world, camera, win, alpha, mouse, |_| true)
}

fn pick_unit_matching(
    world: &World,
    camera: &GameCamera,
    win: Vector2,
    alpha: f32,
    mouse: Vector2,
    owner_matches: impl Fn(u8) -> bool + Copy,
) -> Option<Entity> {
    let texel_ray = window_to_texel_ray(camera, mouse, win)?;
    if let Some(e) = ray_pick_unit(world, alpha, texel_ray, owner_matches) {
        return Some(e);
    }
    if let Some(exact_ray) = window_to_ray(camera, mouse, win) {
        if let Some(e) = ray_pick_unit(world, alpha, exact_ray, owner_matches) {
            return Some(e);
        }
    }

    let margin = CLICK_PICK_MARGIN_INTERNAL * viewport_scale(win);
    let margin_sq = margin * margin;
    let mut best: Option<(Entity, f32, f32)> = None;

    for (e, _) in world.positions.iter() {
        if !world.is_unit_visible_to_local(e)
            || !world.owners.get(e).is_some_and(|o| owner_matches(o.0))
        {
            continue;
        }
        let Some((boxes, center)) = entity_pick_geometry(world, e, alpha) else {
            continue;
        };

        let mut min_dist_sq = f32::INFINITY;
        for b in boxes.into_iter().flatten() {
            if let Some((bmin, bmax)) = project_obb(camera, b, win) {
                min_dist_sq = min_dist_sq.min(point_to_rect_dist_sq(mouse, bmin, bmax));
            }
        }
        if min_dist_sq > margin_sq {
            continue;
        }

        let center_dist_sq = world_to_window(camera, center, win).map_or(f32::INFINITY, |c| {
            let dx = c.x - mouse.x;
            let dy = c.y - mouse.y;
            dx * dx + dy * dy
        });

        let better = match best {
            None => true,
            Some((_, best_d, best_c)) => {
                min_dist_sq < best_d - 1e-3
                    || ((min_dist_sq - best_d).abs() <= 1e-3 && center_dist_sq < best_c)
            }
        };
        if better {
            best = Some((e, min_dist_sq, center_dist_sq));
        }
    }

    best.map(|(e, _, _)| e)
}

fn ray_pick_unit(
    world: &World,
    alpha: f32,
    ray: PickRay,
    owner_matches: impl Fn(u8) -> bool,
) -> Option<Entity> {
    let mut best: Option<(Entity, f32)> = None;
    for (e, _) in world.positions.iter() {
        if !world.is_unit_visible_to_local(e)
            || !world.owners.get(e).is_some_and(|o| owner_matches(o.0))
        {
            continue;
        }
        let Some((boxes, _)) = entity_pick_geometry(world, e, alpha) else {
            continue;
        };
        for b in boxes.into_iter().flatten() {
            if let Some(t) = b.ray_hit(ray.origin, ray.dir) {
                if best.is_none_or(|(_, best_t)| t < best_t) {
                    best = Some((e, t));
                }
            }
        }
    }
    best.map(|(e, _)| e)
}

/// Projects all 8 corners of a 3D OBB to its tightest 2D screen-space bounding rect.
/// Returns `None` if any corner lies behind the camera.
fn project_obb(camera: &GameCamera, obb: Obb, win: Vector2) -> Option<(Vector2, Vector2)> {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for corner in obb.corners() {
        let s = world_to_window(camera, corner, win)?;
        min_x = min_x.min(s.x);
        min_y = min_y.min(s.y);
        max_x = max_x.max(s.x);
        max_y = max_y.max(s.y);
    }

    Some((Vector2::new(min_x, min_y), Vector2::new(max_x, max_y)))
}

fn dist_sq(a: Vector2, b: Vector2) -> f32 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    dx * dx + dy * dy
}

fn point_to_rect_dist_sq(p: Vector2, min: Vector2, max: Vector2) -> f32 {
    let dx = (min.x - p.x).max(0.0).max(p.x - max.x);
    let dy = (min.y - p.y).max(0.0).max(p.y - max.y);
    dx * dx + dy * dy
}

fn rects_overlap(a_min: Vector2, a_max: Vector2, b_min: Vector2, b_max: Vector2) -> bool {
    a_min.x <= b_max.x && a_max.x >= b_min.x && a_min.y <= b_max.y && a_max.y >= b_min.y
}

fn point_in_rect(p: Vector2, min: Vector2, max: Vector2) -> bool {
    p.x >= min.x && p.x <= max.x && p.y >= min.y && p.y <= max.y
}

/// True if any part of `e`'s rendered 3D pick bounds overlaps `[min, max]` in window pixels.
fn entity_visible_in_rect(
    world: &World,
    camera: &GameCamera,
    win: Vector2,
    alpha: f32,
    e: Entity,
    min: Vector2,
    max: Vector2,
) -> bool {
    let Some((boxes, center)) = entity_pick_geometry(world, e, alpha) else {
        return false;
    };
    let mut projected_any = false;
    for b in boxes.into_iter().flatten() {
        if let Some((bmin, bmax)) = project_obb(camera, b, win) {
            projected_any = true;
            if rects_overlap(min, max, bmin, bmax) {
                return true;
            }
        }
    }
    if !projected_any {
        if world_to_window(camera, center, win).is_some_and(|c| point_in_rect(c, min, max)) {
            return true;
        }
        for b in boxes.into_iter().flatten() {
            for corner in b.corners() {
                if world_to_window(camera, corner, win).is_some_and(|s| point_in_rect(s, min, max))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Returns all selectable local-player entities of `kind` currently visible inside the camera viewport.
fn same_kind_in_viewport(
    world: &World,
    camera: &GameCamera,
    win: Vector2,
    alpha: f32,
    kind: EntityKind,
) -> Vec<Entity> {
    if win.x <= 0.0 || win.y <= 0.0 {
        return Vec::new();
    }
    let (vp_min, vp_max) = viewport_rect(win);
    let mut hits = Vec::new();
    for (e, _) in world.positions.iter() {
        if !is_selectable(world, e) || !is_group(world, e, kind, LOCAL_PLAYER) {
            continue;
        }
        if entity_visible_in_rect(world, camera, win, alpha, e, vp_min, vp_max) {
            hits.push(e);
        }
    }
    hits
}

fn units_in_rect(
    world: &World,
    camera: &GameCamera,
    win: Vector2,
    alpha: f32,
    min: Vector2,
    max: Vector2,
) -> Vec<Entity> {
    let mut unit_hits = Vec::new();
    let mut building_hits = Vec::new();
    for (e, _) in world.positions.iter() {
        if world.owners.get(e).map(|o| o.0) != Some(LOCAL_PLAYER) {
            continue;
        }
        let Some((boxes, _)) = entity_pick_geometry(world, e, alpha) else {
            continue;
        };
        let overlaps = boxes
            .into_iter()
            .flatten()
            .filter_map(|b| project_obb(camera, b, win))
            .any(|(bmin, bmax)| rects_overlap(min, max, bmin, bmax));
        if overlaps {
            if world.buildings.get(e).is_some() {
                building_hits.push(e);
            } else {
                unit_hits.push(e);
            }
        }
    }
    if !unit_hits.is_empty() {
        unit_hits
    } else {
        building_hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{WINDOW_HEIGHT, WINDOW_WIDTH};
    use crate::sim::{commands::Command, components::Position, defs::UnitKind, Sim};

    fn win_size() -> Vector2 {
        Vector2::new(WINDOW_WIDTH as f32, WINDOW_HEIGHT as f32)
    }

    fn blank_input(mouse_pos: Vector2) -> FrameInput {
        FrameInput {
            mouse_pos,
            window_size: win_size(),
            ..FrameInput::default()
        }
    }

    fn click_at(sel: &mut Selection, world: &World, cam: &GameCamera, pos: Vector2) {
        click_at_timed(sel, world, cam, pos, 0.0, false, win_size());
    }

    fn click_at_timed(
        sel: &mut Selection,
        world: &World,
        cam: &GameCamera,
        pos: Vector2,
        dt_before: f32,
        shift: bool,
        win: Vector2,
    ) {
        let mut press = FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_pressed: true,
            left_down: true,
            shift_down: shift,
            ..FrameInput::default()
        };
        sel.update(dt_before, &press, world, cam, 0.0);

        press.left_pressed = false;
        press.left_down = false;
        press.left_released = true;
        sel.update(0.016, &press, world, cam, 0.0);
    }

    fn drag_select(sel: &mut Selection, world: &World, cam: &GameCamera, from: Vector2, to: Vector2) {
        let mut press = blank_input(from);
        press.left_pressed = true;
        sel.update(0.0, &press, world, cam, 0.0);

        let mut release = blank_input(to);
        release.left_released = true;
        sel.update(0.0, &release, world, cam, 0.0);
    }

    fn drag_select_all(sel: &mut Selection, world: &World, cam: &GameCamera) {
        drag_select(sel, world, cam, Vector2::new(0.0, 0.0), win_size());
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

        sel.update(0.0, &blank_input(Vector2::zero()), &sim.world, &cam, 0.0);
        assert!(!sel.contains(victim));
    }

    #[test]
    fn narrow_and_remove_group() {
        let mut w = World::new();
        let p = Position { x: -10.0, z: -8.0 };
        let s = w.spawn_unit(UnitKind::Scout, p, 0);
        let t = w.spawn_unit(UnitKind::Transporter, p, 0);

        let mut sel = Selection::new();
        sel.selected.insert(s);
        sel.selected.insert(t);

        sel.narrow_to(&w, EntityKind::Unit(UnitKind::Transporter), 0);
        assert!(sel.contains(t) && !sel.contains(s));

        sel.selected.insert(s);
        sel.remove_group(&w, EntityKind::Unit(UnitKind::Transporter), 0);
        assert!(sel.contains(s) && !sel.contains(t));
    }

    #[test]
    fn clicking_placed_building_selects_it() {
        use crate::sim::{defs::BuildingKind, map::TileCoord};

        let mut w = flat_world();
        let origin = TileCoord { x: 4, z: 4 };
        let tower = w
            .spawn_building(BuildingKind::ObservationTower, origin, LOCAL_PLAYER)
            .expect("tower spawns on flat grass");
        let pos = *w.positions.get(tower).unwrap();

        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(pos.x, 0.0, pos.z), 16.0);
        let px = world_to_window(&cam, Vector3::new(pos.x, 1.5, pos.z), win_size()).unwrap();

        let mut sel = Selection::new();
        click_at(&mut sel, &w, &cam, px);
        assert!(sel.contains(tower), "clicking on Observation Tower should select it");
    }

    fn flat_world() -> World {
        let mut w = World::new();
        w.map = crate::sim::map::generate::test_map();
        w
    }

    #[test]
    fn zoomed_in_click_hits_body_edges_and_turret() {
        let mut w = flat_world();
        let tank = w.spawn_unit(UnitKind::HeavyTank, Position { x: 0.0, z: 0.0 }, LOCAL_PLAYER);
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 8.0); // max zoom in

        let win = win_size();
        let center_px = world_to_window(&cam, Vector3::new(0.0, visual_center(UnitKind::HeavyTank), 0.0), win)
            .expect("center projects");

        // Points across the hull edge, front tracks, and turret top — all well beyond 10px from center
        let sample_points = [
            Vector3::new(-0.42, 0.15, 0.40), // front-left hull corner
            Vector3::new(0.42, 0.50, -0.40), // back-right hull top
            Vector3::new(0.0, 0.90, 0.0),    // top of turret
            Vector3::new(0.0, 0.05, 0.45),   // bottom front edge
        ];

        for pt in sample_points {
            let px = world_to_window(&cam, pt, win).expect("point projects");
            let dx = px.x - center_px.x;
            let dy = px.y - center_px.y;
            assert!(
                (dx * dx + dy * dy).sqrt() > 20.0,
                "test point should be well outside the old 10px center radius"
            );

            let mut sel = Selection::new();
            click_at(&mut sel, &w, &cam, px);
            assert!(sel.contains(tank), "clicking zoomed-in tank at {:?} (screen {:?}) should select it", pt, px);
        }

        // Clicking empty ground far from the tank should deselect
        let ground_px = world_to_window(&cam, Vector3::new(2.0, 0.0, 0.0), win).unwrap();
        let mut sel = Selection::new();
        sel.selected.insert(tank);
        click_at(&mut sel, &w, &cam, ground_px);
        assert!(!sel.contains(tank));
    }

    #[test]
    fn zoomed_in_overlapping_units_click_picks_frontmost_only() {
        let mut w = flat_world();
        // Camera looks north (-Z) from south (+Z), so larger Z is closer to the camera
        let back = w.spawn_unit(UnitKind::HeavyTank, Position { x: 0.0, z: -0.6 }, LOCAL_PLAYER);
        let front = w.spawn_unit(UnitKind::HeavyTank, Position { x: 0.0, z: 0.2 }, LOCAL_PLAYER);
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 8.0);

        let px = world_to_window(&cam, Vector3::new(0.0, 0.3, 0.2), win_size()).unwrap();
        let mut sel = Selection::new();
        click_at(&mut sel, &w, &cam, px);

        assert_eq!(sel.sorted(), vec![front], "click should pick only the frontmost unit");
        assert!(!sel.contains(back));
    }

    #[test]
    fn zoomed_out_click_has_screen_space_forgiveness() {
        let mut w = flat_world();
        let scout = w.spawn_unit(UnitKind::Scout, Position { x: 0.0, z: 0.0 }, LOCAL_PLAYER);
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 60.0); // max zoom out

        let center = world_to_window(&cam, Vector3::new(0.0, visual_center(UnitKind::Scout), 0.0), win_size())
            .unwrap();
        // Click 6px off center (outside the tiny 6.5px scout mesh, inside forgiveness margin)
        let near = Vector2::new(center.x + 6.0, center.y);
        let mut sel = Selection::new();
        click_at(&mut sel, &w, &cam, near);
        assert!(sel.contains(scout), "clicking slightly next to a zoomed-out scout should still select it");
    }

    #[test]
    fn click_selects_fast_moving_unit_that_leaves_cursor_before_release() {
        let mut w = flat_world();
        let scout = w.spawn_unit(UnitKind::Scout, Position { x: 0.0, z: 0.0 }, LOCAL_PLAYER);
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 8.0);

        let px = world_to_window(&cam, Vector3::new(0.0, 0.3, 0.0), win_size()).unwrap();
        let mut sel = Selection::new();

        // Press directly on the scout
        let mut press = blank_input(px);
        press.left_pressed = true;
        sel.update(0.0, &press, &w, &cam, 0.0);

        // Scout moves away before mouse release
        w.positions.insert(scout, Position { x: 1.5, z: 0.0 });
        w.prev_positions.remove(scout);

        let mut release = blank_input(px);
        release.left_released = true;
        sel.update(0.0, &release, &w, &cam, 0.0);

        assert!(sel.contains(scout), "unit clicked on press should stay selected if it moved before release");
    }

    #[test]
    fn drag_box_overlapping_zoomed_in_unit_edge_selects_it() {
        let mut w = flat_world();
        let tank = w.spawn_unit(UnitKind::HeavyTank, Position { x: 0.0, z: 0.0 }, LOCAL_PLAYER);
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 8.0);

        // Drag a small box over just the left edge of the zoomed-in tank (not enclosing its center)
        let edge_px = world_to_window(&cam, Vector3::new(-0.45, 0.25, 0.0), win_size()).unwrap();
        let mut sel = Selection::new();
        drag_select(
            &mut sel,
            &w,
            &cam,
            Vector2::new(edge_px.x - 15.0, edge_px.y - 10.0),
            Vector2::new(edge_px.x + 5.0, edge_px.y + 10.0),
        );

        assert!(sel.contains(tank), "dragging a box over part of a zoomed-in tank should select it");
    }

    #[test]
    fn zoomed_in_click_follows_rotated_tank_barrel() {
        use crate::sim::components::{Facing, PrevFacing};
        use std::f32::consts::FRAC_PI_2;

        let mut w = flat_world();
        let tank = w.spawn_unit(UnitKind::HeavyTank, Position { x: 0.0, z: 0.0 }, LOCAL_PLAYER);
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 8.0);
        let win = win_size();

        let east_tip = world_to_window(&cam, Vector3::new(1.18, 0.58, 0.0), win).unwrap();
        let west_tip = world_to_window(&cam, Vector3::new(-1.18, 0.58, 0.0), win).unwrap();

        // Facing East (+PI/2): barrel extends along +X out to 1.33
        w.facings.insert(tank, Facing(FRAC_PI_2));
        w.prev_facings.insert(tank, PrevFacing(Facing(FRAC_PI_2)));

        let mut sel = Selection::new();
        click_at(&mut sel, &w, &cam, east_tip);
        assert!(sel.contains(tank), "clicking East-facing barrel tip should select tank");

        let mut sel = Selection::new();
        click_at(&mut sel, &w, &cam, west_tip);
        assert!(!sel.contains(tank), "empty space behind East-facing tank should miss");

        // Rotate to face West (-PI/2): barrel now extends along -X out to -1.33
        w.facings.insert(tank, Facing(-FRAC_PI_2));
        w.prev_facings.insert(tank, PrevFacing(Facing(-FRAC_PI_2)));

        let mut sel = Selection::new();
        click_at(&mut sel, &w, &cam, west_tip);
        assert!(sel.contains(tank), "clicking West-facing barrel tip should select tank");

        let mut sel = Selection::new();
        click_at(&mut sel, &w, &cam, east_tip);
        assert!(!sel.contains(tank), "old East barrel position should miss after turning West");
    }

    #[test]
    fn pick_enemy_at_hits_enemy_and_ignores_friendly_unit() {
        let mut w = flat_world();
        let friendly = w.spawn_unit(UnitKind::Transporter, Position { x: -2.0, z: 0.0 }, LOCAL_PLAYER);
        let enemy = w.spawn_unit(UnitKind::HeavyTank, Position { x: 2.0, z: 0.0 }, 1);
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 16.0);
        let win = win_size();

        let enemy_px = world_to_window(&cam, Vector3::new(2.0, 0.4, 0.0), win).unwrap();
        let friendly_px = world_to_window(&cam, Vector3::new(-2.0, 0.3, 0.0), win).unwrap();

        assert_eq!(pick_enemy_at(&w, &cam, win, 0.0, enemy_px), Some(enemy));
        assert_eq!(pick_enemy_at(&w, &cam, win, 0.0, friendly_px), None);
        assert_eq!(pick_any_unit_at(&w, &cam, win, 0.0, enemy_px), Some(enemy));
        assert_eq!(pick_any_unit_at(&w, &cam, win, 0.0, friendly_px), Some(friendly));
        assert_ne!(friendly, enemy);
    }

    #[test]
    fn pick_unit_on_elevated_terrain() {
        let mut w = World::new();
        // Top of the bundled plateau (~6.0 units high)
        let pos = Position { x: 0.5, z: 12.5 };
        let h = w.map.height_at(pos.x, pos.z);
        assert!(h > 5.0);
        let tank = w.spawn_unit(UnitKind::HeavyTank, pos, LOCAL_PLAYER);
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(pos.x, h, pos.z), 12.0);
        let win = win_size();

        let px = world_to_window(&cam, Vector3::new(pos.x, h + 0.4, pos.z), win).unwrap();
        let mut sel = Selection::new();
        click_at(&mut sel, &w, &cam, px);
        assert!(sel.contains(tank), "clicking unit on 6-unit-high plateau should select it");
    }

    #[test]
    fn cancel_drag_preserves_selection_on_release() {
        let mut w = flat_world();
        let tank = w.spawn_unit(UnitKind::HeavyTank, Position { x: 0.0, z: 0.0 }, LOCAL_PLAYER);
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 16.0);
        let win = win_size();

        let empty_ground = world_to_window(&cam, Vector3::new(4.0, 0.0, 0.0), win).unwrap();
        let mut sel = Selection::new();
        sel.selected.insert(tank);

        let mut press = blank_input(empty_ground);
        press.left_pressed = true;
        press.left_down = true;
        sel.update(0.0, &press, &w, &cam, 0.0);

        // Long-press triggers context menu and cancels selection drag
        sel.cancel_drag();

        let mut release = blank_input(empty_ground);
        release.left_released = true;
        sel.update(0.0, &release, &w, &cam, 0.0);

        assert!(sel.contains(tank), "cancelled drag release must not clear existing selection");
        assert!(sel.drag_rect().is_none());
    }

    #[test]
    fn pick_enemy_ignores_enemies_hidden_in_fog_of_war() {
        let mut w = flat_world();
        let enemy = w.spawn_unit(UnitKind::HeavyTank, Position { x: 2.0, z: 0.0 }, 1);
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(2.0, 0.0, 0.0), 14.0);
        let win = win_size();
        let enemy_px = world_to_window(&cam, Vector3::new(2.0, 0.4, 0.0), win).unwrap();

        // Phase 1 (black fog): no local unit nearby -> enemy cannot be picked
        assert_eq!(pick_enemy_at(&w, &cam, win, 0.0, enemy_px), None);
        assert_eq!(pick_any_unit_at(&w, &cam, win, 0.0, enemy_px), None);

        // Visible: local unit enters range -> enemy CAN be picked
        let scout = w.spawn_unit(UnitKind::Scout, Position { x: -2.0, z: 0.0 }, LOCAL_PLAYER);
        assert_eq!(pick_enemy_at(&w, &cam, win, 0.0, enemy_px), Some(enemy));
        assert_eq!(pick_any_unit_at(&w, &cam, win, 0.0, enemy_px), Some(enemy));

        // Phase 2 (grey explored fog): scout leaves -> enemy cannot be picked again
        w.despawn(scout);
        crate::sim::systems::fog::update_fog(&mut w);
        assert_eq!(pick_enemy_at(&w, &cam, win, 0.0, enemy_px), None);
        assert_eq!(pick_any_unit_at(&w, &cam, win, 0.0, enemy_px), None);
    }

    #[test]
    fn double_click_unit_selects_all_same_kind_in_viewport_only() {
        let mut w = flat_world();
        let h1 = w.spawn_unit(UnitKind::HeavyTank, Position { x: -3.0, z: 0.0 }, LOCAL_PLAYER);
        let h2 = w.spawn_unit(UnitKind::HeavyTank, Position { x: 0.0, z: 1.0 }, LOCAL_PLAYER);
        let h3 = w.spawn_unit(UnitKind::HeavyTank, Position { x: 3.0, z: -1.0 }, LOCAL_PLAYER);
        let offscreen_h = w.spawn_unit(UnitKind::HeavyTank, Position { x: 20.0, z: 0.0 }, LOCAL_PLAYER);
        let light = w.spawn_unit(UnitKind::LightTank, Position { x: 1.5, z: 0.0 }, LOCAL_PLAYER);
        let enemy_h = w.spawn_unit(UnitKind::HeavyTank, Position { x: -1.5, z: 0.0 }, 1);

        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 16.0);
        let win = win_size();

        let h1_px = world_to_window(&cam, Vector3::new(-3.0, 0.4, 0.0), win).unwrap();
        let mut sel = Selection::new();

        // First click selects only h1
        click_at_timed(&mut sel, &w, &cam, h1_px, 0.0, false, win);
        assert_eq!(sel.sorted(), vec![h1]);

        // Second click within DOUBLE_CLICK_TIME selects all 3 visible friendly Heavy Tanks
        click_at_timed(&mut sel, &w, &cam, h1_px, 0.15, false, win);
        assert!(sel.contains(h1));
        assert!(sel.contains(h2));
        assert!(sel.contains(h3));
        assert!(!sel.contains(offscreen_h), "off-screen Heavy Tank must not be selected");
        assert!(!sel.contains(light), "different unit kind must not be selected");
        assert!(!sel.contains(enemy_h), "enemy Heavy Tank must not be selected");
        assert_eq!(sel.len(), 3);
    }

    #[test]
    fn double_click_structure_selects_all_same_building_kind_in_viewport() {
        use crate::sim::{
            defs::BuildingKind,
            fog::FogOfWar,
            map::{terrain::TerrainKind, Map, TileCoord},
        };

        let mut w = World::new();
        w.map = Map::from_tiles(32, 32, vec![TerrainKind::Grass; 32 * 32]);
        w.fog = FogOfWar::new(&w.map);
        w.export_zones.clear();
        // 32x32 flat grass map covering [-16, 16] on X and Z.
        // Place two Barracks inside the camera view, one Barracks far outside, one Factory inside,
        // one enemy Barracks inside, and a friendly HeavyTank inside.
        let b1 = w
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 12, z: 14 }, LOCAL_PLAYER)
            .expect("b1 spawns");
        let b2 = w
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 17, z: 14 }, LOCAL_PLAYER)
            .expect("b2 spawns");
        let offscreen_b = w
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 1, z: 1 }, LOCAL_PLAYER)
            .expect("offscreen_b spawns");
        let factory = w
            .spawn_building(BuildingKind::Factory, TileCoord { x: 14, z: 18 }, LOCAL_PLAYER)
            .expect("factory spawns");
        let enemy_b = w
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 19, z: 18 }, 1)
            .expect("enemy_b spawns");
        let tank = w.spawn_unit(UnitKind::HeavyTank, Position { x: 0.0, z: 0.0 }, LOCAL_PLAYER);

        let b1_pos = *w.positions.get(b1).unwrap();
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 16.0);
        let win = win_size();

        let b1_px = world_to_window(&cam, Vector3::new(b1_pos.x, 0.6, b1_pos.z), win).unwrap();
        let mut sel = Selection::new();

        click_at_timed(&mut sel, &w, &cam, b1_px, 0.0, false, win);
        assert_eq!(sel.sorted(), vec![b1]);

        click_at_timed(&mut sel, &w, &cam, b1_px, 0.15, false, win);
        assert!(sel.contains(b1));
        assert!(sel.contains(b2));
        assert!(!sel.contains(offscreen_b), "off-screen Barracks must not be selected");
        assert!(!sel.contains(factory), "different structure kind must not be selected");
        assert!(!sel.contains(enemy_b), "enemy structure must not be selected");
        assert!(!sel.contains(tank), "units must not be selected when double-clicking a building");
        assert_eq!(sel.len(), 2);
    }

    #[test]
    fn double_click_excludes_entities_in_letterbox_bars() {
        let mut w = flat_world();
        // Ultrawide window: 1920x720 -> scale 2, dest_rect X in [320, 1600]; [0..320) & (1600..1920] are black bars.
        let win = Vector2::new(1920.0, 720.0);
        let (vp_min, vp_max) = viewport_rect(win);
        assert!(vp_min.x > 0.0 && vp_max.x < win.x);

        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 16.0);

        let visible = w.spawn_unit(UnitKind::HeavyTank, Position { x: 0.0, z: 0.0 }, LOCAL_PLAYER);
        // Place a second tank just past the right edge of the camera frustum so it projects into the right letterbox bar
        let in_letterbox = w.spawn_unit(UnitKind::HeavyTank, Position { x: 14.0, z: 0.0 }, LOCAL_PLAYER);
        let lb_px = world_to_window(&cam, Vector3::new(14.0, 0.4, 0.0), win).unwrap();
        assert!(lb_px.x > vp_max.x && lb_px.x < win.x, "expected tank to project into right letterbox bar, got {:?}", lb_px);

        let vis_px = world_to_window(&cam, Vector3::new(0.0, 0.4, 0.0), win).unwrap();
        let mut sel = Selection::new();
        click_at_timed(&mut sel, &w, &cam, vis_px, 0.0, false, win);
        click_at_timed(&mut sel, &w, &cam, vis_px, 0.15, false, win);

        assert!(sel.contains(visible));
        assert!(!sel.contains(in_letterbox), "tank projecting into letterbox bar is not visible in viewport");
    }

    #[test]
    fn double_click_requires_time_window_and_same_target() {
        let mut w = flat_world();
        let h1 = w.spawn_unit(UnitKind::HeavyTank, Position { x: -3.0, z: 0.0 }, LOCAL_PLAYER);
        let h2 = w.spawn_unit(UnitKind::HeavyTank, Position { x: 3.0, z: 0.0 }, LOCAL_PLAYER);
        let h3 = w.spawn_unit(UnitKind::HeavyTank, Position { x: 0.0, z: 2.0 }, LOCAL_PLAYER);
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 16.0);
        let win = win_size();

        let h1_px = world_to_window(&cam, Vector3::new(-3.0, 0.4, 0.0), win).unwrap();
        let h2_px = world_to_window(&cam, Vector3::new(3.0, 0.4, 0.0), win).unwrap();

        // Slow second click beyond DOUBLE_CLICK_TIME -> single selection only
        let mut sel = Selection::new();
        click_at_timed(&mut sel, &w, &cam, h1_px, 0.0, false, win);
        click_at_timed(&mut sel, &w, &cam, h1_px, DOUBLE_CLICK_TIME + 0.1, false, win);
        assert_eq!(sel.sorted(), vec![h1], "slow second click must not double-click select all");

        // Quickly clicking a different distant tank of the same kind -> switches to h2, not all 3
        let mut sel = Selection::new();
        click_at_timed(&mut sel, &w, &cam, h1_px, 0.0, false, win);
        click_at_timed(&mut sel, &w, &cam, h2_px, 0.1, false, win);
        assert_eq!(sel.sorted(), vec![h2], "clicking two different distant tanks should not trigger double-click");
        assert!(!sel.contains(h3));

        // Right-clicking between two clicks on h1 cancels the double-click
        let mut sel = Selection::new();
        click_at_timed(&mut sel, &w, &cam, h1_px, 0.0, false, win);
        let mut rclick = blank_input(h1_px);
        rclick.right_pressed = true;
        sel.update(0.05, &rclick, &w, &cam, 0.0);
        click_at_timed(&mut sel, &w, &cam, h1_px, 0.05, false, win);
        assert_eq!(sel.sorted(), vec![h1], "right-click between left clicks must reset double-click state");
    }

    #[test]
    fn shift_double_click_adds_all_visible_same_kind_to_existing_selection() {
        let mut w = flat_world();
        let scout = w.spawn_unit(UnitKind::Scout, Position { x: -4.0, z: 0.0 }, LOCAL_PLAYER);
        let h1 = w.spawn_unit(UnitKind::HeavyTank, Position { x: 0.0, z: 0.0 }, LOCAL_PLAYER);
        let h2 = w.spawn_unit(UnitKind::HeavyTank, Position { x: 3.0, z: 0.0 }, LOCAL_PLAYER);
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 16.0);
        let win = win_size();

        let scout_px = world_to_window(&cam, Vector3::new(-4.0, 0.3, 0.0), win).unwrap();
        let h1_px = world_to_window(&cam, Vector3::new(0.0, 0.4, 0.0), win).unwrap();

        let mut sel = Selection::new();
        click_at_timed(&mut sel, &w, &cam, scout_px, 0.0, false, win);
        assert_eq!(sel.sorted(), vec![scout]);

        // Shift + double-click h1 adds both Heavy Tanks while keeping scout selected
        click_at_timed(&mut sel, &w, &cam, h1_px, 0.1, true, win);
        click_at_timed(&mut sel, &w, &cam, h1_px, 0.1, true, win);
        assert!(sel.contains(scout));
        assert!(sel.contains(h1));
        assert!(sel.contains(h2));
        assert_eq!(sel.len(), 3);
    }

    #[test]
    fn double_click_tracks_moving_unit_beyond_pixel_tolerance() {
        let mut w = flat_world();
        let s1 = w.spawn_unit(UnitKind::Scout, Position { x: 0.0, z: 0.0 }, LOCAL_PLAYER);
        let s2 = w.spawn_unit(UnitKind::Scout, Position { x: 4.0, z: 0.0 }, LOCAL_PLAYER);
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::new(0.0, 0.0, 0.0), 12.0);
        let win = win_size();

        let px1 = world_to_window(&cam, Vector3::new(0.0, 0.3, 0.0), win).unwrap();
        let mut sel = Selection::new();
        click_at_timed(&mut sel, &w, &cam, px1, 0.0, false, win);

        // Scout moves significantly before the second click
        w.positions.insert(s1, Position { x: 1.5, z: 0.0 });
        w.prev_positions.remove(s1);
        let px2 = world_to_window(&cam, Vector3::new(1.5, 0.3, 0.0), win).unwrap();
        assert!(dist_sq(px1, px2).sqrt() > DOUBLE_CLICK_DIST);

        click_at_timed(&mut sel, &w, &cam, px2, 0.15, false, win);
        assert!(sel.contains(s1) && sel.contains(s2));
        assert_eq!(sel.len(), 2);
    }
}
