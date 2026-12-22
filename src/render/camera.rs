// src/render/camera.rs
use sola_raylib::prelude::*;
use crate::config::{INTERNAL_HEIGHT, INTERNAL_WIDTH};
use crate::input::FrameInput;
use crate::render::target::Viewport;
use crate::sim::map::Map;

const PITCH_DEG: f32 = 58.0;   // angle down from horizontal, TA-like steep view
const FOV_Y: f32 = 45.0;
const MIN_DIST: f32 = 4.0;
const BASE_MAX_DIST: f32 = 180.0;
const PAN_SPEED: f32 = 1.2;    // world units per second, per unit of distance
const ZOOM_FACTOR: f32 = 1.15; // distance multiplier per scroll notch (~15% per notch)
const ZOOM_SMOOTH: f32 = 10.0; // higher = snappier
const MIN_TERRAIN_CLEARANCE: f32 = 1.5; // keep camera above hills behind focus when zoomed in
// How far from screen center (in NDC, 0..1) a map edge may stop at the pan limit.
// 0.65 leaves 17.5% of the viewport showing the map on both top and bottom edges.
const MAX_EDGE_NDC: f32 = 0.65;

pub struct GameCamera {
    focus: Vector3,               // ground point the camera looks at
    distance: f32,                // current distance from focus
    target_distance: f32,         // where zoom is heading (smoothed)
    yaw: f32,                     // radians, 0 = north up. Fixed for now, but ready for rotation.
    zoom_anchor: Option<Vector3>, // world point pinned under cursor while easing a zoom-in
}

impl GameCamera {
    pub fn new() -> Self {
        Self {
            focus: Vector3::new(0.0, 0.0, 0.0),
            distance: 30.0,
            target_distance: 30.0,
            yaw: 0.0,
            zoom_anchor: None,
        }
    }

    /// Maximum zoom-out distance for `map`: at least `BASE_MAX_DIST`, expanding on
    /// larger maps so the camera can pull back far enough to survey the whole map.
    pub fn max_dist_for_map(map: &Map) -> f32 {
        let fit_depth = map.world_depth() * 1.25;
        let fit_width = map.world_width() * 0.9;
        BASE_MAX_DIST.max(fit_depth).max(fit_width)
    }

    /// Returns `(near, far)` clip plane distances tailored to the current zoom level.
    /// Raising `near` when zoomed far out preserves depth-buffer precision (avoiding
    /// z-fighting on ground overlays), while raising `far` prevents clipping huge maps.
    pub fn clip_planes(&self) -> (f64, f64) {
        let near = (self.distance * 0.05).clamp(0.1, 20.0) as f64;
        let far = (self.distance * 3.0).max(1000.0) as f64;
        (near, far)
    }

    /// World point currently under `mouse_pos` (in window pixels), intersecting the terrain
    /// surface or falling back to the horizontal plane at `self.focus.y`.
    fn cursor_ground_point(
        &self,
        mouse_pos: Vector2,
        window_size: Vector2,
        map: &Map,
    ) -> Option<Vector3> {
        if window_size.x <= 0.0 || window_size.y <= 0.0 {
            return None;
        }
        let vp = Viewport::new(window_size.x as i32, window_size.y as i32);
        let internal = vp.window_to_internal(mouse_pos)?;
        let ray = self.ray(internal, INTERNAL_WIDTH as f32, INTERNAL_HEIGHT as f32);
        if let Some(hit) = map.raycast(
            [ray.origin.x, ray.origin.y, ray.origin.z],
            [ray.dir.x, ray.dir.y, ray.dir.z],
        ) {
            return Some(Vector3::new(hit[0], hit[1], hit[2]));
        }
        if ray.dir.y >= -1e-6 {
            return None;
        }
        let t = (self.focus.y - ray.origin.y) / ray.dir.y;
        if t <= 0.0 {
            return None;
        }
        Some(Vector3::new(
            ray.origin.x + ray.dir.x * t,
            self.focus.y,
            ray.origin.z + ray.dir.z * t,
        ))
    }

