#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum UnitKind {
    Scout,
    RocketLauncher,
    Soldier,
    LightTank,
    Artillery,
    Transporter,
    HeavyTank,
}

/// Maximum number of Soldiers a single `UnitKind::Transporter` can carry simultaneously.
pub const TRANSPORTER_CAPACITY: usize = 12;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ProjectileKind {
    MachineGunBullet, // rapid flat yellow-tracer bullet (Soldiers, Scouts, upgraded Observation Tower)
    Rocket,           // rapid-fire imprecise barrage rocket with fiery smoke trail
    LightShell,       // black shell with yellowish-beige trail
    MediumShell,      // black shell with orange trail
    HeavyShell,       // fat slow black shell with red trail
    ArtilleryShell,   // heavy high-arc black shell with bold red trail
}

#[derive(Clone, Copy, Debug)]
pub struct WeaponDef {
    pub projectile: ProjectileKind,
    pub damage: i32,
    pub range: f32,            // max firing range in world units
    pub cooldown: f32,         // seconds between shots
    pub projectile_speed: f32, // horizontal speed in world units per second
    pub splash_radius: f32,    // splash damage radius on impact
    pub gravity: f32,          // downward acceleration for ballistic arc
    pub min_arc_height: f32,   // minimum ballistic apex lift above launch/target (0 for flat tank fire)
    pub max_arc_height: f32,   // maximum ballistic apex lift so high-arc shells stay in view
    pub indirect_fire: bool,   // true for high-arc artillery/rockets that can lob over rock ridges
    pub hit_radius: f32,       // projectile collision radius
    pub muzzle_height: f32,    // Y height of barrel/launcher tip
    pub muzzle_forward: f32,   // +Z local offset of barrel/launcher tip
    pub spread: f32,           // inaccuracy scatter radius at target in world units (0 = pinpoint)
    pub max_ammo: Option<u32>, // finite ammo capacity (None = unlimited); refills nearby a friendly Depot
}

/// Production seconds per point of unit `max_hp` (so heavier, higher-health units take longer to build).
pub const UNIT_BUILD_SECS_PER_HP: f32 = 0.10;

pub struct UnitDef {
    pub name: &'static str,
    pub max_hp: i32,
    pub speed: f32,              // world units per second
    pub radius: f32,             // gameplay radius, must be <= 0.5 (pathfinder walks tile centers)
    pub vision_range: f32,       // fog-of-war sight radius in world units
    pub turn_speed: Option<f32>, // radians per second; None for agile units that don't rotate
    pub anchor_time: Option<f32>,// seconds to deploy ground anchors before firing; None if mobile-firing
    pub cost: u32,               // credits spent to train/build this unit
    pub export_value: u32,       // credits earned when collected by the cargo helicopter in the Export Zone
    pub weapon: Option<WeaponDef>,
}

impl UnitDef {
    /// Relative combat strength for UI ordering (weakest on the left, strongest on the right).
    /// Currently based on `max_hp`; can incorporate firepower once weapons exist in Phase 3.
    pub fn strength(&self) -> i32 {
        self.max_hp
    }

    /// Time in seconds to build/train this unit, scaled directly from its `max_hp`.
    pub fn build_time(&self) -> f32 {
        self.max_hp as f32 * UNIT_BUILD_SECS_PER_HP
    }
}

pub const MAX_UNIT_RADIUS: f32 = 0.5;

impl UnitKind {
    /// Every kind, for tests and for iterating (spawn menus, build lists) later.
    #[allow(dead_code)]
    pub const ALL: [UnitKind; 7] = [
        UnitKind::Scout,
        UnitKind::RocketLauncher,
        UnitKind::Soldier,
        UnitKind::LightTank,
        UnitKind::Artillery,
        UnitKind::Transporter,
        UnitKind::HeavyTank,
    ];

    /// True if this unit automatically fires at approaching visible enemies by default.
    /// Enabled for all combat units except `Artillery`, `Scout`, and unarmed `Transporter`.
    pub fn default_auto_attack(self) -> bool {
        !matches!(self, UnitKind::Artillery | UnitKind::Scout | UnitKind::Transporter)
    }

