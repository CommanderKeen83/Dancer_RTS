use sola_raylib::prelude::*;

#[derive(Clone, Copy)]
pub struct FrameInput {
    pub mouse_pos: Vector2,
    pub window_size: Vector2,
    pub pan: Vector2,
    pub scroll: f32,
    pub left_pressed: bool,
    pub left_down: bool,
    pub left_released: bool,
    pub right_pressed: bool,
    pub shift_down: bool,
    pub debug_damage_pressed: bool,
}