    pub fn update(&mut self, dt: f32, input: &FrameInput, map: &Map) {
        let (sin_y, cos_y) = self.yaw.sin_cos();
        let pitch = PITCH_DEG.to_radians();
        let (sin_p, cos_p) = pitch.sin_cos();

        // Zoom: proportional per scroll notch so close-up control is fine and far zoom-out is fast.
        // Scrolling in anchors the world point under the mouse so the camera pans toward the cursor.
        let max_dist = Self::max_dist_for_map(map);
        if input.scroll > 0.0 {
            self.zoom_anchor = self.cursor_ground_point(input.mouse_pos, input.window_size, map);
        } else if input.scroll < 0.0 {
            self.zoom_anchor = None;
        }
        if input.scroll != 0.0 {
            self.target_distance *= ZOOM_FACTOR.powf(-input.scroll);
        }
        self.target_distance = self.target_distance.clamp(MIN_DIST, max_dist);

        let t = 1.0 - (-ZOOM_SMOOTH * dt).exp(); // frame-rate independent easing
        let prev_distance = self.distance;
        self.distance += (self.target_distance - self.distance) * t;

        if self.distance < prev_distance {
            if let Some(anchor) = self.zoom_anchor {
                let h_old = self.focus.y + prev_distance * sin_p - anchor.y;
                let h_new = self.focus.y + self.distance * sin_p - anchor.y;
                if h_old > 0.5 && h_new > 0.5 {
                    let ratio = h_new / h_old;
                    let cam_old_x = self.focus.x + sin_y * prev_distance * cos_p;
                    let cam_old_z = self.focus.z + cos_y * prev_distance * cos_p;
                    let cam_new_x = anchor.x - ratio * (anchor.x - cam_old_x);
                    let cam_new_z = anchor.z - ratio * (anchor.z - cam_old_z);
                    self.focus.x = cam_new_x - sin_y * self.distance * cos_p;
                    self.focus.z = cam_new_z - cos_y * self.distance * cos_p;
                } else {
                    let step = 1.0 - self.distance / prev_distance;
                    self.focus.x += (anchor.x - self.focus.x) * step;
                    self.focus.z += (anchor.z - self.focus.z) * step;
                }
            }
        }
        if (self.distance - self.target_distance).abs() < 1e-4 {
            self.zoom_anchor = None;
        }

        // Pan on the ground plane, scaled by distance so it feels the same at any zoom
        let speed = PAN_SPEED * self.distance * dt;
        let dx = input.pan.x * cos_y - input.pan.y * sin_y;
        let dz = input.pan.x * sin_y + input.pan.y * cos_y;
        let pan_x = dx * speed;
        let pan_z = dz * speed;
        self.focus.x += pan_x;
        self.focus.z += pan_z;
        if let Some(anchor) = &mut self.zoom_anchor {
            anchor.x += pan_x;
            anchor.z += pan_z;
        }

        self.clamp_to_map(map);

        let cam_horizontal = self.distance * cos_p;
        let cam_height = self.distance * sin_p;
        let cam_x = self.focus.x + sin_y * cam_horizontal;
        let cam_z = self.focus.z + cos_y * cam_horizontal;
        let ground_at_focus = map.height_at(self.focus.x, self.focus.z);
        let ground_under_cam = map.height_at(cam_x, cam_z);
        let target_y = ground_at_focus.max(ground_under_cam + MIN_TERRAIN_CLEARANCE - cam_height);
        self.focus.y += (target_y - self.focus.y) * t;
    }

    /// Keep the map in view on all four sides with symmetric screen-space margin.
    /// Because the camera is pitched down, the ground footprint is a trapezoid:
    /// the bottom of the screen is closer to `focus` than the top, so north (`min_z`)
    /// allows less overshoot than south (`max_z`).
    fn clamp_to_map(&mut self, map: &Map) {
        let (sin_p, cos_p) = PITCH_DEG.to_radians().sin_cos();
        let s = MAX_EDGE_NDC * (FOV_Y.to_radians() * 0.5).tan();
        let aspect = INTERNAL_WIDTH as f32 / INTERNAL_HEIGHT as f32;

        // Ground offsets from `focus` that project to `ndc_y = -MAX_EDGE_NDC` (bottom)
        // and `ndc_y = +MAX_EDGE_NDC` (top).
        let margin_north = self.distance * s / (sin_p + cos_p * s);
        let margin_south = self.distance * s / (sin_p - cos_p * s);
        // Horizontal margin evaluated at the nearer (bottom) edge so top corners stay in view.
        let z_near = self.distance * sin_p / (sin_p + cos_p * s);
        let margin_x = z_near * s * aspect;

        self.focus.x = self.focus.x.clamp(map.min_x() - margin_x, map.max_x() + margin_x);
        self.focus.z = self.focus.z.clamp(map.min_z() - margin_north, map.max_z() + margin_south);
    }

