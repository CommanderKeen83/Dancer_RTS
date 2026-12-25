use sola_raylib::prelude::*;
use crate::{
    config::*,
    input::FrameInput,
    menu::{AppScreen, MainMenu, MenuAction, MenuInput},
    render::{
        buildings::BuildPreview,
        camera::{FollowTarget, GameCamera},
        units::render_position,
        Renderer,
    },
    selection::{pick_any_unit_at, pick_enemy_at, pick_friendly_at, Selection},
    sim::{
        ai::{apply_ai_difficulty, AiController, AiDifficulty, AI_PLAYER},
        commands::Command,
        components::Position,
        defs::{BuildingKind, UnitKind, MAX_UNIT_RADIUS},
        ecs::Entity,
        formation::selection_formation,
        Sim, World,
    },
    ui::{PendingOrder, Ui, UiAction},
};

pub struct Application {
    renderer: Renderer,   // drops first: frees GPU resources while the window still exists
    ui: Ui,
    menu: MainMenu,
    screen: AppScreen,
    has_active_game: bool,
    difficulty: AiDifficulty,
    should_exit: bool,
    selection: Selection,
    pending_order: Option<PendingOrder>,
    build_preview: Option<BuildPreview>,
    rally_preview: Option<Position>,
    order_queued_any: bool,
    sim: Sim,
    ai: AiController,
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

        // Disable Raylib's default ESC-to-close so ESC returns from gameplay to the Main Menu.
        rl.set_exit_key(None);
        rl.set_target_fps(144);

        let difficulty = AiDifficulty::Normal;
        let mut sim = Sim::new();
        let ai = AiController::new(AI_PLAYER, difficulty);
        apply_ai_difficulty(&mut sim.world, &ai);
        let renderer = Renderer::new(&mut rl, &thread, &sim.world.map, sim.world.fog.local());

