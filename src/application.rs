use sola_raylib::prelude::*;
use crate::{
    config::*,
    input::FrameInput,
    render::{buildings::BuildPreview, Renderer},
    selection::{pick_any_unit_at, pick_enemy_at, Selection},
    sim::{
        commands::Command,
        components::Position,
        defs::{BuildingKind, MAX_UNIT_RADIUS},
        formation::selection_formation,
        Sim,
    },
    ui::{PendingOrder, Ui, UiAction},
};

pub struct Application {
    renderer: Renderer,   // drops first: frees GPU resources while the window still exists
    ui: Ui,
    selection: Selection,
    pending_order: Option<PendingOrder>,
    build_preview: Option<BuildPreview>,
    rally_preview: Option<Position>,
    order_queued_any: bool,
    sim: Sim,
    accumulator: f32,
    thread: RaylibThread,
    rl: RaylibHandle,     // drops last: closes the window
}

impl Application {
    pub fn new() -> Application {
        let (mut rl, thread) = sola_raylib::init()
            .size(WINDOW_WIDTH, WINDOW_HEIGHT)
            .title("My RTS")
            .vsync()
            .resizable()
            .build();

        rl.set_target_fps(144);

        let sim = Sim::new();
        let renderer = Renderer::new(&mut rl, &thread, &sim.world.map, sim.world.fog.local());

        Application {
            rl,
            thread,
            sim,
            renderer,
            ui: Ui::new(),
            pending_order: None,
            build_preview: None,
            rally_preview: None,
            order_queued_any: false,
            accumulator: 0.0,
            selection: Selection::new(),
        }
    }

    pub fn run(&mut self) {
        while !self.rl.window_should_close() {
            let dt = self.rl.get_frame_time().min(0.25);
            let mut input = self.handle_input();
            if let Some(action) = self.ui.handle_input(&mut input) {
                self.apply_ui_action(action);
            }
            self.handle_pending_order(&mut input);
            self.update(dt, &input);
            self.render();
        }
    }

    fn apply_ui_action(&mut self, action: UiAction) {
        match action {
            UiAction::SelectGroup { kind, owner, remove } => {
                let world = &self.sim.world;
                if remove {
                    self.selection.remove_group(world, kind, owner);
                } else {
                    self.selection.narrow_to(world, kind, owner);
                }
            }
            UiAction::Move => {
                if !self.selection.sorted().is_empty() {
                    self.pending_order = Some(PendingOrder::Move);
                    self.order_queued_any = false;
                }
            }
            UiAction::Attack => {
                if !self.selection.sorted().is_empty() {
                    self.pending_order = Some(PendingOrder::Attack);
                    self.order_queued_any = false;
                }
            }
            UiAction::CancelAttack => {
                let units = self.selection.sorted();
                if !units.is_empty() {
                    self.sim.push_command(Command::CancelAttack { units });
                    self.pending_order = None;
                    self.order_queued_any = false;
                }
            }
            UiAction::Patrol => {
                // Patrol targeting mode will be wired up separately.
            }
            UiAction::Anchor => {
                let units = self.selection.sorted();
                if !units.is_empty() {
                    self.sim.push_command(Command::Anchor { units });
                    self.pending_order = None;
                    self.order_queued_any = false;
                }
            }
            UiAction::Detach => {
                let units = self.selection.sorted();
                if !units.is_empty() {
                    self.sim.push_command(Command::Detach { units });
                    self.pending_order = None;
                    self.order_queued_any = false;
                }
            }
            UiAction::ToggleFormation(kind) => {
                let units = self.selection.sorted();
                if units.len() > 1 {
                    if selection_formation(&units, &self.sim.world) == Some(kind) {
                        self.sim.push_command(Command::ClearFormation { units });
                    } else {
                        self.sim.push_command(Command::SetFormation { units, kind });
                    }
                }
            }
            UiAction::Build(kind) => {
                self.pending_order = Some(PendingOrder::Build(kind));
                self.order_queued_any = false;
            }
            UiAction::Upgrade(upgrade) => {
                let units = self.selection.sorted();
                if !units.is_empty() {
                    self.sim.push_command(Command::UpgradeBuilding { units, upgrade });
                }
            }
            UiAction::RallyPoint => {
                if !self.selection.sorted().is_empty() {
                    self.pending_order = Some(PendingOrder::RallyPoint);
                    self.order_queued_any = false;
                }
            }
        }
    }