    pub fn to_raylib(&self) -> Camera3D {
        let pitch = PITCH_DEG.to_radians();
        let (sin_y, cos_y) = self.yaw.sin_cos();

        // Offset from focus: up by sin(pitch), back (south) by cos(pitch), rotated by yaw
        let horizontal = self.distance * pitch.cos();
        let height = self.distance * pitch.sin();
        let offset = Vector3::new(sin_y * horizontal, height, cos_y * horizontal);

        Camera3D::perspective(
            self.focus + offset,
            self.focus,
            Vector3::new(0.0, 1.0, 0.0),
            FOV_Y,
        )
    }

    /// World point -> pixel in a `w` x `h` render target. None if behind the camera.
    pub fn project(&self, p: Vector3, w: f32, h: f32) -> Option<Vector2> {
        let cam = self.to_raylib();
        let fwd = normalize(sub(cam.target, cam.position));
        let right = normalize(cross(fwd, cam.up));
        let up = cross(right, fwd);

        let rel = sub(p, cam.position);
        let z = dot(rel, fwd);
        if z <= 0.01 {
            return None;
        }
        let f = 1.0 / (cam.fovy.to_radians() * 0.5).tan();
        let ndc_x = dot(rel, right) * f / (w / h) / z;
        let ndc_y = dot(rel, up) * f / z;
        Some(Vector2::new((ndc_x + 1.0) * 0.5 * w, (1.0 - ndc_y) * 0.5 * h))
    }

    /// Pixel in a `w` x `h` render target -> world-space ray from the camera through that pixel.
    /// Exact inverse of `project()`.
    pub fn ray(&self, px: Vector2, w: f32, h: f32) -> PickRay {
        let cam = self.to_raylib();
        let fwd = normalize(sub(cam.target, cam.position));
        let right = normalize(cross(fwd, cam.up));
        let up = cross(right, fwd);

        let f = 1.0 / (cam.fovy.to_radians() * 0.5).tan();
        let ndc_x = px.x / w * 2.0 - 1.0;
        let ndc_y = 1.0 - px.y / h * 2.0;

        let dir = normalize(Vector3::new(
            fwd.x + right.x * ndc_x * (w / h) / f + up.x * ndc_y / f,
            fwd.y + right.y * ndc_x * (w / h) / f + up.y * ndc_y / f,
            fwd.z + right.z * ndc_x * (w / h) / f + up.z * ndc_y / f,
        ));
        PickRay { origin: cam.position, dir }
    }

    /// Pixel in a `w` x `h` render target -> point on the ground plane (y = 0).
    /// None if the ray doesn't hit the ground (pointing at or above the horizon).
    #[cfg(test)]
    pub fn ground_point(&self, px: Vector2, w: f32, h: f32) -> Option<Vector3> {
        let ray = self.ray(px, w, h);
        if ray.dir.y >= -1e-6 {
            return None;
        }
        let t = -ray.origin.y / ray.dir.y;
        if t <= 0.0 {
            return None;
        }
        Some(Vector3::new(
            ray.origin.x + ray.dir.x * t,
            0.0,
            ray.origin.z + ray.dir.z * t,
        ))
    }

    #[cfg(test)]
    pub fn set_view(&mut self, focus: Vector3, distance: f32) {
        self.focus = focus;
        self.distance = distance;
        self.target_distance = distance;
        self.zoom_anchor = None;
    }
}

/// Normalized ray in world space cast from the camera through a screen pixel.
#[derive(Clone, Copy, Debug)]
pub struct PickRay {
    pub origin: Vector3,
    pub dir: Vector3,
}

