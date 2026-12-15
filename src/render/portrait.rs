use sola_raylib::prelude::*;

use super::units::{draw_unit_model, model_height, owner_color_by_id};
use crate::sim::{components::Position, defs::UnitKind};
use crate::ui::{PortraitGroup, MAX_PORTRAIT_GROUPS};

/// Internal resolutions for single and split portraits. Drawn at an integer multiple so pixels stay square.
pub const PORTRAIT_RES_SINGLE: i32 = 48;
pub const PORTRAIT_RES_MULTI: i32 = 24;

const ORBIT_SPEED: f32 = 0.6;      // radians per second
const SLOT_PHASE_STEP: f32 = 0.9;  // radian offset between multi-portrait slots

struct Portrait {
    texture: RenderTexture2D,
    res: i32,
}

impl Portrait {
    fn new(rl: &mut RaylibHandle, thread: &RaylibThread, res: i32) -> Self {
        let texture = rl
            .load_render_texture(thread, res as u32, res as u32)
            .expect("failed to create portrait render target");
        texture.set_texture_filter(thread, TextureFilter::TEXTURE_FILTER_POINT);
        Self { texture, res }
    }

    /// Renders the unit on a small platform with an orbiting camera into the texture.
    fn render(
        &mut self,
        d: &mut RaylibDrawHandle,
        thread: &RaylibThread,
        kind: UnitKind,
        owner: u8,
        time: f32,
        phase: f32,
    ) {
        let h = model_height(kind);
        let radius = 2.6 + h;
        let angle = time * ORBIT_SPEED + phase;

        let eye = Vector3::new(angle.cos() * radius, h * 1.4 + 0.8, angle.sin() * radius);
        let focus = Vector3::new(0.0, h * 0.5, 0.0);
        let cam = Camera3D::perspective(eye, focus, Vector3::new(0.0, 1.0, 0.0), 40.0);

        let mut t = d.begin_texture_mode(thread, &mut self.texture);
        t.clear_background(Color::new(30, 36, 48, 255));
        let mut d3 = t.begin_mode3D(cam);
        d3.draw_cube(
            Vector3::new(0.0, -0.1, 0.0),
            3.0,
            0.2,
            3.0,
            Color::new(46, 54, 68, 255),
        );
        draw_unit_model(&mut d3, kind, Position { x: 0.0, z: 0.0 }, owner_color_by_id(owner));
    }

    /// Draws the texture centered in `zone`, at the largest integer scale that fits.
    fn draw(&self, d: &mut impl RaylibDraw, zone: Rectangle) {
        let k = ((zone.width.min(zone.height)) as i32 / self.res).max(1);
        let size = (self.res * k) as f32;
        let dest = Rectangle::new(
            (zone.x + (zone.width - size) / 2.0).round(),
            (zone.y + (zone.height - size) / 2.0).round(),
            size,
            size,
        );
        // Negative height: render textures are upside down
        let src = Rectangle::new(0.0, 0.0, self.res as f32, -(self.res as f32));
        d.draw_texture_pro(&self.texture, src, dest, Vector2::zero(), 0.0, Color::WHITE);
    }
}

/// Manages one 48x48 render target for single selection and four 24x24 targets for split portraits.
pub struct PortraitSet {
    single: Portrait,
    multi: [Portrait; MAX_PORTRAIT_GROUPS],
}

impl PortraitSet {
    pub fn new(rl: &mut RaylibHandle, thread: &RaylibThread) -> Self {
        Self {
            single: Portrait::new(rl, thread, PORTRAIT_RES_SINGLE),
            multi: std::array::from_fn(|_| Portrait::new(rl, thread, PORTRAIT_RES_MULTI)),
        }
    }

    /// Renders only the active groups (1 at 48x48, or 2..=4 at 24x24).
    /// Empty or >4 groups render nothing (fallback handled by UI).
    pub fn render(
        &mut self,
        d: &mut RaylibDrawHandle,
        thread: &RaylibThread,
        groups: &[PortraitGroup],
        time: f32,
    ) {
        match groups.len() {
            1 => {
                let g = groups[0];
                self.single.render(d, thread, g.kind, g.owner, time, 0.0);
            }
            2..=MAX_PORTRAIT_GROUPS => {
                for (i, g) in groups.iter().enumerate() {
                    let phase = i as f32 * SLOT_PHASE_STEP;
                    self.multi[i].render(d, thread, g.kind, g.owner, time, phase);
                }
            }
            _ => {}
        }
    }

    /// Blits the rendered portrait(s) into the UI-provided tile rectangles.
    pub fn draw(&self, d: &mut impl RaylibDraw, zones: &[Rectangle]) {
        match zones.len() {
            1 => self.single.draw(d, zones[0]),
            2..=MAX_PORTRAIT_GROUPS => {
                for (portrait, &zone) in self.multi.iter().zip(zones.iter()) {
                    portrait.draw(d, zone);
                }
            }
            _ => {}
        }
    }
}