    fn compute_build_preview(
        &self,
        kind: BuildingKind,
        mouse_pos: Vector2,
        window_size: Vector2,
    ) -> Option<BuildPreview> {
        let ground = self.renderer.window_to_ground(mouse_pos, window_size, &self.sim.world.map)?;
        let (fw, fd) = kind.def().footprint;
        let origin = self
            .sim
            .world
            .map
            .snap_footprint_origin(Position { x: ground.x, z: ground.z }, fw, fd);
        let valid = self
            .sim
            .world
            .can_place_building(kind, origin, Some(LOCAL_PLAYER));
        Some(BuildPreview { kind, origin, valid })
    }

    fn compute_rally_preview(
        &self,
        mouse_pos: Vector2,
        window_size: Vector2,
    ) -> Option<Position> {
        let ground = self.renderer.window_to_ground(mouse_pos, window_size, &self.sim.world.map)?;
        let clamped = self
            .sim
            .world
            .map
            .clamp(Position { x: ground.x, z: ground.z }, MAX_UNIT_RADIUS);
        self.sim.world.map.nearest_passable(clamped)
    }

    /// Consumes map clicks while a command-card or build placement order is armed, before Selection sees them.
    /// Holding Shift queues multiple Move waypoints or places multiple buildings in a row.
    fn handle_pending_order(&mut self, input: &mut FrameInput) {
        let Some(order) = self.pending_order else {
            return;
        };

        // Right-click (or Escape) cancels targeting / placement mode without issuing an order
        if input.right_pressed || input.escape_pressed {
            self.pending_order = None;
            self.build_preview = None;
            self.rally_preview = None;
            self.order_queued_any = false;
            input.right_pressed = false;
            input.escape_pressed = false;
            return;
        }

        // Once the player has Shift-queued at least one waypoint/building, releasing Shift
        // finishes queuing and lets the context panel re-appear.
        if self.order_queued_any && !input.shift_down {
            self.pending_order = None;
            self.build_preview = None;
            self.rally_preview = None;
            self.order_queued_any = false;
            return;
        }

        if input.left_pressed {
            input.left_pressed = false; // never start a box-select / deselect while targeting/building
            let alpha = self.accumulator / TICK_DURATION;
            match order {
                PendingOrder::Build(kind) => {
                    if let Some(preview) =
                        self.compute_build_preview(kind, input.mouse_pos, input.window_size)
                    {
                        if preview.valid {
                            self.sim.push_command(Command::PlaceBuilding {
                                kind,
                                origin: preview.origin,
                                owner: LOCAL_PLAYER,
                            });
                            if input.shift_down {
                                self.order_queued_any = true;
                            } else {
                                self.pending_order = None;
                                self.build_preview = None;
                                self.order_queued_any = false;
                            }
                        }
                    }
                }
                PendingOrder::RallyPoint => {
                    let buildings = self.selection.sorted();
                    if buildings.is_empty() {
                        self.pending_order = None;
                        self.rally_preview = None;
                        self.order_queued_any = false;
                        return;
                    }
                    if let Some(target) =
                        self.compute_rally_preview(input.mouse_pos, input.window_size)
                    {
                        self.sim
                            .push_command(Command::SetRallyPoint { buildings, target });
                        self.pending_order = None;
                        self.rally_preview = None;
                        self.order_queued_any = false;
                    }
                }
                PendingOrder::Move => {
                    let units = self.selection.sorted();
                    if units.is_empty() {
                        self.pending_order = None;
                        self.order_queued_any = false;
                        return;
                    }
                    if let Some(p) = self.renderer.window_to_ground(
                        input.mouse_pos,
                        input.window_size,
                        &self.sim.world.map,
                    ) {
                        self.sim.push_command(Command::Move {
                            units,
                            target: Position { x: p.x, z: p.z },
                            append: input.shift_down,
                        });
                        if input.shift_down {
                            self.order_queued_any = true;
                        } else {
                            self.pending_order = None;
                            self.order_queued_any = false;
                        }
                    }
                }
                PendingOrder::Attack => {
                    let units = self.selection.sorted();
                    if units.is_empty() {
                        self.pending_order = None;
                        self.order_queued_any = false;
                        return;
                    }
                    if let Some(target) = pick_any_unit_at(
                        &self.sim.world,
                        &self.renderer.camera,
                        input.window_size,
                        alpha,
                        input.mouse_pos,
                    ) {
                        self.sim.push_command(Command::AttackUnit { units, target });
                        self.pending_order = None;
                        self.order_queued_any = false;
                    } else if let Some(p) = self.renderer.window_to_ground(
                        input.mouse_pos,
                        input.window_size,
                        &self.sim.world.map,
                    ) {
                        self.sim.push_command(Command::AttackGround {
                            units,
                            target: Position { x: p.x, z: p.z },
                        });
                        self.pending_order = None;
                        self.order_queued_any = false;
                    }
                }
            }
        }
    }