    /// Maximum number of Soldiers this unit can carry in its troop bay (`12` for Transporter, `0` otherwise).
    pub fn transport_capacity(self) -> usize {
        if self == UnitKind::Transporter {
            TRANSPORTER_CAPACITY
        } else {
            0
        }
    }

    pub fn def(self) -> &'static UnitDef {
        match self {
            UnitKind::Scout => &UnitDef {
                name: "Scout",
                max_hp: 60,
                speed: 5.0,
                radius: 0.35,
                vision_range: 15.0,
                turn_speed: None,
                anchor_time: None,
                cost: 65,
                export_value: 100,
                weapon: Some(WeaponDef {
                    projectile: ProjectileKind::MachineGunBullet,
                    damage: 1,
                    range: 4.0,
                    cooldown: 0.25,
                    projectile_speed: 22.0,
                    splash_radius: 0.0,
                    gravity: 1.5,
                    min_arc_height: 0.0,
                    max_arc_height: f32::INFINITY,
                    indirect_fire: false,
                    hit_radius: 0.10,
                    muzzle_height: 0.47,
                    muzzle_forward: 0.35,
                    spread: 0.0,
                    max_ammo: None,
                }),
            },
            UnitKind::RocketLauncher => &UnitDef {
                name: "Rocket Launcher",
                max_hp: 80,
                speed: 3.8,
                radius: 0.45,
                vision_range: 11.0,
                turn_speed: Some(7.0),
                anchor_time: None,
                cost: 150,
                export_value: 230,
                weapon: Some(WeaponDef {
                    projectile: ProjectileKind::Rocket,
                    damage: 35,
                    range: 16.0,
                    cooldown: 0.25,
                    projectile_speed: 11.5,
                    splash_radius: 1.4,
                    gravity: 6.5,
                    min_arc_height: 2.0,
                    max_arc_height: 4.8,
                    indirect_fire: true,
                    hit_radius: 0.14,
                    muzzle_height: 0.76,
                    muzzle_forward: 0.12,
                    spread: 2.8,
                    max_ammo: Some(12),
                }),
            },
            UnitKind::Soldier => &UnitDef {
                name: "Soldier",
                max_hp: 100,
                speed: 2.0,
                radius: 0.35,
                vision_range: 10.0,
                turn_speed: None,
                anchor_time: None,
                cost: 50,
                export_value: 80,
                weapon: Some(WeaponDef {
                    projectile: ProjectileKind::MachineGunBullet,
                    damage: 2,
                    range: 4.5,
                    cooldown: 0.25,
                    projectile_speed: 22.0,
                    splash_radius: 0.0,
                    gravity: 1.5,
                    min_arc_height: 0.0,
                    max_arc_height: f32::INFINITY,
                    indirect_fire: false,
                    hit_radius: 0.10,
                    muzzle_height: 0.35,
                    muzzle_forward: 0.33,
                    spread: 0.0,
                    max_ammo: None,
                }),
            },
            UnitKind::LightTank => &UnitDef {
                name: "Light Tank",
                max_hp: 120,
                speed: 4.0,
                radius: 0.45,
                vision_range: 11.0,
                turn_speed: Some(8.0),
                anchor_time: None,
                cost: 120,
                export_value: 200,
                weapon: Some(WeaponDef {
                    projectile: ProjectileKind::LightShell,
                    damage: 35,
                    range: 8.0,
                    cooldown: 4.0,
                    projectile_speed: 14.0,
                    splash_radius: 0.8,
                    gravity: 7.0,
                    min_arc_height: 0.0,
                    max_arc_height: f32::INFINITY,
                    indirect_fire: false,
                    hit_radius: 0.12,
                    muzzle_height: 0.48,
                    muzzle_forward: 0.75,
                    spread: 0.0,
                    max_ammo: None,
                }),
            },
            UnitKind::Artillery => &UnitDef {
                name: "Artillery",
                max_hp: 150,
                speed: 1.0,
                radius: 0.5,
                vision_range: 10.0,
                turn_speed: Some(2.5),
                anchor_time: Some(5.0),
                cost: 260,
                export_value: 400,
                weapon: Some(WeaponDef {
                    projectile: ProjectileKind::ArtilleryShell,
                    damage: 150,
                    range: 20.0,
                    cooldown: 7.0,
                    projectile_speed: 6.5,
                    splash_radius: 2.8,
                    gravity: 6.5,
                    min_arc_height: 3.2,
                    max_arc_height: 6.5,
                    indirect_fire: true,
                    hit_radius: 0.26,
                    muzzle_height: 0.87,
                    muzzle_forward: 1.11,
                    spread: 0.0,
                    max_ammo: None,
                }),
            },
            UnitKind::Transporter => &UnitDef {
                name: "Transporter",
                max_hp: 200,
                speed: 3.5,
                radius: 0.5,
                vision_range: 11.5,
                turn_speed: Some(6.0),
                anchor_time: None,
                cost: 180,
                export_value: 290,
                weapon: None,
            },
            UnitKind::HeavyTank => &UnitDef {
                name: "Heavy Tank",
                max_hp: 360,
                speed: 1.6,
                radius: 0.5,
                vision_range: 12.0,
                turn_speed: Some(4.0),
                anchor_time: None,
                cost: 350,
                export_value: 550,
                weapon: Some(WeaponDef {
                    projectile: ProjectileKind::HeavyShell,
                    damage: 120,
                    range: 11.0,
                    cooldown: 6.0,
                    projectile_speed: 6.5,
                    splash_radius: 2.1,
                    gravity: 4.5,
                    min_arc_height: 0.0,
                    max_arc_height: f32::INFINITY,
                    indirect_fire: false,
                    hit_radius: 0.24,
                    muzzle_height: 0.62,
                    muzzle_forward: 1.32,
                    spread: 0.0,
                    max_ammo: None,
                }),
            },
        }
    }
}

