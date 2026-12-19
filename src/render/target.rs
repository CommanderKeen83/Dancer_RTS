// render/target.rs

use sola_raylib::prelude::*;
use crate::config::*;

pub struct LowResTarget {
    pub texture: RenderTexture2D,
}

impl LowResTarget {
    pub fn new(rl: &mut RaylibHandle, thread: &RaylibThread) -> Self {
        let texture = rl
            .load_render_texture(thread, INTERNAL_WIDTH as u32, INTERNAL_HEIGHT as u32)
            .expect("failed to create low-res render target");

        // The key line for the pixel-art look: no bilinear blur on upscale.
        texture.set_texture_filter(thread, TextureFilter::TEXTURE_FILTER_POINT);

        Self { texture }
    }
}

#[derive(Clone, Copy)]
pub struct Viewport {
    scale: i32,
    offset: Vector2,
}

impl Viewport {
    pub fn new(win_w: i32, win_h: i32) -> Self {
        let scale = (win_w / INTERNAL_WIDTH).min(win_h / INTERNAL_HEIGHT).max(1);
        let offset = Vector2::new(
            (win_w - INTERNAL_WIDTH * scale) as f32 / 2.0,
            (win_h - INTERNAL_HEIGHT * scale) as f32 / 2.0,
        );
        Self { scale, offset }
    }

    pub fn scale(&self) -> i32 {
        self.scale
    }

    /// Where the upscaled image lands in the window.
    pub fn dest_rect(&self) -> Rectangle {
        Rectangle::new(
            self.offset.x,
            self.offset.y,
            (INTERNAL_WIDTH * self.scale) as f32,
            (INTERNAL_HEIGHT * self.scale) as f32,
        )
    }

    pub fn internal_to_window(&self, p: Vector2) -> Vector2 {
        Vector2::new(
            self.offset.x + p.x * self.scale as f32,
            self.offset.y + p.y * self.scale as f32,
        )
    }

    /// Window pixel -> low-res pixel. None if the cursor is on the letterbox bars.
    pub fn window_to_internal(&self, p: Vector2) -> Option<Vector2> {
        let x = (p.x - self.offset.x) / self.scale as f32;
        let y = (p.y - self.offset.y) / self.scale as f32;
        if x < 0.0 || y < 0.0 || x >= INTERNAL_WIDTH as f32 || y >= INTERNAL_HEIGHT as f32 {
            return None;
        }
        Some(Vector2::new(x, y))
    }
}