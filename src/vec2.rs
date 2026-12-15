use std::ops::Add;

#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32
}
impl Add for Vec2 {
    type Output = Vec2;
    fn add(self, other: Vec2) -> Vec2{
        Vec2{x: self.x + other.x, y: self.y + other.y}
    }
}
impl Vec2 {
    pub const ZERO: Vec2 = Vec2{x: 0.0, y: 0.0};

    pub fn new(x: f32, y:f32) -> Vec2{
        Vec2{x, y}
    }

    // no move of self, because Vec2 implements Copy Trait
    pub fn dot(self, other: Vec2) -> f32 {
        self.x * other.x + self.y * other.y
    }
    pub fn length(self) -> f32{
        (self.dot(self)).sqrt()
    }

}