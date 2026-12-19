use crate::config::TICK_DURATION;
use crate::sim::components::{AttackTarget, Facing, MoveTarget, Position};
use crate::sim::defs::{UnitKind, MAX_UNIT_RADIUS};
use crate::sim::ecs::Entity;
use crate::sim::map::{terrain::TerrainKind, Map};
use crate::sim::projectile::{ImpactEffect, Projectile, Vec3};
use crate::sim::World;

/// Max angular error (radians) between hull facing and target to fire when aiming.
const FIRE_ARC: f32 = 0.21; // ~12 degrees
/// Max angular error (radians) for opportunistic shots while moving on a Move order.
const MOVE_FIRE_ARC: f32 = 0.35; // ~20 degrees
/// Re-path chase target if target moved further than this from current MoveTarget.
const CHASE_REPATH_DIST: f32 = 0.75;
/// When approaching an out-of-range target, drive slightly inside max range before stopping
/// so minor separation nudges don't bounce the unit out of range.
const APPROACH_STOP_MARGIN: f32 = 0.35;
/// Height below which rock tiles intercept flying shells.
const ROCK_BLOCK_HEIGHT: f32 = 1.2;
/// Hard safety lifetime for projectiles (10 seconds at 20 Hz).
const MAX_PROJECTILE_TICKS: u32 = 200;

/// Must run at the start of `tick()`, before `update_combat` and `update_projectiles`.
pub fn snapshot_projectiles(w: &mut World) {
    for p in &mut w.projectiles {
        p.prev_pos = p.pos;
    }
    for imp in &mut w.impacts {
        imp.prev_age = imp.age;
    }
}

/// True if no `Rock` tile blocks the line between `from` and `to`.
/// Unlike movement line-of-sight, shells may fire across `Water`.
pub fn weapon_line_of_sight(map: &Map, from: Position, to: Position) -> bool {
    let dx = to.x - from.x;
    let dz = to.z - from.z;
    let d = (dx * dx + dz * dz).sqrt();
    if d <= 1e-4 {
        return true;
    }
    let steps = (d / 0.25).ceil().max(1.0) as usize;
    for s in 1..steps {
        let t = s as f32 / steps as f32;
        let p = Position { x: from.x + dx * t, z: from.z + dz * t };
        let Some(tile) = map.world_to_tile(p) else {
            return false;
        };
        if map.kind_at(tile) == Some(TerrainKind::Rock) {
            return false;
        }
    }
    true
}

/// Ticks weapon cooldowns, acquires targets (explicit Attack orders + idle auto-fire),
/// rotates tanks to aim, chases out-of-range Attack targets, and launches projectiles.
pub fn update_combat(w: &mut World) {
    let armed: Vec<Entity> = w.weapons.iter().map(|(e, _)| e).collect();

    for e in armed {
        if !w.entities.is_alive(e) {
            continue;
        }
        let Some(&pos) = w.positions.get(e) else {
            continue;
        };
        let Some(owner) = w.owners.get(e).map(|o| o.0) else {
            continue;
        };

        // 1. Tick down reload cooldown and clear previous tick's engaged flag
        let (weapon_def, ready) = {
            let Some(wpn) = w.weapons.get_mut(e) else {
                continue;
            };
            if wpn.cooldown_ticks > 0 {
                wpn.cooldown_ticks -= 1;
            }
            wpn.engaged = false;
            (wpn.def, wpn.cooldown_ticks == 0)
        };

        // 2. Resolve explicit AttackTarget (if any) or fall back to auto-fire
        let order = w.attack_targets.get(e).copied();
        match order {
            Some(AttackTarget::Unit(target)) => {
                if !is_valid_enemy(w, target, owner) {
                    w.attack_targets.remove(e);
                    w.move_targets.remove(e);
                    w.paths.remove(e);
                    // Fall through to idle auto-acquire this tick
                    try_idle_engage(w, e, pos, owner, weapon_def, ready);
                    continue;
                }
                let tpos = *w.positions.get(target).unwrap();
                let d = dist(pos, tpos);
                let stop_range = if w.move_targets.get(e).is_some() {
                    (weapon_def.range - APPROACH_STOP_MARGIN).max(0.5)
                } else {
                    weapon_def.range
                };
                if d <= stop_range && weapon_line_of_sight(&w.map, pos, tpos) {
                    w.move_targets.remove(e);
                    w.paths.remove(e);
                    let aim_y = w.kinds.get(target).copied().map_or(0.35, target_aim_height);
                    aim_and_fire(w, e, pos, owner, tpos, aim_y, weapon_def, ready);
                } else {
                    chase_position(w, e, tpos);
                }
            }
            Some(AttackTarget::Ground(gpos)) => {
                let d = dist(pos, gpos);
                let stop_range = if w.move_targets.get(e).is_some() {
                    (weapon_def.range - APPROACH_STOP_MARGIN).max(0.5)
                } else {
                    weapon_def.range
                };
                if d <= stop_range && weapon_line_of_sight(&w.map, pos, gpos) {
                    w.move_targets.remove(e);
                    w.paths.remove(e);
                    aim_and_fire(w, e, pos, owner, gpos, 0.0, weapon_def, ready);
                } else {
                    chase_position(w, e, gpos);
                }
            }
            None => {
                if !w.is_unit_moving(e) {
                    try_idle_engage(w, e, pos, owner, weapon_def, ready);
                } else if ready {
                    // Moving on an explicit Move order: take opportunistic shots only if already aimed
                    let facing_arc = w.facings.get(e).copied().map(|f| (f, MOVE_FIRE_ARC));
                    if let Some((enemy, tpos)) =
                        find_nearest_enemy(w, pos, owner, weapon_def.range, facing_arc)
                    {
                        let aim_y = w.kinds.get(enemy).copied().map_or(0.35, target_aim_height);
                        fire_projectile(w, e, pos, owner, tpos, aim_y, weapon_def);
                    }
                }
            }
        }
    }
}

