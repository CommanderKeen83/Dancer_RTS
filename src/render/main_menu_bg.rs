use std::fs;
use std::path::Path;

use sola_raylib::ffi;
use sola_raylib::prelude::*;

use crate::config::{INTERNAL_HEIGHT, INTERNAL_WIDTH};
use crate::render::unit_models::MeshBatch;

const MENU_SCENE_PATH: &str = "assets/main_menu_scene.glb";

/// Very slow continuous rotation of the strange planet around its Y axis (~1 revolution every 105 s).
pub const PLANET_SPIN_RAD_PER_SEC: f32 = 0.06;

/// Vertex shader for nocturnal valley terrain and the Heavy Tank.
const MENU_LIT_VERTEX_SHADER: &str = r#"#version 330

in vec3 vertexPosition;
in vec3 vertexNormal;
in vec4 vertexColor;

uniform mat4 mvp;
uniform mat4 matModel;

out vec3 fragWorldPos;
out vec3 fragNormal;
out vec4 fragColor;

void main() {
    vec4 wp = matModel * vec4(vertexPosition, 1.0);
    fragWorldPos = wp.xyz;
    fragNormal = normalize(mat3(matModel) * vertexNormal);
    fragColor = vertexColor;
    gl_Position = mvp * vec4(vertexPosition, 1.0);
}
"#;

/// Fragment shader for the twilight valley hills, mossy stones, and grass tufts.
/// Keeps the valley deeply nocturnal while preserving hill silhouettes, cool moonlight grazing,
/// and a warm golden headlight pool on the grass directly ahead of the Heavy Tank.
const MENU_TERRAIN_FRAGMENT_SHADER: &str = r#"#version 330

in vec3 fragWorldPos;
in vec3 fragNormal;
in vec4 fragColor;

uniform vec4 colDiffuse;

out vec4 finalColor;

void main() {
    vec3 n = normalize(fragNormal);
    vec3 moonDir = normalize(vec3(0.42, 0.72, 0.55));
    vec3 fillDir = normalize(vec3(-0.55, 0.52, 0.65));

    float moon = max(dot(n, moonDir), 0.0);
    float fill = max(dot(n, fillDir), 0.0);
    float hemi = 0.5 + 0.5 * n.y;

    // Deep midnight ambient + subtle moonlight grazing on hill crests
    vec3 light = vec3(0.14, 0.13, 0.21)
        + vec3(0.05, 0.06, 0.10) * hemi
        + vec3(0.15, 0.19, 0.26) * moon
        + vec3(0.04, 0.04, 0.08) * fill;

    // Warm golden glow pool cast onto the dark grassy terrace ahead of the Heavy Tank's headlights
    vec3 hlPoolCenter = vec3(3.45, 7.35, -15.35);
    vec3 toPool = fragWorldPos - hlPoolCenter;
    float d2 = dot(toPool, toPool);
    float hlGlow = exp(-d2 * 0.26) * max(n.y, 0.0);

    vec3 base = fragColor.rgb * colDiffuse.rgb;
    vec3 color = base * light + base * vec3(1.15, 0.80, 0.30) * hlGlow * 0.92;
    finalColor = vec4(clamp(color, 0.0, 1.0), fragColor.a * colDiffuse.a);
}
"#;

/// Fragment shader for the hero Heavy Tank on the foreground terrace:
/// deep nocturnal armor shading with cool moonlight key, cyan-emerald planetary rim highlight,
/// and warm golden bounce from the tank's own headlights.
const MENU_TANK_FRAGMENT_SHADER: &str = r#"#version 330

in vec3 fragWorldPos;
in vec3 fragNormal;
in vec4 fragColor;

uniform vec4 colDiffuse;

out vec4 finalColor;

void main() {
    vec3 n = normalize(fragNormal);
    vec3 viewDir = normalize(vec3(0.0, 12.0, 0.0) - fragWorldPos);
    vec3 moonDir = normalize(vec3(0.45, 0.72, -0.52));
    vec3 frontFill = normalize(vec3(-0.58, 0.45, 0.68));
    vec3 rimDir = normalize(vec3(0.52, 0.62, -0.58));

    float ndotl = max(dot(n, moonDir), 0.0);
    float nfill = max(dot(n, frontFill), 0.0);
    float fresnel = pow(1.0 - max(dot(n, viewDir), 0.0), 3.0);
    float rimMask = max(dot(n, rimDir), 0.0) * 0.65 + 0.35;
    float hemi = 0.5 + 0.5 * n.y;

    // Subtle warm bounce on lower front glacis from headlights
    vec3 bounceDir = normalize(vec3(-0.75, -0.25, 0.60));
    float warmBounce = max(dot(n, bounceDir), 0.0) * 0.22;

    vec3 base = fragColor.rgb * colDiffuse.rgb;
    vec3 shade = vec3(0.07, 0.08, 0.12)
        + vec3(0.05, 0.06, 0.09) * hemi
        + vec3(0.24, 0.29, 0.36) * ndotl
        + vec3(0.09, 0.10, 0.15) * nfill
        + vec3(0.92, 0.66, 0.26) * warmBounce;

    vec3 rim = vec3(0.20, 0.58, 0.50) * fresnel * rimMask * 0.42;
    vec3 color = base * shade + rim;
    finalColor = vec4(clamp(color, 0.0, 1.0), fragColor.a * colDiffuse.a);
}
"#;

/// Vertex shader for the slowly Y-rotating Strange Planet: passes local position (rotates with
/// the planet so wavy green/blue bands revolve) and world normal (keeps right-side crescent shadow fixed).
const MENU_PLANET_VERTEX_SHADER: &str = r#"#version 330

in vec3 vertexPosition;
in vec3 vertexNormal;

uniform mat4 mvp;
uniform mat4 matModel;

out vec3 fragLocalPos;
out vec3 fragWorldNormal;
out vec3 fragWorldPos;

void main() {
    fragLocalPos = vertexPosition;
    fragWorldNormal = normalize(mat3(matModel) * vertexNormal);
    vec4 wp = matModel * vec4(vertexPosition, 1.0);
    fragWorldPos = wp.xyz;
    gl_Position = mvp * vec4(vertexPosition, 1.0);
}
"#;

/// Procedural banded alien planet fragment shader:
/// alternating wavy vivid green and cobalt-blue horizontal bands rotating around the local Y axis,
/// with a world-space dark crescent shadow on the right limb and subtle emerald atmospheric rim.
const MENU_PLANET_FRAGMENT_SHADER: &str = r#"#version 330

in vec3 fragLocalPos;
in vec3 fragWorldNormal;
in vec3 fragWorldPos;

out vec4 finalColor;

float hash31(vec3 p) {
    p = fract(p * 0.1031);
    p += dot(p, p.yzx + 33.33);
    return fract((p.x + p.y) * p.z);
}

float vnoise(vec3 p) {
    vec3 i = floor(p);
    vec3 f = fract(p);
    f = f * f * (3.0 - 2.0 * f);

    float n000 = hash31(i + vec3(0.0, 0.0, 0.0));
    float n100 = hash31(i + vec3(1.0, 0.0, 0.0));
    float n010 = hash31(i + vec3(0.0, 1.0, 0.0));
    float n110 = hash31(i + vec3(1.0, 1.0, 0.0));
    float n001 = hash31(i + vec3(0.0, 0.0, 1.0));
    float n101 = hash31(i + vec3(1.0, 0.0, 1.0));
    float n011 = hash31(i + vec3(0.0, 1.0, 1.0));
    float n111 = hash31(i + vec3(1.0, 1.0, 1.0));

    float nx00 = mix(n000, n100, f.x);
    float nx10 = mix(n010, n110, f.x);
    float nx01 = mix(n001, n101, f.x);
    float nx11 = mix(n011, n111, f.x);
    float nxy0 = mix(nx00, nx10, f.y);
    float nxy1 = mix(nx01, nx11, f.y);
    return mix(nxy0, nxy1, f.z);
}

float fbm(vec3 p) {
    float v = 0.0;
    float a = 0.5;
    for (int i = 0; i < 4; i++) {
        v += a * vnoise(p);
        p = p * 2.03 + vec3(17.1, 31.7, 11.3);
        a *= 0.5;
    }
    return v;
}

