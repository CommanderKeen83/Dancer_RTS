#[derive(Clone, Copy)]
pub struct Position {
    pub x: f32,
    pub z: f32,
}

#[derive(Clone, Copy)]
pub struct PrevPosition(pub Position);

#[derive(Clone, Copy)]
pub struct MoveTarget(pub Position);

#[derive(Clone, Copy)]
pub struct Speed(pub f32); // world units per second

#[derive(Clone, Copy)]
pub struct Owner(pub u8);

/// The route to a unit's MoveTarget. Derived data: delete it and routing rebuilds it.
#[derive(Clone)]
pub struct Path {
    pub waypoints: Vec<Position>,
    pub next: usize, // index of the waypoint being walked to
}