/// Buildable structure types exposed by the map long-press build context menu.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum BuildingKind {
    ObservationTower,
    Barracks,
    Factory,
    Turret,
    Wall,
    Depot,
    Radar,
}

pub struct BuildingDef {
    pub name: &'static str,
    pub max_hp: i32,
    pub footprint: (u32, u32),    // occupied tiles: (width along X, depth along Z)
    pub build_time: f32,          // seconds until construction completes
    pub vision_range: f32,        // fog-of-war sight radius once completed
    pub construction_vision: f32, // smaller sight radius while under construction
    pub eye_height: f32,          // lookout height above terrain for 3D line-of-sight
    pub radar_range: f32,         // enemy blip detection radius through fog (0 = none)
    pub resupply_range: f32,      // radius within which friendly finite-ammo units refill (0 = none)
    pub can_produce: bool,        // true for production buildings supporting collection/rally points
    pub turn_speed: Option<f32>,  // radians per second for rotating turret head (None if static)
    pub weapon: Option<WeaponDef>,// built-in defensive weapon active once construction completes
}

impl BuildingDef {
    pub fn strength(&self) -> i32 {
        self.max_hp
    }
}

impl BuildingKind {
    #[allow(dead_code)]
    pub const ALL: [BuildingKind; 7] = [
        BuildingKind::ObservationTower,
        BuildingKind::Barracks,
        BuildingKind::Factory,
        BuildingKind::Turret,
        BuildingKind::Wall,
        BuildingKind::Depot,
        BuildingKind::Radar,
    ];