fn sub(a: Vector3, b: Vector3) -> Vector3 {
    Vector3::new(a.x - b.x, a.y - b.y, a.z - b.z)
}
fn dot(a: Vector3, b: Vector3) -> f32 {
    a.x * b.x + a.y * b.y + a.z * b.z
}
fn cross(a: Vector3, b: Vector3) -> Vector3 {
    Vector3::new(
        a.y * b.z - a.z * b.y,
        a.z * b.x - a.x * b.z,
        a.x * b.y - a.y * b.x,
    )
}
fn normalize(a: Vector3) -> Vector3 {
    let l = dot(a, a).sqrt();
    Vector3::new(a.x / l, a.y / l, a.z / l)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::map::generate::test_map;
    use crate::sim::map::terrain::TerrainKind;

    #[test]
    fn ray_and_project_are_inverses() {
        let w = INTERNAL_WIDTH as f32;
        let h = INTERNAL_HEIGHT as f32;
        for dist in [MIN_DIST, 30.0, BASE_MAX_DIST] {
            let mut cam = GameCamera::new();
            cam.set_view(Vector3::new(3.0, 0.0, -4.0), dist);
            for px in [
                Vector2::new(160.0, 90.0),
                Vector2::new(40.5, 25.5),
                Vector2::new(295.25, 155.75),
            ] {
                let ray = cam.ray(px, w, h);
                let len = dot(ray.dir, ray.dir).sqrt();
                assert!((len - 1.0).abs() < 1e-5, "ray dir should be normalized");
                let p = Vector3::new(
                    ray.origin.x + ray.dir.x * 12.0,
                    ray.origin.y + ray.dir.y * 12.0,
                    ray.origin.z + ray.dir.z * 12.0,
                );
                let back = cam.project(p, w, h).expect("point along ray should project");
                assert!(
                    (back.x - px.x).abs() < 1e-3 && (back.y - px.y).abs() < 1e-3,
                    "dist={dist}: projected ({}, {}) != ({}, {})",
                    back.x,
                    back.y,
                    px.x,
                    px.y
                );
            }
        }
    }

    #[test]
    fn top_and_bottom_bounds_have_equal_screen_margin() {
        let map = test_map();
        let w = INTERNAL_WIDTH as f32;
        let h = INTERNAL_HEIGHT as f32;
        let expected_px = (1.0 - MAX_EDGE_NDC) * 0.5 * h;

        for dist in [MIN_DIST, 30.0, BASE_MAX_DIST] {
            // Pan far north (up)
            let mut cam_north = GameCamera::new();
            cam_north.distance = dist;
            cam_north.focus = Vector3::new(0.0, 0.0, -10_000.0);
            cam_north.clamp_to_map(&map);
            let north_edge_screen = cam_north
                .project(Vector3::new(0.0, 0.0, map.min_z()), w, h)
                .expect("north map edge should remain in front of camera");
            let visible_from_bottom = h - north_edge_screen.y;

            // Pan far south (down)
            let mut cam_south = GameCamera::new();
            cam_south.distance = dist;
            cam_south.focus = Vector3::new(0.0, 0.0, 10_000.0);
            cam_south.clamp_to_map(&map);
            let south_edge_screen = cam_south
                .project(Vector3::new(0.0, 0.0, map.max_z()), w, h)
                .expect("south map edge should remain in front of camera");
            let visible_from_top = south_edge_screen.y;

            assert!(
                (visible_from_bottom - expected_px).abs() < 1e-3,
                "dist={dist}: north edge visible margin {visible_from_bottom} != {expected_px}"
            );
            assert!(
                (visible_from_top - expected_px).abs() < 1e-3,
                "dist={dist}: south edge visible margin {visible_from_top} != {expected_px}"
            );
        }
    }

    #[test]
    fn corner_bounds_keep_map_corners_on_screen() {
        let map = test_map();
        let w = INTERNAL_WIDTH as f32;
        let h = INTERNAL_HEIGHT as f32;

        let corners = [
            (Vector3::new(-10_000.0, 0.0, -10_000.0), Vector3::new(map.min_x(), 0.0, map.min_z())),
            (Vector3::new(10_000.0, 0.0, -10_000.0), Vector3::new(map.max_x(), 0.0, map.min_z())),
            (Vector3::new(-10_000.0, 0.0, 10_000.0), Vector3::new(map.min_x(), 0.0, map.max_z())),
            (Vector3::new(10_000.0, 0.0, 10_000.0), Vector3::new(map.max_x(), 0.0, map.max_z())),
        ];

        for dist in [MIN_DIST, 30.0, BASE_MAX_DIST] {
            for (extreme_focus, map_corner) in corners {
                let mut cam = GameCamera::new();
                cam.distance = dist;
                cam.focus = extreme_focus;
                cam.clamp_to_map(&map);
                let s = cam
                    .project(map_corner, w, h)
                    .expect("map corner should stay in front of camera");
                assert!(
                    s.x > 0.0 && s.x < w && s.y > 0.0 && s.y < h,
                    "dist={dist}: corner projected outside screen at ({}, {})",
                    s.x,
                    s.y
                );
            }
        }
    }

    #[test]
    fn zoom_reaches_closer_min_and_expanded_max_for_large_maps() {
        let small = test_map();
        let large = Map::from_tiles(256, 256, vec![TerrainKind::Grass; 256 * 256]);
        let large_max = GameCamera::max_dist_for_map(&large);
        assert!(large_max > BASE_MAX_DIST, "large maps should allow zooming out beyond BASE_MAX_DIST");

        let mut cam = GameCamera::new();
        let mut scroll_in = FrameInput::default();
        scroll_in.scroll = 1.0;
        for _ in 0..40 {
            cam.update(0.1, &scroll_in, &small);
        }
        assert!((cam.target_distance - MIN_DIST).abs() < 1e-4);
        assert!((cam.distance - MIN_DIST).abs() < 0.1);

        let mut scroll_out = FrameInput::default();
        scroll_out.scroll = -1.0;
        for _ in 0..60 {
            cam.update(0.1, &scroll_out, &large);
        }
        assert!((cam.target_distance - large_max).abs() < 1e-3);
        assert!((cam.distance - large_max).abs() < 1.0);
    }

    #[test]
    fn zoom_steps_scale_proportionally_with_distance() {
        let map = test_map();
        let mut near_cam = GameCamera::new();
        near_cam.set_view(Vector3::zero(), 6.0);
        let mut far_cam = GameCamera::new();
        far_cam.set_view(Vector3::zero(), 100.0);

        let mut scroll_out = FrameInput::default();
        scroll_out.scroll = -1.0;
        near_cam.update(0.016, &scroll_out, &map);
        far_cam.update(0.016, &scroll_out, &map);

        let near_delta = near_cam.target_distance - 6.0;
        let far_delta = far_cam.target_distance - 100.0;
        assert!(near_delta < 1.5, "close-up scroll notch should be fine-grained, got {near_delta}");
        assert!(far_delta > 10.0, "far scroll notch should cover ground quickly, got {far_delta}");
    }

    #[test]
    fn close_zoom_keeps_camera_above_tall_hill_south_of_focus() {
        // 16x16 map where the southern half (z >= 8) is a tall 8-unit plateau
        let size = 16u32;
        let mut heights = vec![0.0_f32; (size * size) as usize];
        for z in 8..size {
            for x in 0..size {
                heights[(z * size + x) as usize] = 8.0;
            }
        }
        let map = Map::from_tiles_and_heights(
            size,
            size,
            vec![TerrainKind::Grass; (size * size) as usize],
            heights,
        );

        let mut cam = GameCamera::new();
        // Focus just north of the cliff so the camera eye sits over the 8-unit plateau
        cam.set_view(Vector3::new(0.0, 0.0, -0.5), MIN_DIST);
        let idle = FrameInput::default();
        for _ in 0..40 {
            cam.update(0.05, &idle, &map);
        }

        let raylib_cam = cam.to_raylib();
        let terrain_under_eye = map.height_at(raylib_cam.position.x, raylib_cam.position.z);
        assert!(
            raylib_cam.position.y >= terrain_under_eye + MIN_TERRAIN_CLEARANCE - 0.1,
            "camera eye y={} dipped too close to terrain height={} under eye",
            raylib_cam.position.y,
            terrain_under_eye
        );
    }

    #[test]
    fn clip_planes_scale_with_zoom_distance() {
        let mut cam = GameCamera::new();
        cam.set_view(Vector3::zero(), MIN_DIST);
        let (near_close, far_close) = cam.clip_planes();
        assert!(near_close >= 0.1 && near_close < 1.0);
        assert!(far_close >= 1000.0);

        cam.set_view(Vector3::zero(), 500.0);
        let (near_far, far_far) = cam.clip_planes();
        assert!(near_far > near_close);
        assert!(far_far >= 1500.0);
    }

    #[test]
    fn zoom_in_pans_toward_bottom_left_cursor_and_keeps_point_under_cursor() {
        let map = Map::from_tiles(128, 128, vec![TerrainKind::Grass; 128 * 128]);
        let win = Vector2::new(1280.0, 720.0);
        let bottom_left = Vector2::new(128.0, 648.0); // 10% from left, 10% from bottom
        let w = INTERNAL_WIDTH as f32;
        let h = INTERNAL_HEIGHT as f32;

        let mut cam = GameCamera::new();
        let anchor = cam
            .cursor_ground_point(bottom_left, win, &map)
            .expect("bottom-left cursor should hit map");
        let px_before = cam.project(anchor, w, h).expect("anchor projects before zoom");

        // Scroll in several notches, then let easing settle with scroll = 0
        for step in 0..50 {
            let mut input = FrameInput::default();
            input.window_size = win;
            input.mouse_pos = bottom_left;
            if step < 6 {
                input.scroll = 1.0;
            }
            cam.update(0.05, &input, &map);
        }

        assert!(cam.focus.x < -4.0, "camera should pan left toward cursor, focus.x={}", cam.focus.x);
        assert!(cam.focus.z > 2.0, "camera should pan down/south toward cursor, focus.z={}", cam.focus.z);

        let px_after = cam.project(anchor, w, h).expect("anchor projects after zoom");
        assert!(
            (px_after.x - px_before.x).abs() < 1e-2 && (px_after.y - px_before.y).abs() < 1e-2,
            "point under cursor drifted from ({}, {}) to ({}, {})",
            px_before.x,
            px_before.y,
            px_after.x,
            px_after.y
        );
    }

    #[test]
    fn zoom_in_at_screen_center_does_not_pan() {
        let map = test_map();
        let win = Vector2::new(1280.0, 720.0);
        let center = Vector2::new(640.0, 360.0);

        let mut cam = GameCamera::new();
        for step in 0..30 {
            let mut input = FrameInput::default();
            input.window_size = win;
            input.mouse_pos = center;
            if step < 5 {
                input.scroll = 1.0;
            }
            cam.update(0.05, &input, &map);
        }

        assert!(cam.focus.x.abs() < 1e-3 && cam.focus.z.abs() < 1e-3);
    }

    #[test]
    fn zoom_in_at_min_distance_does_not_drift() {
        let map = test_map();
        let win = Vector2::new(1280.0, 720.0);
        let bottom_left = Vector2::new(128.0, 648.0);

        let mut cam = GameCamera::new();
        cam.set_view(Vector3::zero(), MIN_DIST);

        let mut input = FrameInput::default();
        input.window_size = win;
        input.mouse_pos = bottom_left;
        input.scroll = 1.0;
        for _ in 0..20 {
            cam.update(0.05, &input, &map);
        }

        assert!(cam.focus.x.abs() < 1e-4 && cam.focus.z.abs() < 1e-4);
    }

    #[test]
    fn zoom_out_stays_centered_instead_of_flinging_away_from_cursor() {
        let map = Map::from_tiles(128, 128, vec![TerrainKind::Grass; 128 * 128]);
        let win = Vector2::new(1280.0, 720.0);
        let bottom_left = Vector2::new(128.0, 648.0);

        let mut cam = GameCamera::new();
        cam.set_view(Vector3::zero(), 8.0);

        for step in 0..30 {
            let mut input = FrameInput::default();
            input.window_size = win;
            input.mouse_pos = bottom_left;
            if step < 6 {
                input.scroll = -1.0;
            }
            cam.update(0.05, &input, &map);
        }

        assert!(cam.focus.x.abs() < 1e-4 && cam.focus.z.abs() < 1e-4);
    }

    #[test]
    fn zoom_in_on_elevated_hill_pans_toward_hilltop() {
        // 64x64 map with a 5-unit high plateau in the bottom-left quadrant (x < -8, z > 6)
        let size = 64u32;
        let mut heights = vec![0.0_f32; (size * size) as usize];
        for z in 38..size {
            for x in 0..24 {
                heights[(z * size + x) as usize] = 5.0;
            }
        }
        let map = Map::from_tiles_and_heights(
            size,
            size,
            vec![TerrainKind::Grass; (size * size) as usize],
            heights,
        );
        let win = Vector2::new(1280.0, 720.0);
        let bottom_left = Vector2::new(128.0, 648.0);
        let w = INTERNAL_WIDTH as f32;
        let h = INTERNAL_HEIGHT as f32;

        let mut cam = GameCamera::new();
        let hill_pt = cam
            .cursor_ground_point(bottom_left, win, &map)
            .expect("cursor should hit hill");
        assert!(hill_pt.y > 4.0, "expected cursor to hit elevated plateau, got y={}", hill_pt.y);
        let px_before = cam.project(hill_pt, w, h).expect("hilltop projects");

        let mut input = FrameInput::default();
        input.window_size = win;
        input.mouse_pos = bottom_left;
        input.scroll = 1.0;
        cam.update(0.05, &input, &map);

        assert!(cam.focus.x < 0.0 && cam.focus.z > 0.0);
        // While focus is still in the flat valley, the hilltop stays pinned right under the cursor
        let px_after = cam.project(hill_pt, w, h).expect("hilltop still projects");
        assert!(
            (px_after.x - px_before.x).abs() < 1e-2 && (px_after.y - px_before.y).abs() < 1e-2,
            "elevated point drifted: ({}, {}) -> ({}, {})",
            px_before.x,
            px_before.y,
            px_after.x,
            px_after.y
        );
    }
}