fn try_idle_engage(
    w: &mut World,
    e: Entity,
    pos: Position,
    owner: u8,
    weapon_def: crate::sim::defs::WeaponDef,
    ready: bool,
) {
    if let Some((enemy, tpos)) = find_nearest_enemy(w, pos, owner, weapon_def.range, None) {
        let aim_y = w.kinds.get(enemy).copied().map_or(0.35, target_aim_height);
        aim_and_fire(w, e, pos, owner, tpos, aim_y, weapon_def, ready);
    }
}

fn aim_and_fire(
    w: &mut World,
    e: Entity,
    pos: Position,
    owner: u8,
    tpos: Position,
    aim_y: f32,
    weapon_def: crate::sim::defs::WeaponDef,
    ready: bool,
) {
    if let Some(wpn) = w.weapons.get_mut(e) {
        wpn.engaged = true;
    }

    let dx = tpos.x - pos.x;
    let dz = tpos.z - pos.z;
    let aligned = if dx * dx + dz * dz <= 1e-6 {
        true
    } else if let (Some(facing), Some(ts)) = (w.facings.get_mut(e), w.turn_speeds.get(e)) {
        let desired = Facing::from_dir(dx, dz);
        let (next, _, rem) = facing.step_toward(desired, ts.0 * TICK_DURATION);
        *facing = next;
        rem <= FIRE_ARC
    } else {
        true
    };

    if aligned && ready {
        fire_projectile(w, e, pos, owner, tpos, aim_y, weapon_def);
    }
}

fn chase_position(w: &mut World, e: Entity, tpos: Position) {
    let need_update = match w.move_targets.get(e) {
        None => true,
        Some(mt) => dist(mt.0, tpos) > CHASE_REPATH_DIST,
    };
    if !need_update {
        return;
    }
    let radius = w.radii.get(e).map_or(MAX_UNIT_RADIUS, |r| r.0);
    let clamped = w.map.clamp(tpos, radius);
    if let Some(dest) = w.map.nearest_passable(clamped) {
        w.move_targets.insert(e, MoveTarget(dest));
        w.paths.remove(e);
    }
}

fn fire_projectile(
    w: &mut World,
    shooter: Entity,
    pos: Position,
    owner: u8,
    tpos: Position,
    aim_y: f32,
    weapon_def: crate::sim::defs::WeaponDef,
) {
    let d = dist(pos, tpos);
    let (fx, fz) = if let Some(&facing) = w.facings.get(shooter) {
        facing.dir()
    } else if d > 1e-4 {
        ((tpos.x - pos.x) / d, (tpos.z - pos.z) / d)
    } else {
        (0.0, 1.0)
    };

    // Keep muzzle in front of turret without spawning behind a point-blank target
    let forward = weapon_def.muzzle_forward.min((d - 0.15).max(0.0));
    let muzzle = Vec3::new(pos.x + fx * forward, weapon_def.muzzle_height, pos.z + fz * forward);
    let aim_point = Vec3::new(tpos.x, aim_y, tpos.z);

    let proj = Projectile::launch(owner, weapon_def, muzzle, aim_point);
    w.projectiles.push(proj);

    if let Some(wpn) = w.weapons.get_mut(shooter) {
        wpn.cooldown_ticks = wpn.reload_ticks();
    }
}