    pub fn name(self) -> &'static str {
        self.def().name
    }

    /// True if this building produces units and supports selecting a collection (rally) point.
    pub fn supports_rally_point(self) -> bool {
        self.def().can_produce
    }

    /// Units that can be trained/built by this structure.
    pub fn producible_units(self) -> &'static [UnitKind] {
        match self {
            BuildingKind::Barracks => &[UnitKind::Soldier, UnitKind::Scout],
            BuildingKind::Factory => &[
                UnitKind::LightTank,
                UnitKind::Transporter,
                UnitKind::HeavyTank,
                UnitKind::RocketLauncher,
            ],
            _ => &[],
        }
    }

    /// True if this building can train/build `unit`.
    pub fn can_produce_unit(self, unit: UnitKind) -> bool {
        self.producible_units().contains(&unit)
    }

    pub fn def(self) -> &'static BuildingDef {
        match self {
            BuildingKind::ObservationTower => &BuildingDef {
                name: "Observation Tower",
                max_hp: 250,
                footprint: (2, 2),
                build_time: 60.0,
                vision_range: 22.0,
                construction_vision: 5.0,
                eye_height: 2.4,
                radar_range: 0.0,
                resupply_range: 0.0,
                can_produce: false,
                turn_speed: None,
                weapon: None,
            },
            BuildingKind::Barracks => &BuildingDef {
                name: "Barracks",
                max_hp: 500,
                footprint: (3, 2),
                build_time: 75.0,
                vision_range: 10.0,
                construction_vision: 5.0,
                eye_height: 1.3,
                radar_range: 0.0,
                resupply_range: 0.0,
                can_produce: true,
                turn_speed: None,
                weapon: None,
            },
            BuildingKind::Factory => &BuildingDef {
                name: "Factory",
                max_hp: 700,
                footprint: (3, 3),
                build_time: 90.0,
                vision_range: 10.0,
                construction_vision: 5.0,
                eye_height: 1.6,
                radar_range: 0.0,
                resupply_range: 0.0,
                can_produce: true,
                turn_speed: None,
                weapon: None,
            },
            BuildingKind::Turret => &BuildingDef {
                name: "Turret",
                max_hp: 300,
                footprint: (1, 1),
                build_time: 45.0,
                vision_range: 12.0,
                construction_vision: 4.0,
                eye_height: 0.9,
                radar_range: 0.0,
                resupply_range: 0.0,
                can_produce: false,
                turn_speed: Some(7.0),
                weapon: Some(WeaponDef {
                    projectile: ProjectileKind::MediumShell,
                    damage: 50,
                    range: 11.0,
                    cooldown: 3.0,
                    projectile_speed: 12.0,
                    splash_radius: 1.1,
                    gravity: 6.0,
                    min_arc_height: 0.0,
                    max_arc_height: f32::INFINITY,
                    indirect_fire: false,
                    hit_radius: 0.16,
                    muzzle_height: 0.56,
                    muzzle_forward: 0.73,
                    spread: 0.0,
                    max_ammo: None,
                }),
            },
            BuildingKind::Wall => &BuildingDef {
                name: "Wall",
                max_hp: 400,
                footprint: (1, 1),
                build_time: 20.0,
                vision_range: 4.0,
                construction_vision: 3.0,
                eye_height: 1.0,
                radar_range: 0.0,
                resupply_range: 0.0,
                can_produce: false,
                turn_speed: None,
                weapon: None,
            },
            BuildingKind::Depot => &BuildingDef {
                name: "Depot",
                max_hp: 450,
                footprint: (2, 2),
                build_time: 50.0,
                vision_range: 9.0,
                construction_vision: 5.0,
                eye_height: 1.1,
                radar_range: 0.0,
                resupply_range: 4.5,
                can_produce: false,
                turn_speed: None,
                weapon: None,
            },
            BuildingKind::Radar => &BuildingDef {
                name: "Radar",
                max_hp: 300,
                footprint: (2, 2),
                build_time: 70.0,
                vision_range: 10.0,
                construction_vision: 5.0,
                eye_height: 2.0,
                radar_range: f32::INFINITY,
                resupply_range: 0.0,
                can_produce: false,
                turn_speed: None,
                weapon: None,
            },
        }
    }
}

/// Upgrades that can be installed onto completed structures via the Context Window Menu.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum BuildingUpgrade {
    MachineGun,
}

pub struct UpgradeDef {
    pub name: &'static str,
    pub short_name: &'static str,
    pub build_time: f32, // seconds to install
    pub turn_speed: Option<f32>,
    pub weapon: Option<WeaponDef>,
}

