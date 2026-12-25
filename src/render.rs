pub mod buildings;
pub mod camera;
pub mod export_zone;
pub mod fog;
pub mod main_menu_bg;
pub mod portrait;
pub mod projectiles;
pub mod target;
pub mod terrain;
pub mod unit_models;
pub mod units;

use sola_raylib::ffi;
use sola_raylib::prelude::*;

use crate::config::*;
use crate::menu::MainMenu;
use crate::selection::Selection;
use crate::sim::{ai::AiDifficulty, components::Position, fog::FogGrid, map::Map, Sim};
use crate::ui::{PendingOrder, Ui};

use buildings::{
    draw_build_preview, draw_buildings, draw_radar_blips, draw_rally_points, BuildPreview,
};
use camera::{GameCamera, PickRay};
use export_zone::{draw_cargo_helicopter, draw_export_zone};
use main_menu_bg::MainMenuBgRenderer;
use portrait::PortraitSet;
use projectiles::draw_projectiles;
use target::{LowResTarget, Viewport};
use terrain::TerrainRenderer;
use unit_models::UnitModels;
use units::{draw_attack_ranges, draw_paths, draw_units};

pub struct Renderer {
    pub camera: GameCamera,
    target: LowResTarget,
    terrain: TerrainRenderer,
    unit_models: UnitModels,
    portraits: PortraitSet,
    main_menu_bg: MainMenuBgRenderer,
}

/// World point -> window pixel, accounting for the low-res target and letterboxing.
pub fn world_to_window(camera: &GameCamera, p: Vector3, win: Vector2) -> Option<Vector2> {
    let vp = Viewport::new(win.x as i32, win.y as i32);
    let s = camera.project(p, INTERNAL_WIDTH as f32, INTERNAL_HEIGHT as f32)?;
    Some(vp.internal_to_window(s))
}

/// Window pixel -> world-space ray through that exact point in the low-res target.
/// None if the cursor is on the letterbox bars.
pub fn window_to_ray(camera: &GameCamera, p: Vector2, win: Vector2) -> Option<PickRay> {
    let vp = Viewport::new(win.x as i32, win.y as i32);
    let internal = vp.window_to_internal(p)?;
    Some(camera.ray(internal, INTERNAL_WIDTH as f32, INTERNAL_HEIGHT as f32))
}

/// Window pixel -> world-space ray through the center of the low-res texel under `p`,
/// matching the exact sample point rasterized into the upscaled pixel-art image.
/// None if the cursor is on the letterbox bars.
pub fn window_to_texel_ray(camera: &GameCamera, p: Vector2, win: Vector2) -> Option<PickRay> {
    let vp = Viewport::new(win.x as i32, win.y as i32);
    let internal = vp.window_to_internal(p)?;
    let center = Vector2::new(internal.x.floor() + 0.5, internal.y.floor() + 0.5);
    Some(camera.ray(center, INTERNAL_WIDTH as f32, INTERNAL_HEIGHT as f32))
}

/// Integer upscale factor from the internal low-res target to the window.
pub fn viewport_scale(win: Vector2) -> f32 {
    Viewport::new(win.x as i32, win.y as i32).scale() as f32
}

/// Visible bounds `(min, max)` of the upscaled 3D viewport in window pixels, clamped to `[0, win]`
/// so letterbox bars outside the rendered camera area are excluded.
pub fn viewport_rect(win: Vector2) -> (Vector2, Vector2) {
    let dest = Viewport::new(win.x as i32, win.y as i32).dest_rect();
    let min = Vector2::new(dest.x.max(0.0), dest.y.max(0.0));
    let max = Vector2::new(
        (dest.x + dest.width).min(win.x),
        (dest.y + dest.height).min(win.y),
    );
    (min, max)
}

impl Renderer {
    pub fn new(
        rl: &mut RaylibHandle,
        thread: &RaylibThread,
        map: &Map,
        initial_fog: &FogGrid,
    ) -> Renderer {
        Renderer {
            camera: GameCamera::new(),
            target: LowResTarget::new(rl, thread),
            terrain: TerrainRenderer::new(rl, thread, map, initial_fog),
            unit_models: UnitModels::new(rl, thread),
            portraits: PortraitSet::new(rl, thread),
            main_menu_bg: MainMenuBgRenderer::new(rl, thread),
        }
    }

    /// Resets the gameplay camera and snaps the fog-of-war texture when starting a New Game.
    pub fn reset_for_new_game(&mut self, initial_fog: &FogGrid) {
        self.camera = GameCamera::new();
        self.terrain.reset_fog(initial_fog);
    }

    /// Renders the live animated 3D Main Menu background (shimmering stars + slowly Y-rotating planet
    /// + twilight valley + Heavy Tank) and draws the full-resolution Main Menu UI over it.
    pub fn draw_main_menu(
        &mut self,
        rl: &mut RaylibHandle,
        thread: &RaylibThread,
        menu: &MainMenu,
        has_active_game: bool,
        difficulty: AiDifficulty,
    ) {
        let rl_w = rl.get_screen_width();
        let rl_h = rl.get_screen_height();
        let win = Vector2::new(rl_w as f32, rl_h as f32);
        let time = rl.get_time() as f32;
        let is_fullscreen = rl.is_window_fullscreen();
        let viewport = Viewport::new(rl_w, rl_h);

        let mut d = rl.begin_drawing(thread);

        // Pass 1: Animated 3D night skyline + valley + Heavy Tank into the low-res target
        let (prev_near, prev_far) = unsafe {
            let prev = (ffi::rlGetCullDistanceNear(), ffi::rlGetCullDistanceFar());
            ffi::rlSetClipPlanes(0.2, 450.0);
            prev
        };
        {
            let mut t = d.begin_texture_mode(thread, &mut self.target.texture);
            self.main_menu_bg.draw_into_target(&mut t, time);
        }
        unsafe {
            ffi::rlSetClipPlanes(prev_near, prev_far);
        }

        // Pass 2: Upscale animated 3D background to the window
        let src = Rectangle::new(0.0, 0.0, INTERNAL_WIDTH as f32, -(INTERNAL_HEIGHT as f32));
        d.clear_background(Color::new(10, 8, 18, 255));
        d.draw_texture_pro(
            &self.target.texture,
            src,
            viewport.dest_rect(),
            Vector2::zero(),
            0.0,
            Color::WHITE,
        );

        // Pass 3: Crisp full-resolution Main Menu overlay
        menu.draw(&mut d, win, has_active_game, difficulty, is_fullscreen);
    }

