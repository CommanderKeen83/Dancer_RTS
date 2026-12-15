#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TerrainKind {
    Grass,
    Sand,
    Water,
    Rock,
}

impl TerrainKind {
    pub fn passable(self) -> bool {
        !matches!(self, Self::Water | Self::Rock)
    }
}