impl BuildingUpgrade {
    pub fn def(self) -> &'static UpgradeDef {
        match self {
            BuildingUpgrade::MachineGun => &UpgradeDef {
                name: "Machine Gun",
                short_name: "MG",
                build_time: 20.0,
                turn_speed: Some(10.0),
                weapon: Some(WeaponDef {
                    projectile: ProjectileKind::MachineGunBullet,
                    damage: 12,
                    range: 13.0,
                    cooldown: 0.25,
                    projectile_speed: 26.0,
                    splash_radius: 0.0,
                    gravity: 1.5,
                    min_arc_height: 0.0,
                    max_arc_height: f32::INFINITY,
                    indirect_fire: false,
                    hit_radius: 0.10,
                    muzzle_height: 2.75,
                    muzzle_forward: 0.85,
                    spread: 0.0,
                    max_ammo: None,
                }),
            },
        }
    }

    pub fn supports(self, kind: BuildingKind) -> bool {
        match self {
            BuildingUpgrade::MachineGun => kind == BuildingKind::ObservationTower,
        }
    }
}

/// Distinguishes selectable units and structures for UI grouping, portraits, and selection filtering.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum EntityKind {
    Unit(UnitKind),
    Building(BuildingKind),
}

impl EntityKind {
    pub fn name(self) -> &'static str {
        match self {
            EntityKind::Unit(k) => k.def().name,
            EntityKind::Building(k) => k.def().name,
        }
    }

    pub fn strength(self) -> i32 {
        match self {
            EntityKind::Unit(k) => k.def().strength(),
            EntityKind::Building(k) => k.def().strength(),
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
            assert!(d.max_hp > 0 && d.speed > 0.0 && d.vision_range > 0.0, "{}", d.name);
            assert!(d.export_value > 0, "{}", d.name);
            assert!(d.turn_speed.is_none_or(|ts| ts > 0.0), "{}", d.name);
            assert!(d.anchor_time.is_none_or(|t| t > 0.0), "{}", d.name);
            if let Some(w) = d.weapon {
                assert!(w.damage > 0 && w.range > 0.0 && w.cooldown > 0.0, "{}", d.name);
                assert!(w.projectile_speed > 0.0 && w.gravity > 0.0, "{}", d.name);
                assert!(w.splash_radius >= 0.0 && w.hit_radius > 0.0, "{}", d.name);
                assert!(w.min_arc_height >= 0.0 && w.max_arc_height >= w.min_arc_height);
                assert!(w.spread >= 0.0, "{}", d.name);
                assert!(w.max_ammo.is_none_or(|a| a > 0), "{}", d.name);
            }
        }
        assert!(SEPARATION_CELL >= 2.0 * MAX_UNIT_RADIUS);
    }

    #[test]
    fn scout_has_the_largest_vision_range() {
        let scout_vision = UnitKind::Scout.def().vision_range;
        for kind in UnitKind::ALL {
            if kind != UnitKind::Scout {
                assert!(
                    scout_vision > kind.def().vision_range,
                    "Scout ({scout_vision}) should see farther than {:?} ({})",
                    kind,
                    kind.def().vision_range
                );
            }
        }
    }

    #[test]
    fn vehicles_have_turn_speeds_and_lightweight_units_do_not() {
        assert!(UnitKind::Scout.def().turn_speed.is_none());
        assert!(UnitKind::Soldier.def().turn_speed.is_none());
        let lt = UnitKind::LightTank.def().turn_speed.expect("light tank turns");
        let tp = UnitKind::Transporter.def().turn_speed.expect("transporter turns");
        let ht = UnitKind::HeavyTank.def().turn_speed.expect("heavy tank turns");
        assert!(lt > tp && tp > ht, "lighter vehicles should turn faster than heavier vehicles");
    }

    #[test]
    fn tank_weapons_match_cooldowns_speed_damage_and_splash_tiers() {
        let lw = UnitKind::LightTank.def().weapon.expect("light tank weapon");
        let hw = UnitKind::HeavyTank.def().weapon.expect("heavy tank weapon");

        assert_eq!(lw.cooldown, 4.0);
        assert_eq!(hw.cooldown, 6.0);
        assert!(hw.damage > lw.damage);
        assert!(hw.splash_radius > lw.splash_radius);
        assert!(hw.projectile_speed < lw.projectile_speed);
        assert!(hw.hit_radius > lw.hit_radius);
    }

    #[test]
    fn transporter_is_unarmed_faster_than_soldiers_and_holds_12_soldiers() {
        let tp = UnitKind::Transporter.def();
        let soldier = UnitKind::Soldier.def();
        let heavy = UnitKind::HeavyTank.def();
        assert!(tp.weapon.is_none(), "Transporter should be an unarmed troop carrier");
        assert!(!UnitKind::Transporter.default_auto_attack());
        assert_eq!(UnitKind::Transporter.transport_capacity(), 12);
        assert_eq!(UnitKind::LightTank.transport_capacity(), 0);
        assert!(tp.speed > soldier.speed, "Transporter should move faster than Soldiers on foot");
        assert!(tp.speed > heavy.speed, "wheeled Transporter should outpace Heavy Tank");
    }

    #[test]
    fn artillery_is_slower_than_heavy_tank_has_5s_anchor_and_wide_high_arc_range() {
        let art = UnitKind::Artillery.def();
        let heavy = UnitKind::HeavyTank.def();
        assert!(art.speed < heavy.speed, "artillery should be slower than heavy tank");
        assert_eq!(art.anchor_time, Some(5.0));
        let aw = art.weapon.expect("artillery weapon");
        let hw = heavy.weapon.expect("heavy tank weapon");
        assert!(aw.range > hw.range * 1.5, "artillery should have a much wider range");
        assert!(aw.min_arc_height > 2.0 && aw.indirect_fire);
    }

    #[test]
    fn rocket_launcher_is_fast_fragile_long_range_imprecise_and_holds_12_rockets() {
        let rl = UnitKind::RocketLauncher.def();
        let light = UnitKind::LightTank.def();
        let transporter = UnitKind::Transporter.def();
        let heavy = UnitKind::HeavyTank.def();
        let soldier = UnitKind::Soldier.def();

        // Low health: fragile compared to frontline units
        assert!(rl.max_hp < soldier.max_hp && rl.max_hp < light.max_hp);
        // Fast similar to a light tank
        assert!((rl.speed - light.speed).abs() <= 0.5 && rl.speed > transporter.speed);
        assert!(rl.anchor_time.is_none());

        let w = rl.weapon.expect("rocket launcher weapon");
        let hw = heavy.weapon.expect("heavy tank weapon");
        assert_eq!(w.projectile, ProjectileKind::Rocket);
        assert_eq!(w.max_ammo, Some(12));
        assert!(w.cooldown <= 0.35, "rockets should fire rapidly");
        assert!(w.range > hw.range, "rocket launcher should have high range");
        assert!(w.spread >= 2.0, "rocket launcher should be imprecise and spray the target area");
        assert!(BuildingKind::Depot.def().resupply_range > 0.0);
    }

    #[test]
    fn every_kind_has_a_distinct_name() {
        let mut names: Vec<_> = UnitKind::ALL.iter().map(|k| k.def().name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), UnitKind::ALL.len());
    }

    #[test]
    fn building_defs_respect_invariants_and_observation_tower_is_first() {
        assert_eq!(BuildingKind::ALL[0], BuildingKind::ObservationTower);
        let obs = BuildingKind::ObservationTower.def();
        assert_eq!(obs.build_time, 60.0, "Observation Tower should take 1 minute to build");
        assert!(
            obs.vision_range > UnitKind::Scout.def().vision_range,
            "Observation Tower should see farther than a Scout"
        );

        let mut names: Vec<_> = BuildingKind::ALL.iter().map(|k| k.def().name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), BuildingKind::ALL.len());

        for k in BuildingKind::ALL {
            let d = k.def();
            assert!(d.max_hp > 0, "{}", d.name);
            assert!(d.footprint.0 >= 1 && d.footprint.1 >= 1, "{}", d.name);
            assert!(d.build_time > 0.0, "{}", d.name);
            assert!(d.vision_range >= d.construction_vision && d.construction_vision > 0.0, "{}", d.name);
            assert!(d.resupply_range >= 0.0, "{}", d.name);
            assert!(d.turn_speed.is_none_or(|ts| ts > 0.0), "{}", d.name);
            if let Some(w) = d.weapon {
                assert!(w.damage > 0 && w.range > 0.0 && w.cooldown > 0.0, "{}", d.name);
                assert!(w.projectile_speed > 0.0 && w.gravity > 0.0, "{}", d.name);
                assert!(w.splash_radius >= 0.0 && w.hit_radius > 0.0, "{}", d.name);
            }
        }
        let turret = BuildingKind::Turret.def();
        assert!(turret.weapon.is_some(), "Turret should have a built-in weapon");
        assert!(turret.turn_speed.is_some(), "Turret should rotate to aim at targets");
    }

    #[test]
    fn soldiers_and_scouts_have_short_range_low_damage_machine_guns() {
        let light = UnitKind::LightTank.def().weapon.expect("light tank weapon");
        let tower_mg = BuildingUpgrade::MachineGun.def().weapon.expect("tower mg");

        for kind in [UnitKind::Soldier, UnitKind::Scout] {
            let def = kind.def();
            let w = def.weapon.unwrap_or_else(|| panic!("{kind:?} should have a machine gun"));
            assert_eq!(w.projectile, ProjectileKind::MachineGunBullet);
            assert!(w.cooldown <= 0.35, "{kind:?} machine gun should fire rapidly");
            assert!(
                w.damage < tower_mg.damage && w.damage < light.damage,
                "{kind:?} machine gun should have low damage (got {})",
                w.damage
            );
            assert!(
                w.range <= 5.0 && w.range < light.range && w.range < def.vision_range,
                "{kind:?} fire range ({}) should be small compared to LightTank ({}) and vision ({})",
                w.range,
                light.range,
                def.vision_range
            );
            assert_eq!(w.splash_radius, 0.0);
            assert!(!w.indirect_fire);
            assert!(w.max_ammo.is_none());
        }
    }

    #[test]
    fn unit_costs_export_profit_and_health_scaled_build_times_hold() {
        let soldier_cost = UnitKind::Soldier.def().cost;
        for kind in UnitKind::ALL {
            let def = kind.def();
            assert!(def.cost > 0, "{} must have positive cost", def.name);
            assert!(
                def.export_value > def.cost,
                "{} export_value ({}) should exceed cost ({})",
                def.name,
                def.export_value,
                def.cost
            );
            assert!(def.build_time() > 0.0, "{} must have positive build time", def.name);
            if kind != UnitKind::Soldier {
                assert!(
                    soldier_cost < def.cost,
                    "Soldier ({soldier_cost}) must be cheaper than {} ({})",
                    def.name,
                    def.cost
                );
            }
        }

        // Build time strictly tracks health: HeavyTank > Transporter > LightTank > Soldier > RocketLauncher > Scout
        assert!(UnitKind::HeavyTank.def().build_time() > UnitKind::Transporter.def().build_time());
        assert!(UnitKind::Transporter.def().build_time() > UnitKind::LightTank.def().build_time());
        assert!(UnitKind::LightTank.def().build_time() > UnitKind::Soldier.def().build_time());
        assert!(UnitKind::Soldier.def().build_time() > UnitKind::RocketLauncher.def().build_time());
        assert!(UnitKind::RocketLauncher.def().build_time() > UnitKind::Scout.def().build_time());

        // Building production rosters
        assert_eq!(
            BuildingKind::Barracks.producible_units(),
            &[UnitKind::Soldier, UnitKind::Scout]
        );
        assert_eq!(
            BuildingKind::Factory.producible_units(),
            &[
                UnitKind::LightTank,
                UnitKind::Transporter,
                UnitKind::HeavyTank,
                UnitKind::RocketLauncher,
            ]
        );
        assert!(BuildingKind::Depot.producible_units().is_empty());
        assert!(BuildingKind::Turret.producible_units().is_empty());
    }
}