vec3 bandColor(float t) {
    vec3 cBlue    = vec3(0.06, 0.28, 0.66);
    vec3 cBlueHi  = vec3(0.09, 0.38, 0.78);
    vec3 cGreen   = vec3(0.24, 0.65, 0.12);
    vec3 cGreenDk = vec3(0.15, 0.48, 0.09);

    // Crisp undulating horizontal alien green & royal-blue bands
    if (t < 0.12) return cGreen;
    if (t < 0.14) return mix(cGreen, cBlue, (t - 0.12) / 0.02);
    if (t < 0.25) return mix(cBlue, cBlueHi, (t - 0.14) / 0.11);
    if (t < 0.27) return mix(cBlueHi, cGreen, (t - 0.25) / 0.02);
    if (t < 0.39) return cGreen;
    if (t < 0.41) return mix(cGreen, cBlue, (t - 0.39) / 0.02);
    if (t < 0.51) return mix(cBlue, cBlueHi, (t - 0.41) / 0.10);
    if (t < 0.53) return mix(cBlueHi, cGreen, (t - 0.51) / 0.02);
    if (t < 0.63) return mix(cGreen, cGreenDk, (t - 0.53) / 0.10);
    if (t < 0.65) return mix(cGreenDk, cBlue, (t - 0.63) / 0.02);
    if (t < 0.84) return mix(cBlue, cBlueHi, (t - 0.65) / 0.19);
    if (t < 0.86) return mix(cBlueHi, cGreen, (t - 0.84) / 0.02);
    if (t < 0.94) return mix(cGreen, cGreenDk, (t - 0.86) / 0.08);
    return cGreen;
}

void main() {
    // Normalize local sphere position; local Y is the polar spin axis!
    vec3 lp = fragLocalPos;
    float r = max(length(lp), 0.001);
    vec3 dir = lp / r;

    float n1 = (fbm(dir * 3.1 + vec3(1.3, 0.0, 2.7)) - 0.5) * 0.42;
    float n2 = (fbm(dir * 7.8 + vec3(5.2, 1.9, 3.4)) - 0.5) * 0.14;
    float t = clamp((dir.y + n1 + n2) * 0.5 + 0.5, 0.0, 1.0);

    vec3 albedo = bandColor(t) * (0.86 + 0.16 * vnoise(dir * 9.0));

    // Fixed world-space crescent phase shadow on right ~25% of planet
    vec3 wn = normalize(fragWorldNormal);
    vec3 sunDir = normalize(vec3(-0.84, 0.16, 0.52));
    float phase = smoothstep(-0.04, 0.24, dot(wn, sunDir));
    vec3 shadowCol = vec3(0.028, 0.044, 0.040);
    vec3 lit = mix(shadowCol, albedo * 0.92, phase);

    // Subtle alien green atmospheric limb glow on the lit edge
    vec3 viewDir = normalize(vec3(0.0, 12.0, 0.0) - fragWorldPos);
    float rim = pow(1.0 - max(dot(wn, viewDir), 0.0), 3.2) * phase;
    lit += vec3(0.14, 0.60, 0.34) * rim * 0.22;

    finalColor = vec4(clamp(lit, 0.0, 1.0), 1.0);
}
"#;

/// Unlit vertex-colored emissive shader for shimmering stars, fireflies, and tank headlights/optics.
const MENU_EMISSIVE_VERTEX_SHADER: &str = r#"#version 330

in vec3 vertexPosition;
in vec4 vertexColor;

uniform mat4 mvp;

out vec4 fragColor;

void main() {
    fragColor = vertexColor;
    gl_Position = mvp * vec4(vertexPosition, 1.0);
}
"#;

const MENU_EMISSIVE_FRAGMENT_SHADER: &str = r#"#version 330

in vec4 fragColor;
uniform vec4 colDiffuse;
out vec4 finalColor;

void main() {
    finalColor = fragColor * colDiffuse;
}
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StarKind {
    Hero,
    Beacon,
    Sparkle,
    Background,
    Firefly,
}

#[derive(Debug)]
pub struct ShimmerStarData {
    pub kind: StarKind,
    pub position: [f32; 3],
    pub base_scale: [f32; 3],
    pub color: [u8; 3],
    pub phase: f32,
    pub freq: f32,
    pub scale_amp: f32,
    pub bright_amp: f32,
    pub custom_mesh: Option<MeshBatch>,
}

/// CPU-side parsed main menu 3D scene (Raylib-free so it can be unit-tested headless).
#[derive(Debug)]
pub struct MainMenuSceneData {
    pub camera_pos: [f32; 3],
    pub camera_target: [f32; 3],
    pub camera_fovy_deg: f32,
    pub terrain_lit: Vec<MeshBatch>,
    pub tank_lit: Vec<MeshBatch>,
    pub tank_emissive: Vec<MeshBatch>,
    pub planet_mesh: Vec<MeshBatch>,
    pub planet_pos: [f32; 3],
    pub planet_tilt: [f32; 4],
    pub stars: Vec<ShimmerStarData>,
    pub tank_headlight_world_positions: Vec<[f32; 3]>,
}

/// Evaluates organic two-harmonic shimmer factor around 1.0 for a star at elapsed `time` seconds.
pub fn star_shimmer_wave(time: f32, phase: f32, freq: f32) -> f32 {
    let w1 = (time * freq + phase).sin();
    let w2 = 0.35 * (time * freq * 2.0 + phase * 1.7).sin();
    (w1 + w2) / 1.35
}

/// GPU-backed animated 3D background renderer for the Main Menu.
pub struct MainMenuBgRenderer {
    camera_pos: Vector3,
    camera_target: Vector3,
    camera_fovy_deg: f32,
    terrain_models: Vec<Model>,
    tank_lit_models: Vec<Model>,
    tank_emissive_models: Vec<Model>,
    planet_models: Vec<Model>,
    planet_pos: Vector3,
    planet_tilt: [f32; 4],
    star_orb_model: Model,
    stars: Vec<GpuShimmerStar>,
    tank_headlights: Vec<Vector3>,
    _terrain_shader: Option<Shader>,
    _tank_shader: Option<Shader>,
    _planet_shader: Option<Shader>,
    _emissive_shader: Option<Shader>,
    default_shader: Option<ffi::Shader>,
}

struct GpuShimmerStar {
    kind: StarKind,
    position: Vector3,
    base_scale: Vector3,
    color: [u8; 3],
    phase: f32,
    freq: f32,
    scale_amp: f32,
    bright_amp: f32,
    custom_model: Option<Model>,
}

