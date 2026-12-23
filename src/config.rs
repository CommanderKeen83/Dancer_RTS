// constants: internal resolution, tick rate, tile size

pub const WINDOW_WIDTH: i32 = 1280;
pub const WINDOW_HEIGHT: i32 = 720;
pub const INTERNAL_WIDTH: i32 = 640;   // 2x upscale to 1280x720
pub const INTERNAL_HEIGHT: i32 = 360;
pub const TICK_RATE: f32 = 20.0;
pub const TICK_DURATION: f32 = 1.0 / TICK_RATE;
pub const TILE_SIZE: f32 = 1.0;

pub const LOCAL_PLAYER: u8 = 0;

pub const SEPARATION_CELL: f32 = 2.0;     // spatial hash cell size, must be >= 2 * MAX_UNIT_RADIUS
pub const SEPARATION_STRENGTH: f32 = 0.3; // fraction of the overlap resolved per tick
pub const MAX_PUSH_PER_TICK: f32 = 0.1;   // world units, caps how violent a push can be
pub const MOVING_YIELD: f32 = 0.5;        // walking units give way half as much as idle ones
pub const ARRIVAL_RADIUS: f32 = 2.0;      // "close enough" to the destination to stop early