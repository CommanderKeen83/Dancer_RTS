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
    pub action_move_pressed: bool,
    pub action_move_down: bool,
    pub action_attack_pressed: bool,
    pub action_attack_down: bool,
    pub action_patrol_pressed: bool,
    pub action_patrol_down: bool,
    pub action_anchor_pressed: bool,
    pub action_anchor_down: bool,
    pub action_detach_pressed: bool,
    pub action_detach_down: bool,
    pub action_upgrade_pressed: bool,
    pub action_upgrade_down: bool,
    pub build_hotkey_pressed: Option<usize>,
    pub build_hotkey_down: Option<usize>,
    pub escape_pressed: bool,
}

impl Default for FrameInput {
    fn default() -> Self {
        Self {
            mouse_pos: Vector2::zero(),
            window_size: Vector2::zero(),
            pan: Vector2::zero(),
            scroll: 0.0,
            left_pressed: false,
            left_down: false,
            left_released: false,
            right_pressed: false,
            shift_down: false,
            debug_damage_pressed: false,
            action_move_pressed: false,
            action_move_down: false,
            action_attack_pressed: false,
            action_attack_down: false,
            action_patrol_pressed: false,
            action_patrol_down: false,
            action_anchor_pressed: false,
            action_anchor_down: false,
            action_detach_pressed: false,
            action_detach_down: false,
            action_upgrade_pressed: false,
            action_upgrade_down: false,
            build_hotkey_pressed: None,
            build_hotkey_down: None,
            escape_pressed: false,
        }
    }
}