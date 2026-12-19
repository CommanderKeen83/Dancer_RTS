// src/render/camera.rs
use sola_raylib::prelude::*;
use crate::config::{INTERNAL_HEIGHT, INTERNAL_WIDTH};
use crate::input::FrameInput;
use crate::sim::map::Map;

const PITCH_DEG: f32 = 58.0;   // angle down from horizontal, TA-like steep view
const FOV_Y: f32 = 45.0;
const MIN_DIST: f32 = 8.0;
const MAX_DIST: f32 = 60.0;
const PAN_SPEED: f32 = 1.2;    // world units per second, per unit of distance
const ZOOM_STEP: f32 = 3.0;    // distance change per scroll notch
const ZOOM_SMOOTH: f32 = 10.0; // higher = snappier
// How far from screen center (in NDC, 0..1) a map edge may stop at the pan limit.
// 0.65 leaves 17.5% of the viewport showing the map on both top and bottom edges.
const MAX_EDGE_NDC: f32 = 0.65;

pub struct GameCamera {
    focus: Vector3,        // ground point the camera looks at
    distance: f32,         // current distance from focus
    target_distance: f32,  // where zoom is heading (smoothed)
    yaw: f32,              // radians, 0 = north up. Fixed for now, but ready for rotation.
}

impl GameCamera {
    pub fn new() -> Self {
        Self {
            focus: Vector3::new(0.0, 0.0, 0.0),
            distance: 30.0,
            target_distance: 30.0,
            yaw: 0.0,
        }
    }

    pub fn update(&mut self, dt: f32, input: &FrameInput, map: &Map) {
        // Zoom: scroll changes the target, the actual distance eases toward it
        self.target_distance = (self.target_distance - input.scroll * ZOOM_STEP)
            .clamp(MIN_DIST, MAX_DIST);
        let t = 1.0 - (-ZOOM_SMOOTH * dt).exp(); // frame-rate independent easing
        self.distance += (self.target_distance - self.distance) * t;

        // Pan on the ground plane, scaled by distance so it feels the same at any zoom
        let (sin_y, cos_y) = self.yaw.sin_cos();
        let speed = PAN_SPEED * self.distance * dt;
        let dx = input.pan.x * cos_y - input.pan.y * sin_y;
        let dz = input.pan.x * sin_y + input.pan.y * cos_y;
        self.focus.x += dx * speed;
        self.focus.z += dz * speed;

        self.clamp_to_map(map);
        let target_y = map.height_at(self.focus.x, self.focus.z);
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

    #[test]
    fn ray_and_project_are_inverses() {
        let w = INTERNAL_WIDTH as f32;
        let h = INTERNAL_HEIGHT as f32;
        for dist in [MIN_DIST, 30.0, MAX_DIST] {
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

        for dist in [MIN_DIST, 30.0, MAX_DIST] {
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

        for dist in [MIN_DIST, 30.0, MAX_DIST] {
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
}