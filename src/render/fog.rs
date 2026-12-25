use sola_raylib::ffi;
use sola_raylib::prelude::*;

use crate::sim::fog::{FogGrid, FogState};

/// Exponential smoothing rate (1/s) for fog-of-war visual transitions.
const FOG_FADE_SPEED: f32 = 14.0;
/// Fallback brightness multiplier for explored ("grey blanket") terrain when custom shaders
/// are unavailable and Raylib's default multiplicative shader is used instead.
const FALLBACK_EXPLORED_SHADE: f32 = 0.38;

/// Vertex shader applied to terrain chunk models.
/// Passes through both `vertexTexCoord` (fog map UVs) and `vertexTexCoord2` (terrain atlas UVs).
const FOG_VERTEX_SHADER: &str = r#"#version 330

in vec3 vertexPosition;
in vec2 vertexTexCoord;
in vec2 vertexTexCoord2;
in vec4 vertexColor;

uniform mat4 mvp;

out vec2 fragTexCoord;
out vec2 fragTexCoord2;
out vec4 fragColor;

void main() {
    fragTexCoord = vertexTexCoord;
    fragTexCoord2 = vertexTexCoord2;
    fragColor = vertexColor;
    gl_Position = mvp * vec4(vertexPosition, 1.0);
}
"#;

/// Fragment shader applied to terrain chunk models.
/// Samples:
/// - `texture0.r` (`explored` in `[0, 1]`): 0 = undiscovered black blanket, 1 = discovered
/// - `texture0.g` (`visible` in `[0, 1]`): 0 = grey explored blanket, 1 = clear live vision
/// - `texture1` at `fragTexCoord2`: pixel-art terrain atlas tile texture
const FOG_FRAGMENT_SHADER: &str = r#"#version 330

in vec2 fragTexCoord;
in vec2 fragTexCoord2;
in vec4 fragColor;

uniform sampler2D texture0;
uniform sampler2D texture1;
uniform vec4 colDiffuse;

out vec4 finalColor;

void main() {
    vec2 fog = texture(texture0, fragTexCoord).rg;
    float explored = fog.r;
    float visible = fog.g;

    vec3 atlas = texture(texture1, fragTexCoord2).rgb;
    vec3 base = atlas * fragColor.rgb * colDiffuse.rgb;

    // Phase 2 ("grey blanket"): desaturated, dimmed terrain so the map stays readable
    // while clearly distinct from actively visible areas.
    float luma = dot(base, vec3(0.299, 0.587, 0.114));
    vec3 grey_blanket = mix(vec3(luma), base, 0.35) * 0.48 + vec3(0.055, 0.060, 0.068);

    // Clear inside visible range: both black and grey fog disappear.
    vec3 revealed = mix(grey_blanket, base, visible);

    // Phase 1 ("black blanket"): undiscovered areas are completely black.
    vec3 color = mix(vec3(0.0), revealed, explored);

    finalColor = vec4(color, fragColor.a * colDiffuse.a);
}
"#;

/// CPU-side fog texture buffer with smooth temporal transitions.
/// Raylib-free so it can be unit-tested headless.
pub struct FogTextureState {
    width: u32,
    depth: u32,
    explored: Vec<f32>,
    visible: Vec<f32>,
    pixels: Vec<u8>,
    initialized: bool,
    use_shader_encoding: bool,
}

impl FogTextureState {
    pub fn new(width: u32, depth: u32, use_shader_encoding: bool) -> Self {
        let count = (width * depth) as usize;
        Self {
            width,
            depth,
            explored: vec![0.0; count],
            visible: vec![0.0; count],
            pixels: vec![0; count * 4],
            initialized: false,
            use_shader_encoding,
        }
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Updates smoothed fog values toward `grid` over frame delta `dt`.
    /// Returns `true` if any RGBA pixel changed and needs re-uploading to the GPU.
    pub fn update(&mut self, grid: &FogGrid, dt: f32) -> bool {
        if grid.width() != self.width || grid.depth() != self.depth {
            *self = Self::new(grid.width(), grid.depth(), self.use_shader_encoding);
        }

        let snap = !self.initialized;
        let step = if snap {
            1.0
        } else {
            1.0 - (-FOG_FADE_SPEED * dt.max(0.0)).exp()
        };

        let mut dirty = snap;
        for (i, &state) in grid.cells().iter().enumerate() {
            let target_exp = if state != FogState::Unexplored { 1.0_f32 } else { 0.0_f32 };
            let target_vis = if state == FogState::Visible { 1.0_f32 } else { 0.0_f32 };

            if snap {
                self.explored[i] = target_exp;
                self.visible[i] = target_vis;
            } else {
                self.explored[i] = ease_toward(self.explored[i], target_exp, step);
                self.visible[i] = ease_toward(self.visible[i], target_vis, step);
            }

            let rgba = pack_pixel(self.explored[i], self.visible[i], self.use_shader_encoding);
            let base = i * 4;
            if self.pixels[base..base + 4] != rgba {
                self.pixels[base..base + 4].copy_from_slice(&rgba);
                dirty = true;
            }
        }

        self.initialized = true;
        dirty
    }
}

fn ease_toward(cur: f32, target: f32, step: f32) -> f32 {
    let diff = target - cur;
    if diff.abs() <= 0.002 {
        target
    } else {
        (cur + diff * step).clamp(0.0, 1.0)
    }
}

fn pack_pixel(explored: f32, visible: f32, use_shader_encoding: bool) -> [u8; 4] {
    if use_shader_encoding {
        let r = (explored * 255.0).round().clamp(0.0, 255.0) as u8;
        let g = (visible * 255.0).round().clamp(0.0, 255.0) as u8;
        [r, g, 0, 255]
    } else {
        let shade = explored * (FALLBACK_EXPLORED_SHADE + (1.0 - FALLBACK_EXPLORED_SHADE) * visible);
        let v = (shade * 255.0).round().clamp(0.0, 255.0) as u8;
        [v, v, v, 255]
    }
}

/// GPU resources for the terrain Fog of War overlay (dynamic 2D fog mask texture + optional shader).
pub struct FogGpu {
    texture: Texture2D,
    shader: Option<Shader>,
    state: FogTextureState,
}

impl FogGpu {
    pub fn new(rl: &mut RaylibHandle, thread: &RaylibThread, initial: &FogGrid) -> Self {
        let w = initial.width().max(1);
        let h = initial.depth().max(1);

        let image = Image::gen_image_color(w as i32, h as i32, Color::BLACK);
        let mut texture = rl
            .load_texture_from_image(thread, &image)
            .expect("failed to create fog-of-war texture");
        texture.set_texture_filter(thread, TextureFilter::TEXTURE_FILTER_BILINEAR);
        texture.set_texture_wrap(thread, TextureWrap::TEXTURE_WRAP_CLAMP);

        let shader = rl
            .load_shader_from_memory(thread, Some(FOG_VERTEX_SHADER), Some(FOG_FRAGMENT_SHADER))
            .ok()
            .filter(|s| unsafe {
                let raw = *s.as_ref();
                ffi::IsShaderValid(raw) && raw.id != ffi::rlGetShaderIdDefault()
            });

        let mut state = FogTextureState::new(w, h, shader.is_some());
        if state.update(initial, 0.0) {
            let _ = texture.update_texture(state.pixels());
        }

        Self { texture, shader, state }
    }