    /// Window pixel -> point on the 3D terrain surface, through letterbox and low-res target.
    pub fn window_to_ground(&self, p: Vector2, win: Vector2, map: &Map) -> Option<Vector3> {
        let vp = Viewport::new(win.x as i32, win.y as i32);
        let internal = vp.window_to_internal(p)?;
        let ray = self
            .camera
            .ray(internal, INTERNAL_WIDTH as f32, INTERNAL_HEIGHT as f32);
        let hit = map.raycast(
            [ray.origin.x, ray.origin.y, ray.origin.z],
            [ray.dir.x, ray.dir.y, ray.dir.z],
        )?;
        Some(Vector3::new(hit[0], hit[1], hit[2]))
    }

    pub fn draw(
        &mut self,
        rl: &mut RaylibHandle,
        thread: &RaylibThread,
        sim: &Sim,
        alpha: f32,
        selection: &Selection,
        ui: &Ui,
        build_preview: Option<BuildPreview>,
        rally_preview: Option<Position>,
    ) {
        let rl_w = rl.get_screen_width();
        let rl_h = rl.get_screen_height();
        let win = Vector2::new(rl_w as f32, rl_h as f32);
        let mouse = rl.get_mouse_position();
        let time = rl.get_time() as f32;
        let dt = rl.get_frame_time().min(0.25);
        let viewport = Viewport::new(rl_w, rl_h);
        let cam = self.camera.to_raylib();
        let rendered_groups = ui.rendered_portrait_groups(win);
        self.portraits.ensure_small(rl, thread, rendered_groups.len());
        self.terrain.update_fog(sim.world.fog.local(), dt);
        self.unit_models.update_soldier_anims(&sim.world, dt);
        self.unit_models.update_scout_anims(&sim.world, dt);
        self.unit_models.update_transporter_anims(&sim.world, dt);

        let mut d = rl.begin_drawing(thread);

        // Pass 1: 3D scene into the low-res texture
        let (clip_near, clip_far) = self.camera.clip_planes();
        let (prev_near, prev_far) = unsafe {
            let prev = (ffi::rlGetCullDistanceNear(), ffi::rlGetCullDistanceFar());
            ffi::rlSetClipPlanes(clip_near, clip_far);
            prev
        };
        {
            let mut t = d.begin_texture_mode(thread, &mut self.target.texture);
            t.clear_background(Color::new(20, 24, 32, 255));
            let mut d3 = t.begin_mode3D(cam);
            self.terrain.draw(&mut d3);
            draw_export_zone(&mut d3, &sim.world);
            draw_units(
                &mut d3,
                &sim.world,
                alpha,
                selection,
                ui.hovered_group(),
                &self.unit_models,
            );
            draw_buildings(&mut d3, &sim.world, alpha, selection, ui.hovered_group());
            draw_radar_blips(&mut d3, &sim.world, alpha);
            draw_paths(&mut d3, &sim.world, alpha, selection);
            draw_rally_points(&mut d3, &sim.world, selection, rally_preview);
            if ui.pending_order() == Some(PendingOrder::Attack) {
                draw_attack_ranges(&mut d3, &sim.world, alpha, selection);
            }
            draw_projectiles(&mut d3, &sim.world, alpha);
            draw_cargo_helicopter(&mut d3, &sim.world, alpha);
            if let Some(preview) = build_preview {
                draw_build_preview(&mut d3, &sim.world, preview);
            }
        }
        unsafe {
            ffi::rlSetClipPlanes(prev_near, prev_far);
        }

        // Pass 1b: portrait textures, only while the panel is on screen
        if !rendered_groups.is_empty() {
            self.portraits
                .render(&mut d, thread, rendered_groups, time, &self.unit_models);
        }

        // Pass 2: upscale to the window
        let src = Rectangle::new(0.0, 0.0, INTERNAL_WIDTH as f32, -(INTERNAL_HEIGHT as f32));
        d.clear_background(Color::BLACK);
        d.draw_texture_pro(
            &self.target.texture,
            src,
            viewport.dest_rect(),
            Vector2::zero(),
            0.0,
            Color::WHITE,
        );

        // Pass 3: full-res UI
        if let Some((min, max)) = selection.drag_rect() {
            let (x, y) = (min.x as i32, min.y as i32);
            let (w, h) = ((max.x - min.x) as i32, (max.y - min.y) as i32);
            d.draw_rectangle(x, y, w, h, Color::new(0, 228, 48, 40));
            d.draw_rectangle_lines(x, y, w, h, Color::GREEN);
        }
        ui.draw(&mut d, win, mouse);
        let tiles = ui.rendered_portrait_tiles(win);
        if !tiles.is_empty() {
            self.portraits.draw(&mut d, &tiles);
        }
        ui.draw_portrait_overlays(&mut d, win);
        ui.draw_map_context_menu(&mut d, win);
    }
}