    fn handle_input(&self) -> FrameInput {
        let has_selection = !self.selection.is_empty();
        let pan = pan_direction(
            self.rl.is_key_down(KeyboardKey::KEY_W),
            self.rl.is_key_down(KeyboardKey::KEY_S),
            self.rl.is_key_down(KeyboardKey::KEY_A),
            self.rl.is_key_down(KeyboardKey::KEY_D),
            has_selection,
        );

        let build_keys = [
            KeyboardKey::KEY_ONE,
            KeyboardKey::KEY_TWO,
            KeyboardKey::KEY_THREE,
            KeyboardKey::KEY_FOUR,
            KeyboardKey::KEY_FIVE,
            KeyboardKey::KEY_SIX,
            KeyboardKey::KEY_SEVEN,
        ];

        FrameInput {
            mouse_pos: self.rl.get_mouse_position(),
            window_size: Vector2::new(
                self.rl.get_screen_width() as f32,
                self.rl.get_screen_height() as f32,
            ),
            pan,
            scroll: self.rl.get_mouse_wheel_move(),
            left_pressed: self.rl.is_mouse_button_pressed(MouseButton::MOUSE_BUTTON_LEFT),
            left_down: self.rl.is_mouse_button_down(MouseButton::MOUSE_BUTTON_LEFT),
            left_released: self.rl.is_mouse_button_released(MouseButton::MOUSE_BUTTON_LEFT),
            right_pressed: self.rl.is_mouse_button_pressed(MouseButton::MOUSE_BUTTON_RIGHT),
            shift_down: self.rl.is_key_down(KeyboardKey::KEY_LEFT_SHIFT)
                || self.rl.is_key_down(KeyboardKey::KEY_RIGHT_SHIFT),
            debug_damage_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_K),
            action_move_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_M),
            action_move_down: self.rl.is_key_down(KeyboardKey::KEY_M),
            action_attack_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_A),
            action_attack_down: self.rl.is_key_down(KeyboardKey::KEY_A),
            action_patrol_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_P),
            action_patrol_down: self.rl.is_key_down(KeyboardKey::KEY_P),
            action_anchor_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_E),
            action_anchor_down: self.rl.is_key_down(KeyboardKey::KEY_E),
            action_detach_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_R),
            action_detach_down: self.rl.is_key_down(KeyboardKey::KEY_R),
            action_upgrade_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_U),
            action_upgrade_down: self.rl.is_key_down(KeyboardKey::KEY_U),
            action_rally_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_Y),
            action_rally_down: self.rl.is_key_down(KeyboardKey::KEY_Y),
            build_hotkey_pressed: build_keys.iter().position(|&k| self.rl.is_key_pressed(k)),
            build_hotkey_down: build_keys.iter().position(|&k| self.rl.is_key_down(k)),
            escape_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_ESCAPE),
        }
    }

    fn update(&mut self, dt: f32, input: &FrameInput) {
        self.renderer.camera.update(dt, input, &self.sim.world.map);

        self.accumulator += dt;
        while self.accumulator >= TICK_DURATION {
            self.sim.tick();
            self.accumulator -= TICK_DURATION;
        }

        // after the ticks, so alpha matches what is about to be drawn
        let alpha = self.accumulator / TICK_DURATION;
        let ground_at_cursor = if input.left_pressed && self.pending_order.is_none() {
            self.renderer.window_to_ground(
                input.mouse_pos,
                input.window_size,
                &self.sim.world.map,
            )
        } else {
            None
        };
        if self.ui.update_map_hold(dt, input, ground_at_cursor, self.pending_order.is_some()) {
            self.selection.cancel_drag();
        }
        self.selection.update(input, &self.sim.world, &self.renderer.camera, alpha);

        let selected = self.selection.sorted();
        if selected.is_empty() && !matches!(self.pending_order, Some(PendingOrder::Build(_))) {
            self.pending_order = None;
            self.rally_preview = None;
            self.order_queued_any = false;
        }

        self.build_preview = match self.pending_order {
            Some(PendingOrder::Build(kind)) => {
                self.compute_build_preview(kind, input.mouse_pos, input.window_size)
            }
            _ => None,
        };
        self.rally_preview = match self.pending_order {
            Some(PendingOrder::RallyPoint) => {
                self.compute_rally_preview(input.mouse_pos, input.window_size)
            }
            _ => None,
        };
        self.ui.set_build_preview_valid(self.build_preview.map(|p| p.valid));
        self.ui.update(dt, &selected, &self.sim.world, false, self.pending_order);

        if input.right_pressed && !selected.is_empty() {
            let all_rally_buildings = selected.iter().all(|&e| {
                self.sim
                    .world
                    .buildings
                    .get(e)
                    .is_some_and(|b| b.kind.supports_rally_point())
            });
            if all_rally_buildings {
                if let Some(target) = self.compute_rally_preview(input.mouse_pos, input.window_size) {
                    self.sim.push_command(Command::SetRallyPoint {
                        buildings: selected.clone(),
                        target,
                    });
                }
            } else if let Some(enemy) = pick_enemy_at(
                &self.sim.world,
                &self.renderer.camera,
                input.window_size,
                alpha,
                input.mouse_pos,
            ) {
                self.sim.push_command(Command::AttackUnit {
                    units: selected.clone(),
                    target: enemy,
                });
            } else if let Some(p) = self.renderer.window_to_ground(
                input.mouse_pos,
                input.window_size,
                &self.sim.world.map,
            ) {
                self.sim.push_command(Command::Move {
                    units: selected.clone(),
                    target: Position { x: p.x, z: p.z },
                    append: input.shift_down,
                });
            }
        }

        if input.debug_damage_pressed && !selected.is_empty() {
            self.sim.push_command(Command::DebugDamage { units: selected, amount: 25 });
        }
    }

    fn render(&mut self) {
        let alpha = self.accumulator / TICK_DURATION;
        self.renderer.draw(
            &mut self.rl,
            &self.thread,
            &self.sim,
            alpha,
            &self.selection,
            &self.ui,
            self.build_preview,
            self.rally_preview,
        );
    }
}

/// Computes camera pan direction from WASD. When a unit or group is selected, `A` is
/// reserved for the Attack action hotkey instead of panning the camera left.
fn pan_direction(w: bool, s: bool, a: bool, d: bool, has_selection: bool) -> Vector2 {
    let mut pan = Vector2::zero();
    if w { pan.y -= 1.0; }
    if s { pan.y += 1.0; }
    if !has_selection && a { pan.x -= 1.0; }
    if d { pan.x += 1.0; }
    pan
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_a_pans_left_only_when_nothing_is_selected() {
        assert_eq!(pan_direction(false, false, true, false, false), Vector2::new(-1.0, 0.0));
        assert_eq!(pan_direction(false, false, true, false, true), Vector2::zero());
        // Other pan directions still work while units are selected
        assert_eq!(pan_direction(true, false, true, true, true), Vector2::new(1.0, -1.0));
        assert_eq!(pan_direction(false, true, false, false, true), Vector2::new(0.0, 1.0));
    }
}