/// Advances all in-flight projectiles, checks direct hits / rock / ground impacts,
/// applies enemy-only splash damage with linear falloff, and ages impact effects.
pub fn update_projectiles(w: &mut World) {
    for imp in &mut w.impacts {
        imp.age += TICK_DURATION;
    }
    w.impacts.retain(|imp| imp.age < imp.duration);

    let active = std::mem::take(&mut w.projectiles);
    let mut surviving = Vec::with_capacity(active.len());

    for mut p in active {
        let start = p.pos;
        p.step(TICK_DURATION);

        let mut impact_t: Option<f32> = None;

        // 1. Direct collision with enemy units along the segment start -> p.pos
        if let Some(t) = find_enemy_hit_t(w, p.owner, start, p.pos, p.hit_radius) {
            impact_t = Some(t);
        }

        // 2. Rock obstacle collision along the segment
        if let Some(t) = find_rock_hit_t(&w.map, start, p.pos) {
            impact_t = Some(impact_t.map_or(t, |cur| cur.min(t)));
        }

        // 3. Ground plane impact (y <= 0)
        if p.pos.y <= 0.0 {
            let t = if start.y > 0.0 && (start.y - p.pos.y) > 1e-6 {
                (start.y / (start.y - p.pos.y)).clamp(0.0, 1.0)
            } else {
                1.0
            };
            impact_t = Some(impact_t.map_or(t, |cur| cur.min(t)));
        }

        if let Some(t) = impact_t {
            let mut hit_pos = start.lerp(p.pos, t);
            hit_pos.y = hit_pos.y.max(0.0);
            apply_splash_damage(w, p.owner, hit_pos, p.damage, p.splash_radius, p.hit_radius);
            w.impacts.push(ImpactEffect::new(p.kind, hit_pos, p.splash_radius));
            continue;
        }

        // 4. Discard shells that fly outside the map or exceed max lifetime
        let in_bounds = p.pos.x >= w.map.min_x()
            && p.pos.x <= w.map.max_x()
            && p.pos.z >= w.map.min_z()
            && p.pos.z <= w.map.max_z();
        if in_bounds && p.age_ticks < MAX_PROJECTILE_TICKS {
            surviving.push(p);
        }
    }

    w.projectiles = surviving;
}

