use std::collections::VecDeque;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Health {
    pub current: i32,
    pub max: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Radius(pub f32);

/// The route to a unit's MoveTarget. Derived data: delete it and routing rebuilds it.
#[derive(Clone)]
pub struct Path {
    pub waypoints: Vec<Position>,
    pub next: usize, // index of the waypoint being walked to
}

/// Queued destinations (Shift-click waypoints) waiting after the current MoveTarget.
#[derive(Clone, Default)]
pub struct MoveQueue(pub VecDeque<Position>);