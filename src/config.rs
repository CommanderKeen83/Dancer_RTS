// constants: internal resolution, tick rate, tile size


pub const WINDOW_WIDTH: i32 = 1280;
pub const WINDOW_HEIGHT: i32 = 720;
pub const INTERNAL_WIDTH: i32 = 320;   // 4x upscale to 1280x720
pub const INTERNAL_HEIGHT: i32 = 180;
pub const TICK_RATE: f32 = 20.0;
pub const TICK_DURATION: f32 = 1.0 / TICK_RATE;
pub const TILE_SIZE: f32 = 1.0;
pub const UNIT_RADIUS: f32 = 0.5; // half the cube; becomes a component later