fn find_enemy_hit_t(
    w: &World,
    shooter_owner: u8,
    start: Vec3,
    end: Vec3,
    hit_radius: f32,
) -> Option<f32> {
    let seg_x = end.x - start.x;
    let seg_z = end.z - start.z;
    let seg_len_sq = seg_x * seg_x + seg_z * seg_z;
    let mut best_t: Option<f32> = None;

    for (e, &epos) in w.positions.iter() {
        if !is_valid_enemy(w, e, shooter_owner) {
            continue;
        }
        let radius = w.radii.get(e).map_or(MAX_UNIT_RADIUS, |r| r.0) + hit_radius;
        let height = w.kinds.get(e).copied().map_or(0.8, unit_hit_height) + hit_radius;

        let t = if seg_len_sq > 1e-8 {
            (((epos.x - start.x) * seg_x + (epos.z - start.z) * seg_z) / seg_len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let px = start.x + seg_x * t;
        let py = start.y + (end.y - start.y) * t;
        let pz = start.z + seg_z * t;

        if py < -hit_radius || py > height {
            continue;
        }
        let dx = px - epos.x;
        let dz = pz - epos.z;
        if dx * dx + dz * dz <= radius * radius {
            best_t = Some(best_t.map_or(t, |cur| cur.min(t)));
        }
    }

    best_t
}

fn find_rock_hit_t(map: &Map, start: Vec3, end: Vec3) -> Option<f32> {
    let dx = end.x - start.x;
    let dz = end.z - start.z;
    let d = (dx * dx + dz * dz).sqrt();
    let steps = (d / 0.25).ceil().max(1.0) as usize;

    for s in 1..=steps {
        let t = s as f32 / steps as f32;
        let y = start.y + (end.y - start.y) * t;
        if y >= ROCK_BLOCK_HEIGHT {
            continue;
        }
        let p = Position { x: start.x + dx * t, z: start.z + dz * t };
        if let Some(tile) = map.world_to_tile(p) {
            if map.kind_at(tile) == Some(TerrainKind::Rock) {
                return Some(t);
            }
        }
    }
    None
}

fn apply_splash_damage(
    w: &mut World,
    shooter_owner: u8,
    impact: Vec3,
    peak_damage: i32,
    splash_radius: f32,
    hit_radius: f32,
) {
    let mut hits: Vec<(Entity, i32)> = Vec::new();

    for (e, &epos) in w.positions.iter() {
        if !is_valid_enemy(w, e, shooter_owner) {
            continue;
        }
        let unit_radius = w.radii.get(e).map_or(MAX_UNIT_RADIUS, |r| r.0);
        let dx = epos.x - impact.x;
        let dz = epos.z - impact.z;
        let center_dist = (dx * dx + dz * dz).sqrt();
        let edge_dist = (center_dist - unit_radius - hit_radius).max(0.0);

        if edge_dist <= splash_radius {
            let falloff = if splash_radius > 1e-4 {
                1.0 - 0.75 * (edge_dist / splash_radius).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let dmg = ((peak_damage as f32) * falloff).round().max(1.0) as i32;
            hits.push((e, dmg));
        }
    }

    for (e, dmg) in hits {
        if let Some(health) = w.healths.get_mut(e) {
            health.current -= dmg;
        }
    }
}

fn is_valid_enemy(w: &World, target: Entity, shooter_owner: u8) -> bool {
    w.entities.is_alive(target)
        && w.positions.get(target).is_some()
        && w.healths.get(target).is_some_and(|h| h.current > 0)
        && w.owners.get(target).is_some_and(|o| o.0 != shooter_owner)
}

fn find_nearest_enemy(
    w: &World,
    from: Position,
    shooter_owner: u8,
    range: f32,
    facing_constraint: Option<(Facing, f32)>,
) -> Option<(Entity, Position)> {
    let range_sq = range * range;
    let mut best: Option<(Entity, Position, f32)> = None;

    for (e, &epos) in w.positions.iter() {
        if !is_valid_enemy(w, e, shooter_owner) {
            continue;
        }
        let dx = epos.x - from.x;
        let dz = epos.z - from.z;
        let d2 = dx * dx + dz * dz;
        if d2 > range_sq {
            continue;
        }
        if let Some((facing, max_arc)) = facing_constraint {
            if d2 > 1e-6 {
                let desired = Facing::from_dir(dx, dz);
                if facing.shortest_diff(desired).abs() > max_arc {
                    continue;
                }
            }
        }
        if !weapon_line_of_sight(&w.map, from, epos) {
            continue;
        }

        let better = match best {
            None => true,
            Some((be, _, bd2)) => {
                d2 < bd2 - 1e-4
                    || ((d2 - bd2).abs() <= 1e-4 && (e.index, e.generation) < (be.index, be.generation))
            }
        };
        if better {
            best = Some((e, epos, d2));
        }
    }

    best.map(|(e, p, _)| (e, p))
}

fn target_aim_height(kind: UnitKind) -> f32 {
    match kind {
        UnitKind::Scout => 0.30,
        UnitKind::Soldier => 0.40,
        UnitKind::LightTank => 0.28,
        UnitKind::MediumTank => 0.36,
        UnitKind::HeavyTank => 0.48,
    }
}

fn unit_hit_height(kind: UnitKind) -> f32 {
    match kind {
        UnitKind::Scout => 0.60,
        UnitKind::Soldier => 0.80,
        UnitKind::LightTank => 0.55,
        UnitKind::MediumTank => 0.70,
        UnitKind::HeavyTank => 0.95,
    }
}

fn dist(a: Position, b: Position) -> f32 {
    let dx = b.x - a.x;
    let dz = b.z - a.z;
    (dx * dx + dz * dz).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TICK_RATE;
    use crate::sim::commands::Command;
    use crate::sim::defs::ProjectileKind;
    use crate::sim::Sim;

    fn empty_sim() -> Sim {
        let mut sim = Sim::new();
        let all: Vec<Entity> = sim.world.positions.iter().map(|(e, _)| e).collect();
        for e in all {
            sim.world.despawn(e);
        }
        sim
    }

    #[test]
    fn tank_cooldowns_enforce_exact_4s_5s_6s_intervals() {
        for (kind, expected_secs, expected_proj) in [
            (UnitKind::LightTank, 4.0_f32, ProjectileKind::LightShell),
            (UnitKind::MediumTank, 5.0_f32, ProjectileKind::MediumShell),
            (UnitKind::HeavyTank, 6.0_f32, ProjectileKind::HeavyShell),
        ] {
            let mut sim = empty_sim();
            // Player tank facing East (+X), enemy Soldier 5 units East (already aimed!)
            let tank = sim.world.spawn_unit(kind, Position { x: -10.5, z: -8.5 }, 0);
            let dummy = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -5.5, z: -8.5 }, 1);
            // Give dummy huge HP so it survives multiple shots without firing back
            sim.world.healths.get_mut(dummy).unwrap().current = 10_000;
            sim.world.healths.get_mut(dummy).unwrap().max = 10_000;

            // Tick 1: tank should fire immediately
            sim.tick();
            assert_eq!(sim.world.projectiles.len(), 1, "{kind:?} should fire on tick 1");
            assert_eq!(sim.world.projectiles[0].kind, expected_proj);

            let expected_ticks = (expected_secs * TICK_RATE).round() as u32;
            assert_eq!(
                sim.world.weapons.get(tank).unwrap().cooldown_ticks,
                expected_ticks,
                "{kind:?} cooldown should be {expected_secs}s ({expected_ticks} ticks)"
            );

            // Advance `expected_ticks - 1` ticks: tank must NOT fire a second shot yet
            for tick in 1..expected_ticks {
                sim.world.projectiles.clear();
                sim.tick();
                assert!(
                    sim.world.projectiles.is_empty(),
                    "{kind:?} fired early on tick {tick} (before {expected_secs}s cooldown)"
                );
            }

            // On exact cooldown tick (`expected_ticks`), tank MUST fire again
            sim.world.projectiles.clear();
            sim.tick();
            assert_eq!(
                sim.world.projectiles.len(),
                1,
                "{kind:?} should fire again right after {expected_secs}s cooldown"
            );
        }
    }

    #[test]
    fn heavy_tank_splash_damages_nearby_enemies_and_spares_allies() {
        let mut sim = empty_sim();
        let heavy = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -11.5, z: -8.5 }, 0);
        // Primary enemy 6 units East, secondary enemy 1.2 units North of primary (within 2.1 splash)
        let primary = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -5.5, z: -8.5 }, 1);
        let nearby_enemy = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -5.5, z: -7.3 }, 1);
        let far_enemy = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -5.5, z: -4.5 }, 1);
        // Friendly Scout right next to primary enemy should NOT take friendly splash damage
        let ally = sim.world.spawn_unit(UnitKind::Scout, Position { x: -5.5, z: -9.5 }, 0);
        // Disarm the enemy HeavyTank so only our player HeavyTank shoots
        sim.world.weapons.remove(primary);

        let primary_hp0 = sim.world.healths.get(primary).unwrap().current;
        let nearby_hp0 = sim.world.healths.get(nearby_enemy).unwrap().current;
        let far_hp0 = sim.world.healths.get(far_enemy).unwrap().current;
        let ally_hp0 = sim.world.healths.get(ally).unwrap().current;

        sim.push_command(Command::AttackUnit { units: vec![heavy], target: primary });
        // Run enough ticks for 1 shell to fly ~6 units at 6.5 u/s (~19 ticks) and impact
        for _ in 0..35 {
            sim.tick();
        }

        let primary_hp = sim.world.healths.get(primary).unwrap().current;
        let nearby_hp = sim.world.healths.get(nearby_enemy).unwrap().current;
        let far_hp = sim.world.healths.get(far_enemy).unwrap().current;
        let ally_hp = sim.world.healths.get(ally).unwrap().current;

        assert_eq!(primary_hp0 - primary_hp, 120, "direct HeavyTank hit should deal full 120 dmg");
        assert!(
            nearby_hp < nearby_hp0 && (nearby_hp0 - nearby_hp) < 120,
            "nearby enemy should take partial splash damage (lost {})",
            nearby_hp0 - nearby_hp
        );
        assert_eq!(far_hp, far_hp0, "enemy outside splash radius should take no damage");
        assert_eq!(ally_hp, ally_hp0, "friendly unit should not take friendly splash damage");
    }

    #[test]
    fn attack_command_chases_out_of_range_enemy_turns_and_destroys_it() {
        let mut sim = empty_sim();
        // Spawn player HeavyTank facing East, enemy Scout 13 units West (out of range AND behind!)
        let tank = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -1.5, z: -8.5 }, 0);
        let enemy = sim.world.spawn_unit(UnitKind::Scout, Position { x: -14.5, z: -8.5 }, 1);

        sim.push_command(Command::AttackUnit { units: vec![tank], target: enemy });

        for _ in 0..200 {
            sim.tick();
        }

        assert!(!sim.world.entities.is_alive(enemy), "HeavyTank should chase, turn, and destroy the enemy Scout");
        assert!(sim.world.attack_targets.get(tank).is_none(), "AttackTarget should clear once enemy dies");
    }

    #[test]
    fn rock_ridge_blocks_shots_while_water_allows_shooting_across() {
        let map = crate::sim::map::generate::test_map();
        // Rock ridge sits around x = -0.5..+0.5, z = -10.5..-4.5 (check two passable points across it)
        let west_of_ridge = Position { x: -3.5, z: -8.5 };
        let east_of_ridge = Position { x: 3.5, z: -8.5 };
        assert!(
            !weapon_line_of_sight(&map, west_of_ridge, east_of_ridge),
            "rock ridge should block weapon line of sight"
        );

        // Lake sits around the northeast/east side; find a horizontal pair spanning Water with no Rock
        let mut water_pair = None;
        for tz in 0..map.depth() as i32 {
            for tx in 2..(map.width() as i32 - 2) {
                let c = crate::sim::map::TileCoord { x: tx, z: tz };
                let l = crate::sim::map::TileCoord { x: tx - 2, z: tz };
                let r = crate::sim::map::TileCoord { x: tx + 2, z: tz };
                if map.kind_at(c) == Some(TerrainKind::Water)
                    && map.kind_at(l).is_some_and(TerrainKind::passable)
                    && map.kind_at(r).is_some_and(TerrainKind::passable)
                {
                    water_pair = Some((map.tile_center(l), map.tile_center(r)));
                    break;
                }
            }
            if water_pair.is_some() {
                break;
            }
        }
        if let Some((a, b)) = water_pair {
            assert!(
                weapon_line_of_sight(&map, a, b),
                "tanks should be able to shoot across water"
            );
        }
    }

    #[test]
    fn attack_ground_drives_until_in_range_then_stops_and_fires_at_position() {
        let mut sim = empty_sim();
        // MediumTank has range 9.5; spawn 12 units West of target ground position on open grass
        let start = Position { x: -14.5, z: -12.5 };
        let target = Position { x: -2.5, z: -12.5 };
        let tank = sim.world.spawn_unit(UnitKind::MediumTank, start, 0);
        let range = UnitKind::MediumTank.def().weapon.unwrap().range;

        sim.push_command(Command::AttackGround { units: vec![tank], target });

        let mut fired_impact = None;
        for _ in 0..120 {
            sim.tick();
            if let Some(imp) = sim.world.impacts.first() {
                fired_impact = Some(imp.pos);
                break;
            }
        }

        let final_pos = *sim.world.positions.get(tank).unwrap();
        let d_to_target = dist(final_pos, target);
        assert!(
            d_to_target > range - 1.5 && d_to_target <= range,
            "tank should stop near max range ({range}) instead of driving onto target (dist={d_to_target})"
        );
        assert!(sim.world.move_targets.get(tank).is_none(), "tank should stop moving once in range");

        let hit = fired_impact.expect("tank should fire and impact the attacked ground position");
        assert!(
            ((hit.x - target.x).powi(2) + (hit.z - target.z).powi(2)).sqrt() < 0.35,
            "shell should land at attacked ground position ({}, {}), hit ({}, {})",
            target.x,
            target.z,
            hit.x,
            hit.z
        );
    }

    #[test]
    fn attack_ground_already_in_range_stays_put_turns_and_fires() {
        let mut sim = empty_sim();
        let start = Position { x: -10.5, z: -8.5 };
        // 5 units South (+Z) — well within HeavyTank's 11.0 range, requires 90° turn from East
        let target = Position { x: -10.5, z: -3.5 };
        let tank = sim.world.spawn_unit(UnitKind::HeavyTank, start, 0);

        sim.push_command(Command::AttackGround { units: vec![tank], target });

        let mut fired = false;
        for _ in 0..40 {
            sim.tick();
            if !sim.world.projectiles.is_empty() {
                fired = true;
                break;
            }
        }

        assert!(fired, "in-range tank should turn and fire at ground target");
        let pos = *sim.world.positions.get(tank).unwrap();
        assert!(
            dist(pos, start) < 1e-4,
            "in-range tank should not move when attacking ground (moved {})",
            dist(pos, start)
        );
    }
}