impl MainMenuBgRenderer {
    pub fn new(rl: &mut RaylibHandle, thread: &RaylibThread) -> Self {
        let data = load_main_menu_scene_glb(Path::new(MENU_SCENE_PATH))
            .expect("failed to load assets/main_menu_scene.glb");

        let terrain_shader = load_valid_shader(rl, thread, MENU_LIT_VERTEX_SHADER, MENU_TERRAIN_FRAGMENT_SHADER);
        let tank_shader = load_valid_shader(rl, thread, MENU_LIT_VERTEX_SHADER, MENU_TANK_FRAGMENT_SHADER);
        let planet_shader = load_valid_shader(rl, thread, MENU_PLANET_VERTEX_SHADER, MENU_PLANET_FRAGMENT_SHADER);
        let emissive_shader = load_valid_shader(rl, thread, MENU_EMISSIVE_VERTEX_SHADER, MENU_EMISSIVE_FRAGMENT_SHADER);

        let mut default_shader = None;
        let terrain_models = upload_batches(rl, thread, &data.terrain_lit, terrain_shader.as_ref(), &mut default_shader);
        let tank_lit_models = upload_batches(rl, thread, &data.tank_lit, tank_shader.as_ref(), &mut default_shader);
        let tank_emissive_models = upload_batches(rl, thread, &data.tank_emissive, emissive_shader.as_ref(), &mut default_shader);
        let planet_models = upload_batches(rl, thread, &data.planet_mesh, planet_shader.as_ref(), &mut default_shader);

        let orb_batch = build_unit_icosphere_batch();
        let mut star_orb_model = upload_batch(rl, thread, &orb_batch);
        attach_shader(&mut star_orb_model, emissive_shader.as_ref(), &mut default_shader);

        let mut stars = Vec::with_capacity(data.stars.len());
        for s in data.stars {
            let custom_model = s.custom_mesh.as_ref().map(|b| {
                let mut m = upload_batch(rl, thread, b);
                attach_shader(&mut m, emissive_shader.as_ref(), &mut default_shader);
                m
            });
            stars.push(GpuShimmerStar {
                kind: s.kind,
                position: Vector3::new(s.position[0], s.position[1], s.position[2]),
                base_scale: Vector3::new(s.base_scale[0], s.base_scale[1], s.base_scale[2]),
                color: s.color,
                phase: s.phase,
                freq: s.freq,
                scale_amp: s.scale_amp,
                bright_amp: s.bright_amp,
                custom_model,
            });
        }

        let tank_headlights = data
            .tank_headlight_world_positions
            .into_iter()
            .map(|p| Vector3::new(p[0], p[1], p[2]))
            .collect();

        Self {
            camera_pos: Vector3::new(data.camera_pos[0], data.camera_pos[1], data.camera_pos[2]),
            camera_target: Vector3::new(data.camera_target[0], data.camera_target[1], data.camera_target[2]),
            camera_fovy_deg: data.camera_fovy_deg,
            terrain_models,
            tank_lit_models,
            tank_emissive_models,
            planet_models,
            planet_pos: Vector3::new(data.planet_pos[0], data.planet_pos[1], data.planet_pos[2]),
            planet_tilt: data.planet_tilt,
            star_orb_model,
            stars,
            tank_headlights,
            _terrain_shader: terrain_shader,
            _tank_shader: tank_shader,
            _planet_shader: planet_shader,
            _emissive_shader: emissive_shader,
            default_shader,
        }
    }

    pub fn camera(&self) -> Camera3D {
        Camera3D::perspective(
            self.camera_pos,
            self.camera_target,
            Vector3::new(0.0, 1.0, 0.0),
            self.camera_fovy_deg,
        )
    }

    /// Renders the live animated 3D night scene into the active 2D texture target (`INTERNAL_WIDTH x INTERNAL_HEIGHT`).
    pub fn draw_into_target(&mut self, t: &mut RaylibTextureMode<'_, RaylibDrawHandle<'_>>, time: f32) {
        // 1. Clear BOTH color and depth buffers! Without clear_background, the FBO depth buffer
        //    remains uncleared (0.0) and rejects all 3D geometry (terrain, planet, tank, 3D stars).
        t.clear_background(Color::new(11, 8, 20, 255));

        // 2. Draw deep midnight-indigo vertical sky gradient without writing to the depth buffer.
        unsafe {
            ffi::rlDrawRenderBatchActive();
            ffi::rlDisableDepthMask();
        }
        t.draw_rectangle_gradient_v(
            0,
            0,
            INTERNAL_WIDTH,
            INTERNAL_HEIGHT,
            Color::new(11, 8, 20, 255),
            Color::new(20, 15, 32, 255),
        );
        unsafe {
            ffi::rlDrawRenderBatchActive();
            ffi::rlEnableDepthMask();
        }

        let cam = self.camera();

        // Update the Strange Planet's transform: axial tilt + very slow continuous rotation around its Y axis!
        let spin_angle = time * PLANET_SPIN_RAD_PER_SEC;
        let planet_rot = mat4_mul(quat_to_mat4(self.planet_tilt), mat4_rotate_y(spin_angle));
        let rl_planet_mat = to_raylib_matrix(planet_rot);
        for m in &mut self.planet_models {
            m.as_mut().transform = rl_planet_mat;
        }

        {
            let mut d3 = t.begin_mode3D(cam);

            // Strange Planet slowly rotating around its Y axis
            for m in &self.planet_models {
                d3.draw_model(m, self.planet_pos, 1.0, Color::WHITE);
            }

            // Shimmering 3D stars & fireflies
            for star in &mut self.stars {
                let wave = star_shimmer_wave(time, star.phase, star.freq);
                let scale_mul = 1.0 + star.scale_amp * wave;
                let bright_mul = (1.0 + star.bright_amp * wave).clamp(0.55, 1.35);

                let tint = Color::new(
                    (star.color[0] as f32 * bright_mul).round().clamp(0.0, 255.0) as u8,
                    (star.color[1] as f32 * bright_mul).round().clamp(0.0, 255.0) as u8,
                    (star.color[2] as f32 * bright_mul).round().clamp(0.0, 255.0) as u8,
                    255,
                );

                let mut pos = star.position;
                if star.kind == StarKind::Firefly {
                    pos.x += 0.045 * (time * star.freq + star.phase).sin();
                    pos.y += 0.055 * (time * star.freq * 0.8 + star.phase).cos();
                }

                let sx = star.base_scale.x * scale_mul;
                let sy = star.base_scale.y * scale_mul;
                let sz = star.base_scale.z * scale_mul;

                if let Some(custom) = &mut star.custom_model {
                    custom.as_mut().transform = to_raylib_matrix(mat4_scale(sx, sy, sz));
                    d3.draw_model(custom, pos, 1.0, tint);
                } else {
                    self.star_orb_model.as_mut().transform = to_raylib_matrix(mat4_scale(sx, sy, sz));
                    d3.draw_model(&self.star_orb_model, pos, 1.0, tint);
                }
            }

            // Sculpted layered 3D twilight valley hills, mossy stones, and grass tufts (double-sided in GLB)
            unsafe {
                ffi::rlDrawRenderBatchActive();
                ffi::rlDisableBackfaceCulling();
            }
            for m in &self.terrain_models {
                d3.draw_model(m, Vector3::zero(), 1.0, Color::WHITE);
            }

            // Hero Heavy Tank (lit armor + glowing golden headlights & cyan optics)
            for m in &self.tank_lit_models {
                d3.draw_model(m, Vector3::zero(), 1.0, Color::WHITE);
            }
            for m in &self.tank_emissive_models {
                d3.draw_model(m, Vector3::zero(), 1.0, Color::WHITE);
            }
            unsafe {
                ffi::rlDrawRenderBatchActive();
                ffi::rlEnableBackfaceCulling();
            }
        }

        // Subtle additive soft bloom halos over shimmering stars, fireflies, and tank headlights
        // projected into the low-res target so they glow softly like the Blender compositor Bloom!
        unsafe {
            ffi::BeginBlendMode(BlendMode::BLEND_ADDITIVE as i32);
        }
        for star in &self.stars {
            if star.kind == StarKind::Background {
                continue;
            }
            let wave = star_shimmer_wave(time, star.phase, star.freq);
            let glow_mul = (0.72 + 0.35 * wave).clamp(0.35, 1.15);
            let mut pos = star.position;
            if star.kind == StarKind::Firefly {
                pos.x += 0.045 * (time * star.freq + star.phase).sin();
                pos.y += 0.055 * (time * star.freq * 0.8 + star.phase).cos();
            }
            let Some(sp) = project_to_lowres(pos, cam) else {
                continue;
            };
            if sp.x < -20.0 || sp.x > INTERNAL_WIDTH as f32 + 20.0 || sp.y < -20.0 || sp.y > INTERNAL_HEIGHT as f32 + 20.0 {
                continue;
            }
            let (outer_r, outer_a, inner_r, inner_a) = match star.kind {
                StarKind::Beacon => (13.0 * glow_mul, 44.0, 6.0 * glow_mul, 92.0),
                StarKind::Hero => (7.5 * glow_mul, 32.0, 3.6 * glow_mul, 70.0),
                StarKind::Firefly => (8.0 * glow_mul, 38.0, 3.5 * glow_mul, 84.0),
                StarKind::Sparkle => (4.5 * glow_mul, 24.0, 2.2 * glow_mul, 55.0),
                StarKind::Background => continue,
            };
            let c_outer = Color::new(star.color[0], star.color[1], star.color[2], (outer_a * glow_mul).min(255.0) as u8);
            let c_inner = Color::new(star.color[0], star.color[1], star.color[2], (inner_a * glow_mul).min(255.0) as u8);
            t.draw_circle_gradient(sp.x as i32, sp.y as i32, outer_r, c_outer, Color::new(star.color[0], star.color[1], star.color[2], 0));
            t.draw_circle_gradient(sp.x as i32, sp.y as i32, inner_r, c_inner, Color::new(star.color[0], star.color[1], star.color[2], 0));
        }

        for &hl in &self.tank_headlights {
            if let Some(sp) = project_to_lowres(hl, cam) {
                let c_hl = Color::new(255, 214, 110, 58);
                t.draw_circle_gradient(sp.x as i32, sp.y as i32, 12.0, c_hl, Color::new(255, 190, 70, 0));
            }
        }
        unsafe {
            ffi::EndBlendMode();
        }
    }
}

