use sola_raylib::prelude::*;
use crate::{
    config::*,
    input::FrameInput,
    render::Renderer,
    selection::Selection,
    sim::{commands::Command, components::Position, Sim},
    ui::{Ui, UiAction},
};

pub struct Application {
    renderer: Renderer,   // drops first: frees GPU resources while the window still exists
    ui: Ui,
    selection: Selection,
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
        let renderer = Renderer::new(&mut rl, &thread, &sim.world.map);

        Application {
            rl,
            thread,
            sim,
            renderer,
            ui: Ui::new(),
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
        }
    }

    fn handle_input(&self) -> FrameInput {
        let mut pan = Vector2::zero();
        if self.rl.is_key_down(KeyboardKey::KEY_W) { pan.y -= 1.0; }
        if self.rl.is_key_down(KeyboardKey::KEY_S) { pan.y += 1.0; }
        if self.rl.is_key_down(KeyboardKey::KEY_A) { pan.x -= 1.0; }
        if self.rl.is_key_down(KeyboardKey::KEY_D) { pan.x += 1.0; }

        FrameInput {
            mouse_pos: self.rl.get_mouse_position(),
            window_size: Vector2::new(
                self.rl.get_screen_width() as f32,
                self.rl.get_screen_height() as f32,
            ),
            pan,
            scroll: self.rl.get_mouse_wheel_move(),
            left_pressed: self.rl.is_mouse_button_pressed(MouseButton::MOUSE_BUTTON_LEFT),
            left_released: self.rl.is_mouse_button_released(MouseButton::MOUSE_BUTTON_LEFT),
            right_pressed: self.rl.is_mouse_button_pressed(MouseButton::MOUSE_BUTTON_RIGHT),
            shift_down: self.rl.is_key_down(KeyboardKey::KEY_LEFT_SHIFT)
                || self.rl.is_key_down(KeyboardKey::KEY_RIGHT_SHIFT),
            debug_damage_pressed: self.rl.is_key_pressed(KeyboardKey::KEY_K),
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
        self.selection.update(input, &self.sim.world, &self.renderer.camera, alpha);

        let selected = self.selection.sorted();
        self.ui.update(dt, &selected, &self.sim.world, false);

        if input.right_pressed {
            let units = self.selection.sorted();
            if !units.is_empty() {
                if let Some(p) = self.renderer.window_to_ground(input.mouse_pos, input.window_size) {
                    self.sim.push_command(Command::Move {
                        units,
                        target: Position { x: p.x, z: p.z },
                    });
                }
            }
        }

        if input.debug_damage_pressed {
            let units = self.selection.sorted();
            if !units.is_empty() {
                self.sim.push_command(Command::DebugDamage { units, amount: 25 });
            }
        }
    }

    fn render(&mut self) {
        let alpha = self.accumulator / TICK_DURATION;
        self.renderer.draw(&mut self.rl, &self.thread, &self.sim, alpha, &self.selection, &self.ui);
    }
}