        Application {
            rl,
            thread,
            sim,
            ai,
            renderer,
            ui: Ui::new(),
            menu: MainMenu::new(),
            screen: AppScreen::MainMenu,
            has_active_game: false,
            difficulty,
            should_exit: false,
            pending_order: None,
            build_preview: None,
            rally_preview: None,
            order_queued_any: false,
            accumulator: 0.0,
            selection: Selection::new(),
        }
    }

    pub fn run(&mut self) {
        while !self.rl.window_should_close() && !self.should_exit {
            let dt = self.rl.get_frame_time().min(0.25);
            match self.screen {
                AppScreen::MainMenu => {
                    let menu_input = self.handle_menu_input();
                    if let Some(action) =
                        self.menu
                            .handle_input(&menu_input, self.has_active_game, self.difficulty)
                    {
                        self.apply_menu_action(action);
                    }
                    if !self.should_exit {
                        match self.screen {
                            AppScreen::MainMenu => self.renderer.draw_main_menu(
                                &mut self.rl,
                                &self.thread,
                                &self.menu,
                                self.has_active_game,
                                self.difficulty,
                            ),
                            AppScreen::InGame => self.render(),
                        }
                    }
                }
                AppScreen::InGame => {
                    let mut input = self.handle_input();
                    if let Some(action) = self.ui.handle_input_timed(dt, &mut input) {
                        self.apply_ui_action(action);
                    }
                    self.handle_pending_order(&mut input);
                    if input.escape_pressed {
                        self.return_to_main_menu();
                        continue;
                    }
                    self.update(dt, &input);
                    self.render();
                }
            }
        }
    }

    fn handle_menu_input(&self) -> MenuInput {
        MenuInput {
            mouse_pos: self.rl.get_mouse_position(),
            window_size: Vector2::new(
                self.rl.get_screen_width() as f32,
                self.rl.get_screen_height() as f32,
            ),
            left_pressed: self.rl.is_mouse_button_pressed(MouseButton::MOUSE_BUTTON_LEFT),
            up_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_UP)
                || self.rl.is_key_pressed(KeyboardKey::KEY_W),
            down_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_DOWN)
                || self.rl.is_key_pressed(KeyboardKey::KEY_S),
            left_key_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_LEFT)
                || self.rl.is_key_pressed(KeyboardKey::KEY_A),
            right_key_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_RIGHT)
                || self.rl.is_key_pressed(KeyboardKey::KEY_D),
            confirm_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_ENTER)
                || self.rl.is_key_pressed(KeyboardKey::KEY_SPACE),
            escape_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_ESCAPE),
        }
    }

    fn apply_menu_action(&mut self, action: MenuAction) {
        match action {
            MenuAction::NewGame => self.start_new_game(),
            MenuAction::Continue => {
                if self.has_active_game {
                    self.screen = AppScreen::InGame;
                }
            }
            MenuAction::SetDifficulty(difficulty) => {
                self.difficulty = difficulty;
                self.ai.set_difficulty(difficulty);
                if self.has_active_game {
                    apply_ai_difficulty(&mut self.sim.world, &self.ai);
                }
            }
            MenuAction::ToggleFullscreen => {
                self.rl.toggle_fullscreen();
            }
            MenuAction::Exit => {
                self.should_exit = true;
            }
        }
    }

    fn start_new_game(&mut self) {
        let mut sim = Sim::new();
        let ai = AiController::new(AI_PLAYER, self.difficulty);
        apply_ai_difficulty(&mut sim.world, &ai);
        self.renderer.reset_for_new_game(sim.world.fog.local());
        self.sim = sim;
        self.ai = ai;
        self.ui = Ui::new();
        self.selection = Selection::new();
        self.pending_order = None;
        self.build_preview = None;
        self.rally_preview = None;
        self.order_queued_any = false;
        self.accumulator = 0.0;
        self.has_active_game = true;
        self.screen = AppScreen::InGame;
    }

    fn return_to_main_menu(&mut self) {
        self.selection.cancel_drag();
        self.screen = AppScreen::MainMenu;
        self.menu.on_open(self.has_active_game);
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
                    self.sim.push_command(Command::CancelAttack { units: units.clone() });
                    self.sim.push_command(Command::SetAutoAttack { units, enabled: false });
                    self.pending_order = None;
                    self.order_queued_any = false;
                }
            }
            UiAction::EnableAutoAttack => {
                let units = self.selection.sorted();
                if !units.is_empty() {
                    self.sim.push_command(Command::SetAutoAttack { units, enabled: true });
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
            UiAction::ProduceUnit(kind) => {
                let buildings = self.selection.sorted();
                if !buildings.is_empty() {
                    self.sim.push_command(Command::ProduceUnit { buildings, kind });
                }
            }
            UiAction::Extract => {
                let units = self.selection.sorted();
                if !units.is_empty() {
                    self.sim.push_command(Command::Extract { units });
                    self.pending_order = None;
                    self.order_queued_any = false;
                }
            }
            UiAction::Dismount => {
                let units = self.selection.sorted();
                if !units.is_empty() {
                    self.sim.push_command(Command::DismountScout { units });
                    self.pending_order = None;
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
            action_extract_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_G),
            action_extract_down: self.rl.is_key_down(KeyboardKey::KEY_G),
            action_dismount_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_F),
            action_dismount_down: self.rl.is_key_down(KeyboardKey::KEY_F),
            build_hotkey_pressed: build_keys.iter().position(|&k| self.rl.is_key_pressed(k)),
            build_hotkey_down: build_keys.iter().position(|&k| self.rl.is_key_down(k)),
            escape_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_ESCAPE),
        }
    }

    fn update(&mut self, dt: f32, input: &FrameInput) {
        self.accumulator += dt;
        while self.accumulator >= TICK_DURATION {
            for cmd in self.ai.update(&self.sim.world, self.sim.tick_count) {
                self.sim.push_command(cmd);
            }
            self.sim.tick();
            self.accumulator -= TICK_DURATION;
        }

        // after the ticks, so alpha matches what is about to be drawn
        let alpha = self.accumulator / TICK_DURATION;
        let follow_target = if input.left_down || self.pending_order.is_some() {
            None
        } else {
            selected_units_follow_target(&self.selection, &self.sim.world, &self.renderer.camera, alpha)
        };
        self.renderer
            .camera
            .update(dt, input, &self.sim.world.map, follow_target);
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
        self.selection.update(dt, input, &self.sim.world, &self.renderer.camera, alpha);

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
            } else if let Some(vehicle) = pick_friendly_at(
                &self.sim.world,
                &self.renderer.camera,
                input.window_size,
                alpha,
                input.mouse_pos,
            )
            .filter(|&e| {
                self.sim.world.is_vehicle_accepting_soldiers(e, LOCAL_PLAYER)
                    && selected
                        .iter()
                        .any(|&u| self.sim.world.kinds.get(u) == Some(&UnitKind::Soldier))
            }) {
                let (soldiers, others): (Vec<Entity>, Vec<Entity>) = selected
                    .iter()
                    .copied()
                    .partition(|&u| self.sim.world.kinds.get(u) == Some(&UnitKind::Soldier));
                self.sim.push_command(Command::MountScout { units: soldiers, scout: vehicle });
                if !others.is_empty() {
                    if let Some(&vehicle_pos) = self.sim.world.positions.get(vehicle) {
                        self.sim.push_command(Command::Move {
                            units: others,
                            target: vehicle_pos,
                            append: input.shift_down,
                        });
                    }
                }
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

/// Walks along `start -> waypoints` up to the directional look-ahead distance allowed by `camera`.
/// Returns `(lead_offset, advance_dir)` where `lead_offset` is the world XZ offset ahead of
/// `start` (clamped at the final destination so the camera never looks past where the unit stops),
/// and `advance_dir` is the unit XZ direction of advancement (zero once the look-ahead reaches
/// the destination).
fn walk_route_ahead(
    start: Position,
    waypoints: impl Iterator<Item = Position>,
    camera: &GameCamera,
) -> (Vector2, Vector2) {
    let max_budget = camera.max_look_ahead_distance();
    if max_budget <= 1e-4 {
        return (Vector2::zero(), Vector2::zero());
    }

    let mut cur = start;
    let mut remaining = max_budget;
    let mut seg_dir = Vector2::zero();
    let mut reached_end = true;

    for wp in waypoints {
        let dx = wp.x - cur.x;
        let dz = wp.z - cur.z;
        let seg_len = dx.hypot(dz);
        if seg_len <= 1e-5 {
            continue;
        }
        seg_dir = Vector2::new(dx / seg_len, dz / seg_len);
        if seg_len >= remaining {
            cur = Position {
                x: cur.x + seg_dir.x * remaining,
                z: cur.z + seg_dir.y * remaining,
            };
            reached_end = false;
            break;
        }
        cur = wp;
        remaining -= seg_len;
    }

    let mut ox = cur.x - start.x;
    let mut oz = cur.z - start.z;
    let offset_len = ox.hypot(oz);
    if offset_len <= 1e-5 {
        return (Vector2::zero(), Vector2::zero());
    }

    let dir_limit = camera.look_ahead_distance(ox, oz);
    if offset_len > dir_limit {
        let scale = dir_limit / offset_len;
        ox *= scale;
        oz *= scale;
        reached_end = false;
    }

    let advance_dir = if reached_end { Vector2::zero() } else { seg_dir };
    (Vector2::new(ox, oz), advance_dir)
}

/// Computes the anticipatory camera target for a single alive mobile unit `e`:
/// looks ahead along its planned route (path / move target / formation route) toward its
/// destination so the player sees the area the unit is heading into.
fn unit_follow_target(
    world: &World,
    e: Entity,
    camera: &GameCamera,
    alpha: f32,
) -> FollowTarget {
    let pos = render_position(world, e, alpha);
    let max_speed = world.speeds.get(e).map_or(0.0, |s| s.0);
    let actual_speed = match (world.positions.get(e), world.prev_positions.get(e)) {
        (Some(cur), Some(prev)) => {
            ((cur.x - prev.0.x).hypot(cur.z - prev.0.z) / TICK_DURATION).min(max_speed)
        }
        _ => 0.0,
    };

    // 1. Individual route (Move / Attack-chase / queued waypoints)
    if world.paths.get(e).is_some() || world.move_targets.get(e).is_some() {
        let queued = world
            .move_queues
            .get(e)
            .into_iter()
            .flat_map(|q| q.0.iter().copied());
        let (lead, dir) = if let Some(path) = world.paths.get(e) {
            let route = path.waypoints[path.next..].iter().copied().chain(queued);
            walk_route_ahead(pos, route, camera)
        } else {
            let mt = world.move_targets.get(e).unwrap().0;
            let route = std::iter::once(mt).chain(queued);
            walk_route_ahead(pos, route, camera)
        };
        return FollowTarget {
            pos: Vector2::new(pos.x + lead.x, pos.z + lead.y),
            vel: Vector2::new(dir.x * actual_speed, dir.y * actual_speed),
        };
    }

    // 2. Formation march route
    if let Some(group) = world
        .formation_members
        .get(e)
        .and_then(|fid| world.formations.get(fid))
    {
        if group.path.is_some() || group.target.is_some() {
            let anchor = Position {
                x: group.prev_anchor.x + (group.anchor.x - group.prev_anchor.x) * alpha,
                z: group.prev_anchor.z + (group.anchor.z - group.prev_anchor.z) * alpha,
            };
            let queued = group.queue.iter().copied();
            let (lead, dir) = if let Some(path) = &group.path {
                let route = path.waypoints[path.next..].iter().copied().chain(queued);
                walk_route_ahead(anchor, route, camera)
            } else {
                let mt = group.target.unwrap();
                let route = std::iter::once(mt).chain(queued);
                walk_route_ahead(anchor, route, camera)
            };
            let form_speed = ((group.anchor.x - group.prev_anchor.x)
                .hypot(group.anchor.z - group.prev_anchor.z)
                / TICK_DURATION)
                .min(max_speed);
            return FollowTarget {
                pos: Vector2::new(pos.x + lead.x, pos.z + lead.y),
                vel: Vector2::new(dir.x * form_speed, dir.y * form_speed),
            };
        }
    }

    // 3. Stationary unit -> exact unit center
    FollowTarget {
        pos: Vector2::new(pos.x, pos.z),
        vel: Vector2::zero(),
    }
}

/// World-space XZ anticipatory target averaged across all currently selected alive mobile units.
/// Buildings alone return `None` so selecting a structure does not pull the camera.
fn selected_units_follow_target(
    selection: &Selection,
    world: &World,
    camera: &GameCamera,
    alpha: f32,
) -> Option<FollowTarget> {
    let mut sum_px = 0.0_f32;
    let mut sum_pz = 0.0_f32;
    let mut sum_vx = 0.0_f32;
    let mut sum_vz = 0.0_f32;
    let mut count = 0u32;
    for e in selection.sorted() {
        if world.entities.is_alive(e) && world.kinds.get(e).is_some() {
            let t = unit_follow_target(world, e, camera, alpha);
            sum_px += t.pos.x;
            sum_pz += t.pos.y;
            sum_vx += t.vel.x;
            sum_vz += t.vel.y;
            count += 1;
        }
    }
    if count == 0 {
        None
    } else {
        let inv = 1.0 / count as f32;
        Some(FollowTarget {
            pos: Vector2::new(sum_px * inv, sum_pz * inv),
            vel: Vector2::new(sum_vx * inv, sum_vz * inv),
        })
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
    use crate::render::world_to_window;
    use crate::sim::components::{MoveTarget, Path, PrevPosition};
    use crate::sim::defs::UnitKind;
    use crate::sim::map::TileCoord;

    #[test]
    fn key_a_pans_left_only_when_nothing_is_selected() {
        assert_eq!(pan_direction(false, false, true, false, false), Vector2::new(-1.0, 0.0));
        assert_eq!(pan_direction(false, false, true, false, true), Vector2::zero());
        // Other pan directions still work while units are selected
        assert_eq!(pan_direction(true, false, true, true, true), Vector2::new(1.0, -1.0));
        assert_eq!(pan_direction(false, true, false, false, true), Vector2::new(0.0, 1.0));
    }

    #[test]
    fn selected_units_follow_target_averages_spread_units_and_ignores_buildings() {
        let mut world = World::new();
        world.map = crate::sim::map::generate::test_map();
        let u1 = world.spawn_unit(UnitKind::LightTank, Position { x: -8.0, z: -4.0 }, LOCAL_PLAYER);
        let u2 = world.spawn_unit(UnitKind::HeavyTank, Position { x: 4.0, z: 8.0 }, LOCAL_PLAYER);
        let bld = world
            .spawn_building(
                BuildingKind::Barracks,
                TileCoord { x: 4, z: 6 },
                LOCAL_PLAYER,
            )
            .expect("barracks should spawn on clear grass");

        let mut cam = GameCamera::new();
        cam.set_view(Vector3::zero(), 60.0);
        let win = Vector2::new(1280.0, 720.0);

        let click_entity = |sel: &mut Selection, pos: Position, shift: bool| {
            let p = world_to_window(&cam, Vector3::new(pos.x, 0.4, pos.z), win).unwrap();
            let mut down = FrameInput::default();
            down.window_size = win;
            down.mouse_pos = p;
            down.left_pressed = true;
            down.shift_down = shift;
            sel.update(0.0, &down, &world, &cam, 0.0);
            let mut up = FrameInput::default();
            up.window_size = win;
            up.mouse_pos = p;
            up.left_released = true;
            up.shift_down = shift;
            sel.update(0.0, &up, &world, &cam, 0.0);
        };

        // Building alone -> None
        let mut sel = Selection::new();
        let bpos = *world.positions.get(bld).unwrap();
        click_entity(&mut sel, bpos, false);
        assert!(sel.contains(bld));
        assert!(selected_units_follow_target(&sel, &world, &cam, 0.0).is_none());

        // Select two spread-out stationary units -> exact midpoint (-2, +2), zero velocity
        click_entity(&mut sel, Position { x: -8.0, z: -4.0 }, false);
        click_entity(&mut sel, Position { x: 4.0, z: 8.0 }, true);
        assert!(sel.contains(u1) && sel.contains(u2));
        let target = selected_units_follow_target(&sel, &world, &cam, 0.0)
            .expect("units should produce follow target");
        assert!((target.pos.x - (-2.0)).abs() < 1e-4 && (target.pos.y - 2.0).abs() < 1e-4);
        assert!(target.vel.x.abs() < 1e-4 && target.vel.y.abs() < 1e-4);
    }

    #[test]
    fn unit_follow_target_looks_ahead_along_route_and_clamps_at_destination() {
        let mut world = World::new();
        world.map = crate::sim::map::generate::test_map();
        let scout = world.spawn_unit(UnitKind::Scout, Position { x: 0.0, z: 0.0 }, LOCAL_PLAYER);
        world.prev_positions.insert(scout, PrevPosition(Position { x: -0.25, z: 0.0 }));

        let mut cam = GameCamera::new();
        cam.set_view(Vector3::zero(), 12.0);
        let east_limit = cam.look_ahead_distance(1.0, 0.0);

        // 1. Long straight route east -> target is `east_limit` ahead of scout with forward velocity
        world.move_targets.insert(scout, MoveTarget(Position { x: 20.0, z: 0.0 }));
        let far = unit_follow_target(&world, scout, &cam, 1.0);
        assert!((far.pos.x - east_limit).abs() < 1e-3 && far.pos.y.abs() < 1e-3);
        assert!(far.vel.x > 4.0, "expected forward velocity feed-forward, got {}", far.vel.x);

        // 2. Short remaining distance -> target stops right at destination with zero velocity
        world.move_targets.insert(scout, MoveTarget(Position { x: 1.5, z: 0.0 }));
        let near = unit_follow_target(&world, scout, &cam, 1.0);
        assert!((near.pos.x - 1.5).abs() < 1e-3 && near.pos.y.abs() < 1e-3);
        assert!(near.vel.x.abs() < 1e-4 && near.vel.y.abs() < 1e-4);

        // 3. Curved path turning north around a corner -> target peeks around the bend
        world.paths.insert(
            scout,
            Path {
                waypoints: vec![Position { x: 2.0, z: 0.0 }, Position { x: 2.0, z: -12.0 }],
                next: 0,
            },
        );
        let corner = unit_follow_target(&world, scout, &cam, 1.0);
        assert!(corner.pos.x > 0.5 && corner.pos.y < -0.5, "should peek around corner, got {:?}", corner.pos);
    }
}