use sola_raylib::prelude::*;

use super::buildings::{building_footprint_extent, building_model_height, draw_building_model};
use super::unit_models::UnitModels;
use super::units::{draw_unit_model, model_height, owner_color_by_id, unit_portrait_extent};
use crate::sim::defs::EntityKind;
use crate::ui::{PortraitGroup, MAX_PORTRAIT_TILES};

/// Internal resolutions for single and split portraits. Drawn at an integer multiple so pixels stay square.
pub const PORTRAIT_RES_SINGLE: i32 = 48;
pub const PORTRAIT_RES_MULTI: i32 = 24;

const ORBIT_SPEED: f32 = 0.6;     // radians per second
const SLOT_PHASE_STEP: f32 = 0.9; // radian offset between multi-portrait slots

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

    /// Renders the unit or building on a small platform with an orbiting camera into the texture.
    fn render(
        &mut self,
        d: &mut RaylibDrawHandle,
        thread: &RaylibThread,
        kind: EntityKind,
        owner: u8,
        time: f32,
        phase: f32,
        models: &UnitModels,
    ) {
        let (h, radius, pad_size) = match kind {
            EntityKind::Unit(u) => {
                let h = model_height(u);
                let reach = unit_portrait_extent(u);
                let radius = (2.6 + h).max(reach * 2.75);
                let pad = (reach * 2.0 + 0.6).max(3.0);
                (h, radius, pad)
            }
            EntityKind::Building(b) => {
                let h = building_model_height(b);
                let ext = building_footprint_extent(b);
                let span = h.max(ext);
                (h, 2.0 + span * 1.25, (ext + 1.0).max(3.0))
            }
        };
        let angle = time * ORBIT_SPEED + phase;

        let eye = Vector3::new(angle.cos() * radius, h * 1.15 + 1.0, angle.sin() * radius);
        let focus = Vector3::new(0.0, h * 0.45, 0.0);
        let cam = Camera3D::perspective(eye, focus, Vector3::new(0.0, 1.0, 0.0), 40.0);

        let mut t = d.begin_texture_mode(thread, &mut self.texture);
        t.clear_background(Color::new(30, 36, 48, 255));
        let mut d3 = t.begin_mode3D(cam);
        d3.draw_cube(
            Vector3::new(0.0, -0.1, 0.0),
            pad_size,
            0.2,
            pad_size,
            Color::new(46, 54, 68, 255),
        );
        match kind {
            EntityKind::Unit(u) => {
                draw_unit_model(&mut d3, u, Vector3::zero(), 0.0, owner_color_by_id(owner), models);
            }
            EntityKind::Building(b) => {
                draw_building_model(&mut d3, b, Vector3::zero(), owner_color_by_id(owner));
            }
        }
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

/// Manages one 48x48 render target for single selection and a lazy Vec of 24x24 targets for multi-selection.
pub struct PortraitSet {
    single: Portrait,
    small: Vec<Portrait>,
}

impl PortraitSet {
    pub fn new(rl: &mut RaylibHandle, thread: &RaylibThread) -> Self {
        Self {
            single: Portrait::new(rl, thread, PORTRAIT_RES_SINGLE),
            small: Vec::new(),
        }
    }

    /// Allocates small 24x24 targets on demand (up to MAX_PORTRAIT_TILES).
    /// Must be called before `rl.begin_drawing(...)`.
    pub fn ensure_small(&mut self, rl: &mut RaylibHandle, thread: &RaylibThread, n: usize) {
        if n <= 1 {
            return;
        }
        let needed = n.min(MAX_PORTRAIT_TILES);
        while self.small.len() < needed {
            self.small.push(Portrait::new(rl, thread, PORTRAIT_RES_MULTI));
        }
    }

    /// Renders only the active groups (1 at 48x48, or 2+ at 24x24).
    pub fn render(
        &mut self,
        d: &mut RaylibDrawHandle,
        thread: &RaylibThread,
        groups: &[PortraitGroup],
        time: f32,
        models: &UnitModels,
    ) {
        match groups.len() {
            0 => {}
            1 => {
                let g = groups[0];
                self.single.render(d, thread, g.kind, g.owner, time, 0.0, models);
            }
            _ => {
                for (i, (portrait, g)) in self.small.iter_mut().zip(groups.iter()).enumerate() {
                    let phase = i as f32 * SLOT_PHASE_STEP;
                    portrait.render(d, thread, g.kind, g.owner, time, phase, models);
                }
            }
        }
    }

    /// Blits the rendered portrait(s) into the UI-provided tile rectangles.
    pub fn draw(&self, d: &mut impl RaylibDraw, zones: &[Rectangle]) {
        match zones.len() {
            0 => {}
            1 => self.single.draw(d, zones[0]),
            _ => {
                for (portrait, &zone) in self.small.iter().zip(zones.iter()) {
                    portrait.draw(d, zone);
                }
            }
        }
    }
}