impl Drop for MainMenuBgRenderer {
    fn drop(&mut self) {
        if let Some(def) = self.default_shader {
            for m in self
                .terrain_models
                .iter_mut()
                .chain(self.tank_lit_models.iter_mut())
                .chain(self.tank_emissive_models.iter_mut())
                .chain(self.planet_models.iter_mut())
            {
                if let Some(mat) = m.materials_mut().first_mut() {
                    mat.as_mut().shader = def;
                }
            }
            if let Some(mat) = self.star_orb_model.materials_mut().first_mut() {
                mat.as_mut().shader = def;
            }
            for s in &mut self.stars {
                if let Some(cm) = &mut s.custom_model {
                    if let Some(mat) = cm.materials_mut().first_mut() {
                        mat.as_mut().shader = def;
                    }
                }
            }
        }
    }
}

fn project_to_lowres(world_pos: Vector3, cam: Camera3D) -> Option<Vector2> {
    let fwd = normalize3([
        cam.target.x - cam.position.x,
        cam.target.y - cam.position.y,
        cam.target.z - cam.position.z,
    ]);
    let up_ref = [cam.up.x, cam.up.y, cam.up.z];
    let right = normalize3(cross3(fwd, up_ref));
    let up = cross3(right, fwd);
    let rel = [
        world_pos.x - cam.position.x,
        world_pos.y - cam.position.y,
        world_pos.z - cam.position.z,
    ];
    let z = dot3(rel, fwd);
    if z <= 0.05 {
        return None;
    }
    let w = INTERNAL_WIDTH as f32;
    let h = INTERNAL_HEIGHT as f32;
    let f = 1.0 / (cam.fovy.to_radians() * 0.5).tan();
    let ndc_x = dot3(rel, right) * f / (w / h) / z;
    let ndc_y = dot3(rel, up) * f / z;
    Some(Vector2::new((ndc_x + 1.0) * 0.5 * w, (1.0 - ndc_y) * 0.5 * h))
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn load_valid_shader(
    rl: &mut RaylibHandle,
    thread: &RaylibThread,
    vs: &str,
    fs: &str,
) -> Option<Shader> {
    rl.load_shader_from_memory(thread, Some(vs), Some(fs))
        .ok()
        .filter(|s| unsafe {
            let raw = *s.as_ref();
            ffi::IsShaderValid(raw) && raw.id != ffi::rlGetShaderIdDefault()
        })
}

fn attach_shader(model: &mut Model, shader: Option<&Shader>, default_shader: &mut Option<ffi::Shader>) {
    if let Some(sh) = shader {
        if let Some(mat) = model.materials_mut().first_mut() {
            if default_shader.is_none() {
                *default_shader = Some(mat.as_mut().shader);
            }
            mat.as_mut().shader = *sh.as_ref();
        }
    }
}

fn upload_batches(
    rl: &mut RaylibHandle,
    thread: &RaylibThread,
    batches: &[MeshBatch],
    shader: Option<&Shader>,
    default_shader: &mut Option<ffi::Shader>,
) -> Vec<Model> {
    batches
        .iter()
        .filter(|b| !b.vertices.is_empty() && !b.indices.is_empty())
        .map(|b| {
            let mut m = upload_batch(rl, thread, b);
            attach_shader(&mut m, shader, default_shader);
            m
        })
        .collect()
}

fn upload_batch(rl: &mut RaylibHandle, thread: &RaylibThread, batch: &MeshBatch) -> Model {
    let mut vertices = Vec::with_capacity(batch.vertices.len() * 3);
    let mut normals = Vec::with_capacity(batch.normals.len() * 3);
    let mut colors = Vec::with_capacity(batch.colors.len() * 4);
    for ((v, n), c) in batch
        .vertices
        .iter()
        .zip(batch.normals.iter())
        .zip(batch.colors.iter())
    {
        vertices.extend_from_slice(v);
        normals.extend_from_slice(n);
        colors.extend_from_slice(c);
    }

    unsafe {
        let mut raw: ffi::Mesh = std::mem::zeroed();
        raw.vertexCount = batch.vertices.len() as i32;
        raw.triangleCount = (batch.indices.len() / 3) as i32;
        raw.vertices = mem_alloc_copy(&vertices);
        raw.normals = mem_alloc_copy(&normals);
        raw.colors = mem_alloc_copy(&colors);
        raw.indices = mem_alloc_copy(&batch.indices);
        ffi::UploadMesh(&mut raw, false);

        let weak = WeakMesh::from_raw(raw);
        rl.load_model_from_mesh(thread, weak)
            .expect("failed to upload main menu 3D mesh")
    }
}

unsafe fn mem_alloc_copy<T: Copy>(src: &[T]) -> *mut T {
    let bytes = std::mem::size_of_val(src) as u32;
    let ptr = unsafe { ffi::MemAlloc(bytes) } as *mut T;
    assert!(!ptr.is_null(), "raylib MemAlloc failed");
    unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), ptr, src.len()) };
    ptr
}

/// Low-poly smooth unit sphere mesh shared across all shimmering stars & fireflies.
fn build_unit_icosphere_batch() -> MeshBatch {
    let stacks = 8usize;
    let slices = 12usize;
    let mut batch = MeshBatch::default();

    for i in 0..=stacks {
        let phi = std::f32::consts::PI * (i as f32 / stacks as f32);
        let y = phi.cos();
        let sin_p = phi.sin();
        for j in 0..=slices {
            let theta = std::f32::consts::TAU * (j as f32 / slices as f32);
            let x = sin_p * theta.cos();
            let z = sin_p * theta.sin();
            batch.vertices.push([x, y, z]);
            batch.normals.push([x, y, z]);
            batch.colors.push([255, 255, 255, 255]);
        }
    }

    let stride = slices + 1;
    for i in 0..stacks {
        for j in 0..slices {
            let a = (i * stride + j) as u16;
            let b = ((i + 1) * stride + j) as u16;
            let c = ((i + 1) * stride + j + 1) as u16;
            let d = (i * stride + j + 1) as u16;
            batch.indices.extend_from_slice(&[a, b, d, b, c, d]);
        }
    }
    batch
}

// ---------------------------------------------------------------------------
// Headless GLB scene loader for `assets/main_menu_scene.glb`
// ---------------------------------------------------------------------------