    pub fn texture(&self) -> &Texture2D {
        &self.texture
    }

    pub fn shader(&self) -> Option<&Shader> {
        self.shader.as_ref()
    }

    /// Updates the fog texture smoothly toward `grid`; skips GPU upload when nothing changed.
    pub fn sync(&mut self, grid: &FogGrid, dt: f32) {
        if self.state.update(grid, dt) {
            let _ = self.texture.update_texture(self.state.pixels());
        }
    }

    /// Immediately snaps the fog texture to `grid` without fade-in smoothing (used on New Game).
    pub fn reset(&mut self, grid: &FogGrid) {
        self.state.initialized = false;
        if self.state.update(grid, 0.0) {
            let _ = self.texture.update_texture(self.state.pixels());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::components::Position;
    use crate::sim::map::generate::test_map;

    #[test]
    fn first_update_snaps_immediately_without_fade_in_artifact() {
        let map = test_map();
        let mut grid = FogGrid::new(map.width(), map.depth());
        grid.reveal_circle(&map, Position { x: 0.0, z: 0.0 }, 4.0);

        let mut tex = FogTextureState::new(grid.width(), grid.depth(), true);
        assert!(tex.update(&grid, 0.016), "initial update must mark texture dirty");

        // Center cell is Visible -> (255, 255, 0, 255)
        let cx = grid.width() / 2;
        let cz = grid.depth() / 2;
        let center_idx = (cz * grid.width() + cx) as usize * 4;
        assert_eq!(&tex.pixels()[center_idx..center_idx + 4], &[255, 255, 0, 255]);

        // Far corner (0, 0) is Unexplored -> (0, 0, 0, 255)
        assert_eq!(&tex.pixels()[0..4], &[0, 0, 0, 255]);

        // Unchanged second frame is clean (no redundant GPU upload)
        assert!(!tex.update(&grid, 0.016));
    }

    #[test]
    fn visible_to_explored_fades_smoothly_to_grey_blanket() {
        let map = test_map();
        let mut grid = FogGrid::new(map.width(), map.depth());
        grid.reveal_circle(&map, Position { x: 0.0, z: 0.0 }, 4.0);

        let mut tex = FogTextureState::new(grid.width(), grid.depth(), true);
        tex.update(&grid, 0.016);

        // Demote to Explored ("grey blanket")
        grid.demote_visible_to_explored();
        assert!(tex.update(&grid, 0.05));

        let cx = grid.width() / 2;
        let cz = grid.depth() / 2;
        let idx = (cz * grid.width() + cx) as usize * 4;
        let r_mid = tex.pixels()[idx];
        let g_mid = tex.pixels()[idx + 1];
        assert_eq!(r_mid, 255, "explored channel stays 255");
        assert!(g_mid > 0 && g_mid < 255, "visible channel should ease smoothly (got {g_mid})");

        // Advance enough time to settle completely to Explored -> (255, 0, 0, 255)
        for _ in 0..30 {
            tex.update(&grid, 0.05);
        }
        assert_eq!(&tex.pixels()[idx..idx + 4], &[255, 0, 0, 255]);
    }

    #[test]
    fn fallback_encoding_maps_unexplored_explored_visible_to_increasing_brightness() {
        let black = pack_pixel(0.0, 0.0, false);
        let grey = pack_pixel(1.0, 0.0, false);
        let clear = pack_pixel(1.0, 1.0, false);

        assert_eq!(black, [0, 0, 0, 255]);
        assert!(grey[0] > 0 && grey[0] < 255);
        assert_eq!(clear, [255, 255, 255, 255]);
    }
}
