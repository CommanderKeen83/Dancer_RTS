#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum UnitKind {
    Scout,
    Soldier,
    LightTank,
    MediumTank,
    HeavyTank,
}

pub struct UnitDef {
    pub name: &'static str,
    pub max_hp: i32,
    pub speed: f32,              // world units per second
    pub radius: f32,             // gameplay radius, must be <= 0.5 (pathfinder walks tile centers)
    pub turn_speed: Option<f32>, // radians per second; None for agile units that don't rotate
}

impl UnitDef {
    /// Relative combat strength for UI ordering (weakest on the left, strongest on the right).
    /// Currently based on `max_hp`; can incorporate firepower once weapons exist in Phase 3.
    pub fn strength(&self) -> i32 {
        self.max_hp
    }
}

pub const MAX_UNIT_RADIUS: f32 = 0.5;

impl UnitKind {
    /// Every kind, for tests and for iterating (spawn menus, build lists) later.
    #[allow(dead_code)]
    pub const ALL: [UnitKind; 5] = [
        UnitKind::Scout,
        UnitKind::Soldier,
        UnitKind::LightTank,
        UnitKind::MediumTank,
        UnitKind::HeavyTank,
    ];

    pub fn def(self) -> &'static UnitDef {
        match self {
            UnitKind::Scout => &UnitDef {
                name: "Scout",
                max_hp: 60,
                speed: 5.0,
                radius: 0.35,
                turn_speed: None,
            },
            UnitKind::Soldier => &UnitDef {
                name: "Soldier",
                max_hp: 100,
                speed: 3.2,
                radius: 0.35,
                turn_speed: None,
            },
            UnitKind::LightTank => &UnitDef {
                name: "Light Tank",
                max_hp: 120,
                speed: 4.0,
                radius: 0.45,
                turn_speed: Some(8.0),
            },
            UnitKind::MediumTank => &UnitDef {
                name: "Medium Tank",
                max_hp: 200,
                speed: 2.5,
                radius: 0.5,
                turn_speed: Some(5.5),
            },
            UnitKind::HeavyTank => &UnitDef {
                name: "Heavy Tank",
                max_hp: 360,
                speed: 1.6,
                radius: 0.5, // heaviest gun in Phase 3
                turn_speed: Some(4.0),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SEPARATION_CELL;

    #[test]
    fn all_defs_respect_invariants() {
        for k in UnitKind::ALL {
            let d = k.def();
            assert!(
                d.radius > 0.0 && d.radius <= MAX_UNIT_RADIUS && d.radius <= 0.5,
                "{}",
                d.name
            );
            assert!(d.max_hp > 0 && d.speed > 0.0, "{}", d.name);
            assert!(d.turn_speed.is_none_or(|ts| ts > 0.0), "{}", d.name);
        }
        assert!(SEPARATION_CELL >= 2.0 * MAX_UNIT_RADIUS);
    }

    #[test]
    fn tanks_have_turn_speeds_and_lightweight_units_do_not() {
        assert!(UnitKind::Scout.def().turn_speed.is_none());
        assert!(UnitKind::Soldier.def().turn_speed.is_none());
        let lt = UnitKind::LightTank.def().turn_speed.expect("light tank turns");
        let mt = UnitKind::MediumTank.def().turn_speed.expect("medium tank turns");
        let ht = UnitKind::HeavyTank.def().turn_speed.expect("heavy tank turns");
        assert!(lt > mt && mt > ht, "lighter tanks should turn faster than heavier tanks");
    }

    #[test]
    fn every_kind_has_a_distinct_name() {
        let mut names: Vec<_> = UnitKind::ALL.iter().map(|k| k.def().name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), UnitKind::ALL.len());
    }
}