pub fn load_main_menu_scene_glb(path: &Path) -> Result<MainMenuSceneData, String> {
    let bytes = fs::read(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    parse_main_menu_scene_glb(&bytes)
}

pub fn parse_main_menu_scene_glb(bytes: &[u8]) -> Result<MainMenuSceneData, String> {
    let (json_bytes, bin) = split_glb(bytes)?;
    let root = Json::parse(json_bytes)?;
    let nodes = root.get("nodes").and_then(Json::as_arr).ok_or("GLB missing nodes")?;
    let meshes = root.get("meshes").and_then(Json::as_arr).ok_or("GLB missing meshes")?;
    let accessors = root.get("accessors").and_then(Json::as_arr).ok_or("GLB missing accessors")?;
    let buffer_views = root.get("bufferViews").and_then(Json::as_arr).ok_or("GLB missing bufferViews")?;
    let materials = root.get("materials").and_then(Json::as_arr).map(Vec::as_slice).unwrap_or(&[]);
    let cameras = root.get("cameras").and_then(Json::as_arr).map(Vec::as_slice).unwrap_or(&[]);

    // Collect top-level scene roots
    let scene_idx = root.get("scene").and_then(Json::as_usize).unwrap_or(0);
    let roots: Vec<usize> = root
        .get("scenes")
        .and_then(Json::as_arr)
        .and_then(|s| s.get(scene_idx))
        .and_then(|s| s.get("nodes"))
        .and_then(Json::as_arr)
        .map(|arr| arr.iter().filter_map(Json::as_usize).collect())
        .unwrap_or_default();

    let mut out = MainMenuSceneData {
        camera_pos: [0.0, 12.0, 0.0],
        camera_target: [0.0, 11.74, -10.0],
        camera_fovy_deg: 32.27,
        terrain_lit: Vec::new(),
        tank_lit: Vec::new(),
        tank_emissive: Vec::new(),
        planet_mesh: Vec::new(),
        planet_pos: [56.16, 52.22, -241.14],
        planet_tilt: [0.0609, 0.1336, 0.0623, 0.9872],
        stars: Vec::new(),
        tank_headlight_world_positions: Vec::new(),
    };

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Branch {
        Root,
        Tank,
    }

    #[allow(clippy::too_many_arguments)]
    fn visit(
        node_idx: usize,
        parent_mat: Mat4,
        branch: Branch,
        nodes: &[Json],
        meshes: &[Json],
        accessors: &[Json],
        buffer_views: &[Json],
        materials: &[Json],
        cameras: &[Json],
        bin: &[u8],
        out: &mut MainMenuSceneData,
    ) -> Result<(), String> {
        let node = nodes.get(node_idx).ok_or("node index out of bounds")?;
        let name = node.get("name").and_then(Json::as_str).unwrap_or("");
        let local_mat = node_local_mat4(node);
        let world_mat = mat4_mul(parent_mat, local_mat);

        // Camera node
        if name == "MainCamera" || node.get("camera").is_some() {
            let pos = mat4_transform_point(world_mat, [0.0, 0.0, 0.0]);
            let fwd_pt = mat4_transform_point(world_mat, [0.0, 0.0, -10.0]);
            out.camera_pos = pos;
            out.camera_target = fwd_pt;
            if let Some(ci) = node.get("camera").and_then(Json::as_usize) {
                if let Some(yfov) = cameras
                    .get(ci)
                    .and_then(|c| c.get("perspective"))
                    .and_then(|p| p.get("yfov"))
                    .and_then(Json::as_f32)
                {
                    out.camera_fovy_deg = yfov.to_degrees();
                }
            }
        }

        // StrangePlanet: keep vertices in local sphere space so we rotate smoothly around local Y!
        if name == "StrangePlanet" {
            out.planet_pos = mat4_transform_point(world_mat, [0.0, 0.0, 0.0]);
            if let Some(q) = read_vec4(node.get("rotation")) {
                out.planet_tilt = q;
            }
            if let Some(mi) = node.get("mesh").and_then(Json::as_usize) {
                append_mesh_prims(
                    mi,
                    MAT4_IDENTITY,
                    meshes,
                    accessors,
                    buffer_views,
                    materials,
                    bin,
                    &mut out.planet_mesh,
                    true,
                )?;
            }
            return Ok(());
        }

        // Shimmering stars & fireflies
        if let Some(star_kind) = classify_star_node(name) {
            let pos = mat4_transform_point(world_mat, [0.0, 0.0, 0.0]);
            let mut base_scale = read_vec3(node.get("scale")).unwrap_or([1.0, 1.0, 1.0]);
            let mut color = [255u8, 220, 140];
            let mut custom_mesh = None;

            if let Some(mi) = node.get("mesh").and_then(Json::as_usize) {
                if let Some(mesh) = meshes.get(mi) {
                    if let Some(prims) = mesh.get("primitives").and_then(Json::as_arr) {
                        if let Some(first) = prims.first() {
                            if let Some(mat_idx) = first.get("material").and_then(Json::as_usize) {
                                if let Some(mat) = materials.get(mat_idx) {
                                    color = extract_star_rgb(mat);
                                }
                            }
                            // Match the exact local radius of the Blender star/firefly mesh
                            // (e.g. Firefly_Mesh radius 0.052, BgStar_Mesh radius 0.22, StarOrb radius 1.0).
                            if star_kind != StarKind::Beacon {
                                if let Some(pos_idx) = first
                                    .get("attributes")
                                    .and_then(|a| a.get("POSITION"))
                                    .and_then(Json::as_usize)
                                {
                                    if let Ok(pts) = read_vec3_accessor(accessors, buffer_views, bin, pos_idx) {
                                        let mut max_r = 0.0_f32;
                                        for p in pts {
                                            let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
                                            if r > max_r {
                                                max_r = r;
                                            }
                                        }
                                        if max_r > 1e-4 {
                                            base_scale[0] *= max_r;
                                            base_scale[1] *= max_r;
                                            base_scale[2] *= max_r;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                // Preserve the custom 4-point diamond flare geometry for Star_TurquoiseBeacon!
                if star_kind == StarKind::Beacon {
                    let mut batches = Vec::new();
                    append_mesh_prims(
                        mi,
                        MAT4_IDENTITY,
                        meshes,
                        accessors,
                        buffer_views,
                        materials,
                        bin,
                        &mut batches,
                        true,
                    )?;
                    custom_mesh = batches.into_iter().next();
                }
            }

            let h = hash_name(name);
            let phase = (h % 1000) as f32 / 1000.0 * std::f32::consts::TAU;
            let (freq, scale_amp, bright_amp) = match star_kind {
                StarKind::Hero => (1.1 + ((h >> 10) % 100) as f32 * 0.014, 0.14, 0.26),
                StarKind::Beacon => (1.35, 0.16, 0.30),
                StarKind::Sparkle => (1.9 + ((h >> 10) % 100) as f32 * 0.018, 0.22, 0.35),
                StarKind::Background => (0.9 + ((h >> 10) % 100) as f32 * 0.016, 0.24, 0.30),
                StarKind::Firefly => (1.5 + ((h >> 10) % 100) as f32 * 0.012, 0.16, 0.32),
            };

            out.stars.push(ShimmerStarData {
                kind: star_kind,
                position: pos,
                base_scale,
                color,
                phase,
                freq,
                scale_amp,
                bright_amp,
                custom_mesh,
            });
            return Ok(());
        }

        let next_branch = if name == "HeavyTank_Root" {
            Branch::Tank
        } else {
            branch
        };

        if let Some(mi) = node.get("mesh").and_then(Json::as_usize) {
            if next_branch == Branch::Tank {
                let mesh = meshes.get(mi).ok_or("mesh index out of bounds")?;
                let prims = mesh.get("primitives").and_then(Json::as_arr).ok_or("mesh missing primitives")?;
                for prim in prims {
                    let mat = prim
                        .get("material")
                        .and_then(Json::as_usize)
                        .and_then(|i| materials.get(i));
                    let is_emissive = mat.is_some_and(material_is_emissive);
                    let target = if is_emissive {
                        &mut out.tank_emissive
                    } else {
                        &mut out.tank_lit
                    };
                    append_single_prim(
                        prim,
                        world_mat,
                        accessors,
                        buffer_views,
                        mat,
                        bin,
                        target,
                        false,
                    )?;
                }
                if name == "Details_HeadlightLenses" {
                    // Record approximate left & right headlight centers in world space for soft glow halos
                    let c = mat4_transform_point(world_mat, [0.0, 0.0, 0.0]);
                    let l = mat4_transform_point(world_mat, [-1.35, 0.0, 0.0]);
                    let r = mat4_transform_point(world_mat, [1.35, 0.0, 0.0]);
                    let _ = c;
                    out.tank_headlight_world_positions.push(l);
                    out.tank_headlight_world_positions.push(r);
                }
            } else {
                append_mesh_prims(
                    mi,
                    world_mat,
                    meshes,
                    accessors,
                    buffer_views,
                    materials,
                    bin,
                    &mut out.terrain_lit,
                    false,
                )?;
            }
        }

        if let Some(children) = node.get("children").and_then(Json::as_arr) {
            for ch in children {
                if let Some(ci) = ch.as_usize() {
                    visit(
                        ci,
                        world_mat,
                        next_branch,
                        nodes,
                        meshes,
                        accessors,
                        buffer_views,
                        materials,
                        cameras,
                        bin,
                        out,
                    )?;
                }
            }
        }
        Ok(())
    }

    for r in roots {
        visit(
            r,
            MAT4_IDENTITY,
            Branch::Root,
            nodes,
            meshes,
            accessors,
            buffer_views,
            materials,
            cameras,
            bin,
            &mut out,
        )?;
    }

    Ok(out)
}

fn classify_star_node(name: &str) -> Option<StarKind> {
    if name.starts_with("HeroStar_") {
        Some(StarKind::Hero)
    } else if name == "Star_TurquoiseBeacon" {
        Some(StarKind::Beacon)
    } else if name.starts_with("Sparkle_") {
        Some(StarKind::Sparkle)
    } else if name.starts_with("BgStar_") {
        Some(StarKind::Background)
    } else if name.starts_with("Firefly_") {
        Some(StarKind::Firefly)
    } else {
        None
    }
}

fn hash_name(name: &str) -> u32 {
    let mut h: u32 = 2166136261;
    for b in name.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(16777619);
    }
    h
}

fn material_is_emissive(mat: &Json) -> bool {
    let name = mat.get("name").and_then(Json::as_str).unwrap_or("");
    if name.contains("Headlight") || name.contains("Optics") {
        return true;
    }
    if let Some(em) = read_vec3(mat.get("emissiveFactor")) {
        let peak = em[0].max(em[1]).max(em[2]);
        let strength = mat
            .get("extensions")
            .and_then(|e| e.get("KHR_materials_emissive_strength"))
            .and_then(|k| k.get("emissiveStrength"))
            .and_then(Json::as_f32)
            .unwrap_or(1.0);
        peak * strength > 1.2
    } else {
        false
    }
}

fn extract_star_rgb(mat: &Json) -> [u8; 3] {
    if let Some(em) = read_vec3(mat.get("emissiveFactor")) {
        let peak = em[0].max(em[1]).max(em[2]);
        if peak > 0.01 {
            let scale = if peak < 0.9 { 0.95 / peak } else { 1.0 };
            return [
                linear_to_srgb_u8(em[0] * scale),
                linear_to_srgb_u8(em[1] * scale),
                linear_to_srgb_u8(em[2] * scale),
            ];
        }
    }
    [255, 225, 160]
}

fn extract_material_srgb(mat: Option<&Json>) -> [u8; 4] {
    let Some(mat) = mat else {
        return [255, 255, 255, 255];
    };
    if material_is_emissive(mat) {
        let rgb = extract_star_rgb(mat);
        return [rgb[0], rgb[1], rgb[2], 255];
    }
    if let Some(bc) = mat
        .get("pbrMetallicRoughness")
        .and_then(|p| p.get("baseColorFactor"))
        .and_then(|v| read_vec4(Some(v)))
    {
        return [
            linear_to_srgb_u8(bc[0]),
            linear_to_srgb_u8(bc[1]),
            linear_to_srgb_u8(bc[2]),
            (bc[3] * 255.0).round().clamp(0.0, 255.0) as u8,
        ];
    }
    [255, 255, 255, 255]
}

#[allow(clippy::too_many_arguments)]
fn append_mesh_prims(
    mesh_idx: usize,
    world_mat: Mat4,
    meshes: &[Json],
    accessors: &[Json],
    buffer_views: &[Json],
    materials: &[Json],
    bin: &[u8],
    target: &mut Vec<MeshBatch>,
    force_white: bool,
) -> Result<(), String> {
    let mesh = meshes.get(mesh_idx).ok_or("mesh index out of bounds")?;
    let prims = mesh.get("primitives").and_then(Json::as_arr).ok_or("mesh missing primitives")?;
    for prim in prims {
        let mat = prim
            .get("material")
            .and_then(Json::as_usize)
            .and_then(|i| materials.get(i));
        append_single_prim(prim, world_mat, accessors, buffer_views, mat, bin, target, force_white)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn append_single_prim(
    prim: &Json,
    world_mat: Mat4,
    accessors: &[Json],
    buffer_views: &[Json],
    mat: Option<&Json>,
    bin: &[u8],
    target: &mut Vec<MeshBatch>,
    force_white: bool,
) -> Result<(), String> {
    let attrs = prim.get("attributes").ok_or("primitive missing attributes")?;
    let pos_idx = attrs.get("POSITION").and_then(Json::as_usize).ok_or("primitive missing POSITION")?;
    let raw_pos = read_vec3_accessor(accessors, buffer_views, bin, pos_idx)?;
    let raw_norm = match attrs.get("NORMAL").and_then(Json::as_usize) {
        Some(ni) => read_vec3_accessor(accessors, buffer_views, bin, ni)?,
        None => vec![[0.0, 1.0, 0.0]; raw_pos.len()],
    };
    let color_attr = attrs
        .get("COLOR_1")
        .or_else(|| attrs.get("COLOR_0"))
        .and_then(Json::as_usize);
    let vcols = match color_attr {
        Some(ci) if !force_white => Some(read_color_accessor(accessors, buffer_views, bin, ci)?),
        _ => None,
    };
    let indices = match prim.get("indices").and_then(Json::as_usize) {
        Some(ii) => read_index_accessor(accessors, buffer_views, bin, ii)?,
        None => (0..raw_pos.len() as u32).collect(),
    };

    let nmat = normal_matrix_3x3(world_mat);
    let mat_col = if force_white {
        [255, 255, 255, 255]
    } else {
        extract_material_srgb(mat)
    };

    let mut positions = Vec::with_capacity(raw_pos.len());
    let mut normals = Vec::with_capacity(raw_norm.len());
    let mut colors = Vec::with_capacity(raw_pos.len());

    for (i, (&p, &n)) in raw_pos.iter().zip(raw_norm.iter()).enumerate() {
        positions.push(mat4_transform_point(world_mat, p));
        normals.push(normalize3(mat3_mul_vec(nmat, n)));
        let c = if let Some(vc) = &vcols {
            let v = vc[i];
            [
                ((v[0] as u16 * mat_col[0] as u16) / 255) as u8,
                ((v[1] as u16 * mat_col[1] as u16) / 255) as u8,
                ((v[2] as u16 * mat_col[2] as u16) / 255) as u8,
                255,
            ]
        } else {
            mat_col
        };
        colors.push(c);
    }

    push_colored_primitive(target, &positions, &normals, &colors, &indices);
    Ok(())
}

fn push_colored_primitive(
    batches: &mut Vec<MeshBatch>,
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    colors: &[[u8; 4]],
    indices: &[u32],
) {
    if positions.is_empty() || indices.is_empty() {
        return;
    }
    let need_new = batches
        .last()
        .is_none_or(|b| b.vertices.len() + positions.len() > u16::MAX as usize);
    if need_new {
        batches.push(MeshBatch::default());
    }
    let batch = batches.last_mut().unwrap();
    let base = batch.vertices.len() as u16;
    batch.vertices.extend_from_slice(positions);
    batch.normals.extend_from_slice(normals);
    batch.colors.extend_from_slice(colors);
    for &idx in indices {
        batch.indices.push(base + idx as u16);
    }
}

fn linear_to_srgb_u8(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

// ---------------------------------------------------------------------------
// Minimal GLB / JSON / Math helpers (self-contained, zero external crates)
// ---------------------------------------------------------------------------

type Mat4 = [[f32; 4]; 4];
type Mat3 = [[f32; 3]; 3];

const MAT4_IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

fn mat4_mul(a: Mat4, b: Mat4) -> Mat4 {
    let mut out = [[0.0_f32; 4]; 4];
    for r in 0..4 {
        for c in 0..4 {
            out[r][c] = a[r][0] * b[0][c]
                + a[r][1] * b[1][c]
                + a[r][2] * b[2][c]
                + a[r][3] * b[3][c];
        }
    }
    out
}

fn mat4_scale(sx: f32, sy: f32, sz: f32) -> Mat4 {
    [
        [sx, 0.0, 0.0, 0.0],
        [0.0, sy, 0.0, 0.0],
        [0.0, 0.0, sz, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn mat4_rotate_y(angle: f32) -> Mat4 {
    let (s, c) = angle.sin_cos();
    [
        [c, 0.0, s, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [-s, 0.0, c, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn quat_to_mat4(q: [f32; 4]) -> Mat4 {
    let [x, y, z, w] = q;
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let wx = w * x;
    let wy = w * y;
    let wz = w * z;
    [
        [1.0 - 2.0 * (yy + zz), 2.0 * (xy - wz), 2.0 * (xz + wy), 0.0],
        [2.0 * (xy + wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz - wx), 0.0],
        [2.0 * (xz - wy), 2.0 * (yz + wx), 1.0 - 2.0 * (xx + yy), 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn to_raylib_matrix(m: Mat4) -> ffi::Matrix {
    ffi::Matrix {
        m0: m[0][0],  m4: m[0][1],  m8: m[0][2],  m12: m[0][3],
        m1: m[1][0],  m5: m[1][1],  m9: m[1][2],  m13: m[1][3],
        m2: m[2][0],  m6: m[2][1],  m10: m[2][2], m14: m[2][3],
        m3: m[3][0],  m7: m[3][1],  m11: m[3][2], m15: m[3][3],
    }
}

fn mat4_transform_point(m: Mat4, p: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + m[0][3],
        m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + m[1][3],
        m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + m[2][3],
    ]
}

fn normal_matrix_3x3(m: Mat4) -> Mat3 {
    let a = m[0][0]; let b = m[0][1]; let c = m[0][2];
    let d = m[1][0]; let e = m[1][1]; let f = m[1][2];
    let g = m[2][0]; let h = m[2][1]; let i = m[2][2];
    let c00 = e * i - f * h;
    let c01 = -(d * i - f * g);
    let c02 = d * h - e * g;
    let c10 = -(b * i - c * h);
    let c11 = a * i - c * g;
    let c12 = -(a * h - b * g);
    let c20 = b * f - c * e;
    let c21 = -(a * f - c * d);
    let c22 = a * e - b * d;
    let det = a * c00 + b * c01 + c * c02;
    if det.abs() < 1e-10 {
        return [[a, b, c], [d, e, f], [g, h, i]];
    }
    let inv = 1.0 / det;
    [
        [c00 * inv, c01 * inv, c02 * inv],
        [c10 * inv, c11 * inv, c12 * inv],
        [c20 * inv, c21 * inv, c22 * inv],
    ]
}

fn mat3_mul_vec(m: Mat3, v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-6 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 1.0, 0.0]
    }
}

fn node_local_mat4(node: &Json) -> Mat4 {
    if let Some(arr) = node.get("matrix").and_then(Json::as_arr) {
        if arr.len() == 16 {
            let mut m = [[0.0_f32; 4]; 4];
            for col in 0..4 {
                for row in 0..4 {
                    m[row][col] = arr[col * 4 + row].as_f32().unwrap_or(0.0);
                }
            }
            return m;
        }
    }
    let t = read_vec3(node.get("translation")).unwrap_or([0.0, 0.0, 0.0]);
    let r = read_vec4(node.get("rotation")).unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let s = read_vec3(node.get("scale")).unwrap_or([1.0, 1.0, 1.0]);
    let rm = quat_to_mat4(r);
    [
        [rm[0][0] * s[0], rm[0][1] * s[1], rm[0][2] * s[2], t[0]],
        [rm[1][0] * s[0], rm[1][1] * s[1], rm[1][2] * s[2], t[1]],
        [rm[2][0] * s[0], rm[2][1] * s[1], rm[2][2] * s[2], t[2]],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn split_glb(bytes: &[u8]) -> Result<(&[u8], &[u8]), String> {
    if bytes.len() < 20 || &bytes[0..4] != b"glTF" {
        return Err("invalid GLB header".into());
    }
    let mut off = 12usize;
    let mut json_chunk: Option<&[u8]> = None;
    let mut bin_chunk: Option<&[u8]> = None;
    while off + 8 <= bytes.len() {
        let len = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) as usize;
        let kind = &bytes[off + 4..off + 8];
        let start = off + 8;
        let end = start.checked_add(len).ok_or("GLB chunk overflow")?;
        if end > bytes.len() {
            return Err("GLB chunk truncated".into());
        }
        if kind == b"JSON" {
            json_chunk = Some(&bytes[start..end]);
        } else if kind == b"BIN\0" {
            bin_chunk = Some(&bytes[start..end]);
        }
        off = end;
    }
    Ok((
        json_chunk.ok_or("GLB missing JSON chunk")?,
        bin_chunk.ok_or("GLB missing BIN chunk")?,
    ))
}

fn accessor_slice<'a>(
    accessors: &[Json],
    buffer_views: &[Json],
    bin: &'a [u8],
    idx: usize,
) -> Result<(&'a [u8], usize, u32, usize, String), String> {
    let acc = accessors.get(idx).ok_or("accessor out of bounds")?;
    let bv_idx = acc.get("bufferView").and_then(Json::as_usize).ok_or("accessor missing bufferView")?;
    let bv = buffer_views.get(bv_idx).ok_or("bufferView out of bounds")?;
    let count = acc.get("count").and_then(Json::as_usize).ok_or("accessor missing count")?;
    let comp_type = acc.get("componentType").and_then(Json::as_usize).ok_or("missing componentType")? as u32;
    let kind = acc.get("type").and_then(Json::as_str).unwrap_or("").to_string();
    let bv_off = bv.get("byteOffset").and_then(Json::as_usize).unwrap_or(0);
    let acc_off = acc.get("byteOffset").and_then(Json::as_usize).unwrap_or(0);
    let stride = bv.get("byteStride").and_then(Json::as_usize).unwrap_or(0);
    let start = bv_off + acc_off;
    if start > bin.len() {
        return Err("accessor start out of bounds".into());
    }
    Ok((&bin[start..], count, comp_type, stride, kind))
}

fn read_vec3_accessor(
    accessors: &[Json],
    buffer_views: &[Json],
    bin: &[u8],
    idx: usize,
) -> Result<Vec<[f32; 3]>, String> {
    let (data, count, comp_type, stride, _) = accessor_slice(accessors, buffer_views, bin, idx)?;
    if comp_type != 5126 {
        return Err(format!("expected f32 VEC3 accessor, got {comp_type}"));
    }
    let step = if stride == 0 { 12 } else { stride };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * step;
        let x = f32::from_le_bytes(data[o..o + 4].try_into().unwrap());
        let y = f32::from_le_bytes(data[o + 4..o + 8].try_into().unwrap());
        let z = f32::from_le_bytes(data[o + 8..o + 12].try_into().unwrap());
        out.push([x, y, z]);
    }
    Ok(out)
}

fn read_color_accessor(
    accessors: &[Json],
    buffer_views: &[Json],
    bin: &[u8],
    idx: usize,
) -> Result<Vec<[u8; 4]>, String> {
    let (data, count, comp_type, stride, kind) = accessor_slice(accessors, buffer_views, bin, idx)?;
    let comps = if kind == "VEC3" { 3 } else { 4 };
    let elem_size = match comp_type {
        5121 => 1,
        5123 => 2,
        5126 => 4,
        _ => return Err(format!("unsupported COLOR_0 componentType {comp_type}")),
    };
    let step = if stride == 0 { comps * elem_size } else { stride };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * step;
        let (r, g, b) = match comp_type {
            5121 => (
                linear_to_srgb_u8(data[o] as f32 / 255.0),
                linear_to_srgb_u8(data[o + 1] as f32 / 255.0),
                linear_to_srgb_u8(data[o + 2] as f32 / 255.0),
            ),
            5123 => {
                let r0 = u16::from_le_bytes(data[o..o + 2].try_into().unwrap()) as f32 / 65535.0;
                let g0 = u16::from_le_bytes(data[o + 2..o + 4].try_into().unwrap()) as f32 / 65535.0;
                let b0 = u16::from_le_bytes(data[o + 4..o + 6].try_into().unwrap()) as f32 / 65535.0;
                (linear_to_srgb_u8(r0), linear_to_srgb_u8(g0), linear_to_srgb_u8(b0))
            }
            5126 => {
                let r0 = f32::from_le_bytes(data[o..o + 4].try_into().unwrap());
                let g0 = f32::from_le_bytes(data[o + 4..o + 8].try_into().unwrap());
                let b0 = f32::from_le_bytes(data[o + 8..o + 12].try_into().unwrap());
                (linear_to_srgb_u8(r0), linear_to_srgb_u8(g0), linear_to_srgb_u8(b0))
            }
            _ => unreachable!(),
        };
        out.push([r, g, b, 255]);
    }
    Ok(out)
}

fn read_index_accessor(
    accessors: &[Json],
    buffer_views: &[Json],
    bin: &[u8],
    idx: usize,
) -> Result<Vec<u32>, String> {
    let (data, count, comp_type, _, _) = accessor_slice(accessors, buffer_views, bin, idx)?;
    let mut out = Vec::with_capacity(count);
    match comp_type {
        5121 => {
            for &b in &data[..count] {
                out.push(b as u32);
            }
        }
        5123 => {
            for i in 0..count {
                out.push(u16::from_le_bytes(data[i * 2..i * 2 + 2].try_into().unwrap()) as u32);
            }
        }
        5125 => {
            for i in 0..count {
                out.push(u32::from_le_bytes(data[i * 4..i * 4 + 4].try_into().unwrap()));
            }
        }
        _ => return Err(format!("unsupported index componentType {comp_type}")),
    }
    Ok(out)
}

fn read_vec3(v: Option<&Json>) -> Option<[f32; 3]> {
    let arr = v?.as_arr()?;
    if arr.len() < 3 {
        return None;
    }
    Some([arr[0].as_f32()?, arr[1].as_f32()?, arr[2].as_f32()?])
}

fn read_vec4(v: Option<&Json>) -> Option<[f32; 4]> {
    let arr = v?.as_arr()?;
    if arr.len() < 4 {
        return None;
    }
    Some([arr[0].as_f32()?, arr[1].as_f32()?, arr[2].as_f32()?, arr[3].as_f32()?])
}

// Tiny recursive-descent JSON parser for glTF metadata
#[derive(Debug)]
enum Json {
    Null,
    Bool(#[allow(dead_code)] bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let mut p = Parser { b: bytes, i: 0 };
        p.value()
    }
    fn get(&self, key: &str) -> Option<&Json> {
        if let Json::Obj(entries) = self {
            entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
        } else {
            None
        }
    }
    fn as_arr(&self) -> Option<&Vec<Json>> {
        if let Json::Arr(a) = self { Some(a) } else { None }
    }
    fn as_str(&self) -> Option<&str> {
        if let Json::Str(s) = self { Some(s.as_str()) } else { None }
    }
    fn as_f32(&self) -> Option<f32> {
        if let Json::Num(n) = self { Some(*n as f32) } else { None }
    }
    fn as_usize(&self) -> Option<usize> {
        if let Json::Num(n) = self { Some(*n as usize) } else { None }
    }
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.b.get(self.i).copied()
    }
    fn value(&mut self) -> Result<Json, String> {
        match self.peek().ok_or("unexpected EOF")? {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => Ok(Json::Str(self.string()?)),
            b't' => { self.i += 4; Ok(Json::Bool(true)) }
            b'f' => { self.i += 5; Ok(Json::Bool(false)) }
            b'n' => { self.i += 4; Ok(Json::Null) }
            _ => self.number(),
        }
    }
    fn object(&mut self) -> Result<Json, String> {
        self.i += 1;
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(Json::Obj(entries));
        }
        loop {
            let key = self.string()?;
            if self.peek() != Some(b':') {
                return Err("expected ':'".into());
            }
            self.i += 1;
            let val = self.value()?;
            entries.push((key, val));
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Json::Obj(entries));
                }
                _ => return Err("expected ',' or '}'".into()),
            }
        }
    }
    fn array(&mut self) -> Result<Json, String> {
        self.i += 1;
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.value()?);
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err("expected ',' or ']'".into()),
            }
        }
    }
    fn string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return Err("expected '\"'".into());
        }
        self.i += 1;
        let mut out = String::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    if self.i >= self.b.len() {
                        return Err("unterminated escape".into());
                    }
                    let esc = self.b[self.i];
                    self.i += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            if self.i + 4 > self.b.len() {
                                return Err("short unicode escape".into());
                            }
                            let hex = std::str::from_utf8(&self.b[self.i..self.i + 4]).map_err(|_| "bad utf8")?;
                            self.i += 4;
                            let cp = u32::from_str_radix(hex, 16).map_err(|_| "bad hex")?;
                            if let Some(ch) = char::from_u32(cp) {
                                out.push(ch);
                            }
                        }
                        other => out.push(other as char),
                    }
                }
                other => out.push(other as char),
            }
        }
        Err("unterminated string".into())
    }
    fn number(&mut self) -> Result<Json, String> {
        self.skip_ws();
        let start = self.i;
        while self.i < self.b.len() && matches!(self.b[self.i], b'-' | b'+' | b'0'..=b'9' | b'.' | b'e' | b'E') {
            self.i += 1;
        }
        let s = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| "bad num utf8")?;
        let n: f64 = s.parse().map_err(|_| format!("bad number '{s}'"))?;
        Ok(Json::Num(n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_main_menu_scene_glb_with_planet_tank_terrain_and_stars() {
        let data = load_main_menu_scene_glb(Path::new(MENU_SCENE_PATH))
            .expect("assets/main_menu_scene.glb must parse cleanly");
        assert!(!data.terrain_lit.is_empty(), "expected terrain meshes");
        assert!(!data.tank_lit.is_empty(), "expected Heavy Tank meshes");
        assert!(!data.tank_emissive.is_empty(), "expected Heavy Tank emissive headlights/optics");
        assert!(!data.planet_mesh.is_empty(), "expected StrangePlanet mesh");
        assert!(data.stars.len() >= 100, "expected hero + background + firefly stars, got {}", data.stars.len());
        assert!(data.stars.iter().any(|s| s.kind == StarKind::Beacon && s.custom_mesh.is_some()));
        assert!(data.stars.iter().any(|s| s.kind == StarKind::Firefly));
        assert!((data.camera_fovy_deg - 32.27).abs() < 0.5);
    }

    #[test]
    fn planet_spin_is_slow_and_stars_shimmer_bounded() {
        assert!(PLANET_SPIN_RAD_PER_SEC > 0.0 && PLANET_SPIN_RAD_PER_SEC < 0.2);
        let mut min_w = f32::INFINITY;
        let mut max_w = f32::NEG_INFINITY;
        for step in 0..200 {
            let w = star_shimmer_wave(step as f32 * 0.05, 0.7, 1.4);
            min_w = min_w.min(w);
            max_w = max_w.max(w);
        }
        assert!(min_w < -0.5 && max_w > 0.5);
        assert!(min_w >= -1.01 && max_w <= 1.01);
    }

    #[test]
    fn planet_tank_terrain_and_stars_project_inside_lowres_viewport() {
        let data = load_main_menu_scene_glb(Path::new(MENU_SCENE_PATH)).unwrap();
        let cam = Camera3D::perspective(
            Vector3::new(data.camera_pos[0], data.camera_pos[1], data.camera_pos[2]),
            Vector3::new(data.camera_target[0], data.camera_target[1], data.camera_target[2]),
            Vector3::new(0.0, 1.0, 0.0),
            data.camera_fovy_deg,
        );

        let p_screen = project_to_lowres(
            Vector3::new(data.planet_pos[0], data.planet_pos[1], data.planet_pos[2]),
            cam,
        )
        .expect("planet must be in front of camera");
        assert!(
            p_screen.x > 400.0 && p_screen.x < 560.0 && p_screen.y > 20.0 && p_screen.y < 110.0,
            "planet should project to upper-right, got {p_screen:?}"
        );

        // Compute tank center from tank_lit vertices
        let mut sum = [0.0f32; 3];
        let mut count = 0usize;
        for b in &data.tank_lit {
            for v in &b.vertices {
                sum[0] += v[0];
                sum[1] += v[1];
                sum[2] += v[2];
                count += 1;
            }
        }
        let tank_center = Vector3::new(
            sum[0] / count as f32,
            sum[1] / count as f32,
            sum[2] / count as f32,
        );
        let t_screen = project_to_lowres(tank_center, cam).expect("tank must be in front of camera");
        assert!(
            t_screen.x > 440.0 && t_screen.x < 610.0 && t_screen.y > 240.0 && t_screen.y < 355.0,
            "tank should project to bottom-right, got {t_screen:?} (center={tank_center:?})"
        );
    }
}
