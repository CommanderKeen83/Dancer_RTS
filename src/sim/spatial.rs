use super::components::Position;
use super::ecs::Entity;
use super::map::Map;

/// Uniform grid over the map. Rebuilt each tick from a snapshot of positions.
/// Iteration order is fixed (cell by cell, insertion order inside a cell), so queries are deterministic.
pub struct SpatialHash {
    cell: f32,
    min_x: f32,
    min_z: f32,
    cols: i32,
    rows: i32,
    cells: Vec<Vec<(Entity, Position)>>,
}

impl SpatialHash {
    pub fn build(map: &Map, cell: f32, items: impl Iterator<Item = (Entity, Position)>) -> Self {
        let cols = (((map.max_x() - map.min_x()) / cell).ceil() as i32).max(1);
        let rows = (((map.max_z() - map.min_z()) / cell).ceil() as i32).max(1);
        let mut hash = Self {
            cell,
            min_x: map.min_x(),
            min_z: map.min_z(),
            cols,
            rows,
            cells: vec![Vec::new(); (cols * rows) as usize],
        };
        for (e, p) in items {
            let (cx, cz) = hash.cell_of(p);
            hash.cells[(cz * cols + cx) as usize].push((e, p));
        }
        hash
    }

    fn cell_of(&self, p: Position) -> (i32, i32) {
        let cx = (((p.x - self.min_x) / self.cell).floor() as i32).clamp(0, self.cols - 1);
        let cz = (((p.z - self.min_z) / self.cell).floor() as i32).clamp(0, self.rows - 1);
        (cx, cz)
    }

    /// Calls `f` for every stored entity in the cells overlapping the square around `p`.
    /// It may include entities farther than `radius`, so callers still check the real distance.
    pub fn query(&self, p: Position, radius: f32, mut f: impl FnMut(Entity, Position)) {
        let (x0, z0) = self.cell_of(Position { x: p.x - radius, z: p.z - radius });
        let (x1, z1) = self.cell_of(Position { x: p.x + radius, z: p.z + radius });
        for cz in z0..=z1 {
            for cx in x0..=x1 {
                for &(e, q) in &self.cells[(cz * self.cols + cx) as usize] {
                    f(e, q);
                }
            }
        }
    }
}
