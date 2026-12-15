#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum UnitKind {
    Scout,
    Tank,
}

pub struct UnitDef {
    #[allow(dead_code)]
    pub name: &'static str,
    pub max_hp: i32,
    pub speed: f32,  // world units per second
    pub radius: f32, // gameplay radius, must be <= 0.5 (pathfinder walks tile centers)
}

pub const MAX_UNIT_RADIUS: f32 = 0.5;

impl UnitKind {
    #[cfg(test)]
    pub const ALL: [UnitKind; 2] = [UnitKind::Scout, UnitKind::Tank];

    pub fn def(self) -> &'static UnitDef {
        match self {
            UnitKind::Scout => &UnitDef { name: "Scout", max_hp: 60, speed: 5.0, radius: 0.35 },
            UnitKind::Tank => &UnitDef { name: "Tank", max_hp: 200, speed: 2.5, radius: 0.5 },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SEPARATION_CELL;

    #[test]
    fn radius_and_spatial_cell_invariants() {
        for kind in UnitKind::ALL {
            let def = kind.def();
            assert!(
                def.radius <= MAX_UNIT_RADIUS && def.radius <= 0.5,
                "{} radius {} exceeds cap",
                def.name,
                def.radius
            );
        }
        assert!(
            SEPARATION_CELL >= 2.0 * MAX_UNIT_RADIUS,
            "SEPARATION_CELL ({SEPARATION_CELL}) must be >= 2 * MAX_UNIT_RADIUS"
        );
    }
}
