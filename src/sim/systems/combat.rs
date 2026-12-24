use crate::config::TICK_DURATION;
use crate::sim::components::{AnchorPhase, AttackTarget, Facing, MoveTarget, Position, Weapon};
use crate::sim::defs::{BuildingKind, ProjectileKind, UnitKind, MAX_UNIT_RADIUS};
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

fn has_fire_los(map: &Map, from: Position, to: Position, indirect_fire: bool) -> bool {
    indirect_fire || weapon_line_of_sight(map, from, to)
}

/// Advances ground-anchor deployment timers, ticks weapon cooldowns, refills finite-ammo units
/// near friendly completed Depots, acquires targets (explicit Attack orders + retaliatory
/// auto-fire), rotates to aim, chases out-of-range targets, and launches projectiles.
pub fn update_combat(w: &mut World) {
    // 0. Advance ground-anchor deployment and retraction timers (e.g. Artillery 5s anchor/detach)
    for (_, anchor) in w.anchors.iter_mut() {
        match anchor.phase {
            AnchorPhase::Anchoring { ticks_remaining, total_ticks } => {
                if ticks_remaining <= 1 {
                    anchor.phase = AnchorPhase::Anchored;
                } else {
                    anchor.phase = AnchorPhase::Anchoring {
                        ticks_remaining: ticks_remaining - 1,
                        total_ticks,
                    };
                }
            }
            AnchorPhase::Detaching { ticks_remaining, total_ticks } => {
                if ticks_remaining <= 1 {
                    anchor.phase = AnchorPhase::Mobile;
                } else {
                    anchor.phase = AnchorPhase::Detaching {
                        ticks_remaining: ticks_remaining - 1,
                        total_ticks,
                    };
                }
            }
            AnchorPhase::Mobile | AnchorPhase::Anchored => {}
        }
    }

    let armed: Vec<Entity> = w.weapons.iter().map(|(e, _)| e).collect();
    let resupply_interval = Weapon::resupply_interval_ticks();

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

        // 0b. Refill finite-ammo units when nearby a friendly completed Depot
        let needs_ammo = w.weapons.get(e).is_some_and(Weapon::needs_ammo);
        if needs_ammo && w.is_near_friendly_depot(owner, pos) {
            if let Some(wpn) = w.weapons.get_mut(e) {
                wpn.resupplying = true;
                wpn.resupply_ticks += 1;
                if wpn.resupply_ticks >= resupply_interval {
                    wpn.resupply_ticks = 0;
                    if let (Some(ammo), Some(max_ammo)) = (wpn.ammo.as_mut(), wpn.def.max_ammo) {
                        *ammo = (*ammo + 1).min(max_ammo);
                        if *ammo >= max_ammo {
                            wpn.resupplying = false;
                        }
                    }
                }
            }
        } else if let Some(wpn) = w.weapons.get_mut(e) {
            wpn.resupplying = false;
            wpn.resupply_ticks = 0;
        }

        // 1. Tick down reload cooldown and retaliatory auto-fire timer; clear previous tick's engaged flag
        let (weapon_def, cooldown_ready, retaliating, is_empty, auto_attack) = {
            let Some(wpn) = w.weapons.get_mut(e) else {
                continue;
            };
            if wpn.cooldown_ticks > 0 {
                wpn.cooldown_ticks -= 1;
            }
            let was_retaliating = wpn.retaliate_ticks > 0;
            if wpn.retaliate_ticks > 0 {
                wpn.retaliate_ticks -= 1;
            }
            wpn.engaged = false;
            (wpn.def, wpn.cooldown_ticks == 0, was_retaliating, wpn.is_empty(), wpn.auto_attack)
        };

        // Empty finite-ammo units drop active attack orders so they don't chase enemies unarmed
        if is_empty {
            if w.attack_targets.remove(e).is_some() {
                w.move_targets.remove(e);
                w.paths.remove(e);
            }
            continue;
        }

        // Units inside the Armistice Zone cannot shoot and drop any active attack orders
        if w.is_in_armistice_zone(pos) {
            if w.attack_targets.remove(e).is_some() {
                w.move_targets.remove(e);
                w.paths.remove(e);
            }
            continue;
        }

        let can_fire = w.can_fire(e);
        let can_move = w.can_move(e);
        let ready = cooldown_ready && can_fire;

        // 2. Resolve explicit AttackTarget (if any) or fall back to auto-attack / retaliatory fire
        let order = w.attack_targets.get(e).copied();
        match order {
            Some(AttackTarget::Unit(target)) => {
                if target == e
                    || !is_valid_target(w, target)
                    || w.is_entity_in_armistice_zone(target)
                {
                    w.attack_targets.remove(e);
                    w.move_targets.remove(e);
                    w.paths.remove(e);
                    if can_fire && (retaliating || auto_attack) {
                        try_idle_engage(w, e, pos, owner, weapon_def, ready);
                    }
                    continue;
                }
                let tpos = *w.positions.get(target).unwrap();
                let d = dist(pos, tpos);
                let stop_range = if w.move_targets.get(e).is_some() {
                    (weapon_def.range - APPROACH_STOP_MARGIN).max(0.5)
                } else {
                    weapon_def.range
                };
                if d <= stop_range && has_fire_los(&w.map, pos, tpos, weapon_def.indirect_fire) {
                    w.move_targets.remove(e);
                    w.paths.remove(e);
                    if can_fire {
                        let aim_y = entity_aim_height(w, target);
                        aim_and_fire(w, e, pos, owner, tpos, aim_y, weapon_def, ready);
                    }
                } else if can_move {
                    chase_position(w, e, tpos);
                }
            }
            Some(AttackTarget::Ground(gpos)) => {
                if w.is_in_armistice_zone(gpos) {
                    w.attack_targets.remove(e);
                    w.move_targets.remove(e);
                    w.paths.remove(e);
                    continue;
                }
                let d = dist(pos, gpos);
                let stop_range = if w.move_targets.get(e).is_some() {
                    (weapon_def.range - APPROACH_STOP_MARGIN).max(0.5)
                } else {
                    weapon_def.range
                };
                if d <= stop_range && has_fire_los(&w.map, pos, gpos, weapon_def.indirect_fire) {
                    w.move_targets.remove(e);
                    w.paths.remove(e);
                    if can_fire {
                        aim_and_fire(w, e, pos, owner, gpos, 0.0, weapon_def, ready);
                    }
                } else if can_move {
                    chase_position(w, e, gpos);
                }
            }
            None => {
                let auto_engage = retaliating || auto_attack;
                if !can_fire || !auto_engage {
                    continue;
                }
                if !w.is_unit_moving(e) {
                    try_idle_engage(w, e, pos, owner, weapon_def, ready);
                } else if ready {
                    // Moving on an explicit Move order with auto-attack or while under fire: take opportunistic shots if aimed
                    let facing_arc = w.facings.get(e).copied().map(|f| (f, MOVE_FIRE_ARC));
                    if let Some((enemy, tpos)) = find_nearest_enemy(
                        w,
                        pos,
                        owner,
                        weapon_def.range,
                        weapon_def.indirect_fire,
                        facing_arc,
                    ) {
                        let aim_y = entity_aim_height(w, enemy);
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
    if let Some((enemy, tpos)) =
        find_nearest_enemy(w, pos, owner, weapon_def.range, weapon_def.indirect_fire, None)
    {
        let aim_y = entity_aim_height(w, enemy);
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

/// Deterministic 64-bit mixing hash (SplitMix64) for reproducible weapon scatter.
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Computes a deterministic 2D scatter offset inside a disk of radius `spread` so a 12-rocket
/// salvo sprays evenly across the target area instead of hitting one exact spot.
fn scatter_offset(shooter: Entity, shot_index: u32, spread: f32) -> (f32, f32) {
    const GOLDEN_ANGLE: f32 = 2.399_963_2; // radians (~137.5°)
    let seed = ((shooter.index as u64) << 32)
        ^ ((shooter.generation as u64) << 16)
        ^ (shot_index as u64);
    let h1 = splitmix64(seed);
    let h2 = splitmix64(seed ^ 0xA076_1D64_78BD_642F);
    let unit_seed = splitmix64(((shooter.index as u64) << 32) | (shooter.generation as u64));

    let u_r = ((h1 >> 40) as f32) / ((1u32 << 24) as f32); // [0, 1)
    let u_jitter = ((h2 >> 40) as f32) / ((1u32 << 24) as f32) - 0.5; // [-0.5, 0.5)
    let base_phase = (((unit_seed >> 40) as f32) / ((1u32 << 24) as f32)) * std::f32::consts::TAU;

    let angle = base_phase + (shot_index as f32) * GOLDEN_ANGLE + u_jitter * 0.7;
    // Biased slightly outward from dead-center so salvos visibly spray the area
    let radius = spread * (0.22 + 0.78 * u_r.sqrt());
    (angle.cos() * radius, angle.sin() * radius)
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
    let shot_index = w.weapons.get(shooter).map_or(0, |wpn| wpn.shots_fired);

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
    // Cycle across the 4x3 launcher rack tubes for multi-rocket barrages
    let (lat_off, vert_off) = if weapon_def.projectile == ProjectileKind::Rocket {
        let tube = (shot_index % 12) as i32;
        let col = (tube % 4) as f32 - 1.5; // -1.5, -0.5, +0.5, +1.5
        let row = (tube / 4) as f32 - 1.0; // -1.0, 0.0, +1.0
        (col * 0.13, row * 0.08)
    } else {
        (0.0, 0.0)
    };
    // Right vector perpendicular to (fx, fz) in right-handed XZ (matches local +X)
    let (rx, rz) = (fz, -fx);
    let mx = pos.x + fx * forward + rx * lat_off;
    let mz = pos.z + fz * forward + rz * lat_off;
    let muzzle_ground = if w.buildings.get(shooter).is_some() {
        w.map.height_at(pos.x, pos.z)
    } else {
        w.map.height_at(mx, mz)
    };
    let muzzle = Vec3::new(mx, muzzle_ground + weapon_def.muzzle_height + vert_off, mz);

    let aim_point = if weapon_def.spread > 0.0 {
        let (ox, oz) = scatter_offset(shooter, shot_index, weapon_def.spread);
        let scattered = w.map.clamp(Position { x: tpos.x + ox, z: tpos.z + oz }, 0.1);
        let target_ground = w.map.height_at(scattered.x, scattered.z);
        Vec3::new(scattered.x, target_ground, scattered.z)
    } else {
        let target_ground = w.map.height_at(tpos.x, tpos.z);
        Vec3::new(tpos.x, target_ground + aim_y, tpos.z)
    };

    let proj = Projectile::launch(owner, Some(shooter), weapon_def, muzzle, aim_point);
    w.projectiles.push(proj);

    let depleted = if let Some(wpn) = w.weapons.get_mut(shooter) {
        wpn.cooldown_ticks = wpn.reload_ticks();
        wpn.shots_fired = wpn.shots_fired.wrapping_add(1);
        wpn.aim_yaw = Some(fx.atan2(fz));
        wpn.resupply_ticks = 0;
        wpn.resupplying = false;
        if let Some(ammo) = wpn.ammo.as_mut() {
            *ammo = ammo.saturating_sub(1);
        }
        wpn.is_empty()
    } else {
        false
    };

    if depleted {
        w.attack_targets.remove(shooter);
    }
}

/// Advances all in-flight projectiles, checks direct hits / rock / ground impacts,
/// applies splash damage with linear falloff to all units (including friendlies),
/// and ages impact effects.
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

        // 1. Direct collision with any unit along the segment start -> p.pos (friendly fire allowed)
        if let Some(t) = find_unit_hit_t(w, p.shooter, start, p.pos, p.hit_radius) {
            impact_t = Some(t);
        }

        // 2. Rock obstacle collision along the segment
        if let Some(t) = find_rock_hit_t(&w.map, start, p.pos) {
            impact_t = Some(impact_t.map_or(t, |cur| cur.min(t)));
        }

        // 3. Terrain surface impact (y <= map.height_at(x, z))
        let ground_end = w.map.height_at(p.pos.x, p.pos.z);
        if p.pos.y <= ground_end {
            let ground_start = w.map.height_at(start.x, start.z);
            let d_start = start.y - ground_start;
            let d_end = p.pos.y - ground_end;
            let t = if d_start > 0.0 && (d_start - d_end) > 1e-6 {
                (d_start / (d_start - d_end)).clamp(0.0, 1.0)
            } else {
                1.0
            };
            impact_t = Some(impact_t.map_or(t, |cur| cur.min(t)));
        }

        if let Some(t) = impact_t {
            let mut hit_pos = start.lerp(p.pos, t);
            let ground_hit = w.map.height_at(hit_pos.x, hit_pos.z);
            hit_pos.y = hit_pos.y.max(ground_hit);
            if !w.is_in_armistice_zone(Position { x: hit_pos.x, z: hit_pos.z }) {
                apply_splash_damage(w, hit_pos, p.damage, p.splash_radius, p.hit_radius);
                w.impacts.push(ImpactEffect::new(p.kind, hit_pos, p.splash_radius));
            }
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

fn find_unit_hit_t(
    w: &World,
    shooter: Option<Entity>,
    start: Vec3,
    end: Vec3,
    hit_radius: f32,
) -> Option<f32> {
    let seg_x = end.x - start.x;
    let seg_z = end.z - start.z;
    let seg_len_sq = seg_x * seg_x + seg_z * seg_z;
    let mut best_t: Option<f32> = None;

    for (e, &epos) in w.positions.iter() {
        if Some(e) == shooter || !is_valid_target(w, e) || w.is_in_armistice_zone(epos) {
            continue;
        }
        let radius = w.radii.get(e).map_or(MAX_UNIT_RADIUS, |r| r.0) + hit_radius;
        let height = entity_hit_height(w, e) + hit_radius;
        let ground_y = w.map.height_at(epos.x, epos.z);

        let t = if seg_len_sq > 1e-8 {
            (((epos.x - start.x) * seg_x + (epos.z - start.z) * seg_z) / seg_len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let px = start.x + seg_x * t;
        let py = start.y + (end.y - start.y) * t;
        let pz = start.z + seg_z * t;

        if py < ground_y - hit_radius || py > ground_y + height {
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
        let p = Position { x: start.x + dx * t, z: start.z + dz * t };
        let ground_y = map.height_at(p.x, p.z);
        if y >= ground_y + ROCK_BLOCK_HEIGHT {
            continue;
        }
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
    impact: Vec3,
    peak_damage: i32,
    splash_radius: f32,
    hit_radius: f32,
) {
    let mut hits: Vec<(Entity, i32)> = Vec::new();

    for (e, &epos) in w.positions.iter() {
        if !is_valid_target(w, e) || w.is_in_armistice_zone(epos) {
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
        w.apply_damage(e, dmg);
    }
}

fn is_valid_target(w: &World, target: Entity) -> bool {
    w.entities.is_alive(target)
        && w.positions.get(target).is_some()
        && w.healths.get(target).is_some_and(|h| h.current > 0)
}

fn is_valid_enemy(w: &World, target: Entity, shooter_owner: u8) -> bool {
    is_valid_target(w, target)
        && w.owners.get(target).is_some_and(|o| o.0 != shooter_owner)
}

fn find_nearest_enemy(
    w: &World,
    from: Position,
    shooter_owner: u8,
    range: f32,
    indirect_fire: bool,
    facing_constraint: Option<(Facing, f32)>,
) -> Option<(Entity, Position)> {
    let range_sq = range * range;
    let mut best: Option<(Entity, Position, f32)> = None;

    for (e, &epos) in w.positions.iter() {
        if !is_valid_enemy(w, e, shooter_owner)
            || !w.is_unit_visible_to(shooter_owner, e)
            || w.is_in_armistice_zone(epos)
        {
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
        if !has_fire_los(&w.map, from, epos, indirect_fire) {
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

fn entity_aim_height(w: &World, e: Entity) -> f32 {
    if let Some(&kind) = w.kinds.get(e) {
        target_aim_height(kind)
    } else if let Some(b) = w.buildings.get(e) {
        building_hit_height(b.kind) * 0.45
    } else {
        0.35
    }
}

fn entity_hit_height(w: &World, e: Entity) -> f32 {
    if let Some(&kind) = w.kinds.get(e) {
        unit_hit_height(kind)
    } else if let Some(b) = w.buildings.get(e) {
        building_hit_height(b.kind)
    } else {
        0.8
    }
}

fn building_hit_height(kind: BuildingKind) -> f32 {
    match kind {
        BuildingKind::ObservationTower => 2.8,
        BuildingKind::Barracks => 1.5,
        BuildingKind::Factory => 2.2,
        BuildingKind::Turret => 0.85,
        BuildingKind::Wall => 1.05,
        BuildingKind::Depot => 1.15,
        BuildingKind::Radar => 1.9,
    }
}

fn target_aim_height(kind: UnitKind) -> f32 {
    match kind {
        UnitKind::Scout => 0.30,
        UnitKind::RocketLauncher => 0.38,
        UnitKind::Soldier => 0.28,
        UnitKind::LightTank => 0.28,
        UnitKind::Artillery => 0.42,
        UnitKind::MediumTank => 0.36,
        UnitKind::HeavyTank => 0.48,
    }
}

fn unit_hit_height(kind: UnitKind) -> f32 {
    match kind {
        UnitKind::Scout => 0.60,
        UnitKind::RocketLauncher => 0.85,
        UnitKind::Soldier => 0.56,
        UnitKind::LightTank => 0.55,
        UnitKind::Artillery => 0.95,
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
        sim.world.export_zones.clear();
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

            // Tick 1: with explicit Attack command, tank should fire immediately
            sim.push_command(Command::AttackUnit { units: vec![tank], target: dummy });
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
    fn heavy_tank_splash_damages_all_nearby_units_regardless_of_party() {
        let mut sim = empty_sim();
        let heavy = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -11.5, z: -8.5 }, 0);
        // Primary enemy 6 units East, secondary enemy & friendly tank within 2.1 splash
        let primary = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -5.5, z: -8.5 }, 1);
        let nearby_enemy = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -5.5, z: -7.3 }, 1);
        let far_enemy = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -5.5, z: -4.5 }, 1);
        let nearby_ally = sim.world.spawn_unit(UnitKind::MediumTank, Position { x: -5.5, z: -9.7 }, 0);
        let far_ally = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -5.5, z: -12.5 }, 0);
        // Disarm the other nearby units so only our player HeavyTank shoots
        sim.world.weapons.remove(primary);
        sim.world.weapons.remove(nearby_enemy);
        sim.world.weapons.remove(nearby_ally);

        let primary_hp0 = sim.world.healths.get(primary).unwrap().current;
        let nearby_hp0 = sim.world.healths.get(nearby_enemy).unwrap().current;
        let far_hp0 = sim.world.healths.get(far_enemy).unwrap().current;
        let ally_hp0 = sim.world.healths.get(nearby_ally).unwrap().current;
        let far_ally_hp0 = sim.world.healths.get(far_ally).unwrap().current;

        sim.push_command(Command::AttackUnit { units: vec![heavy], target: primary });
        // Run enough ticks for 1 shell to fly ~6 units at 6.5 u/s (~19 ticks) and impact
        for _ in 0..35 {
            sim.tick();
        }

        let primary_hp = sim.world.healths.get(primary).unwrap().current;
        let nearby_hp = sim.world.healths.get(nearby_enemy).unwrap().current;
        let far_hp = sim.world.healths.get(far_enemy).unwrap().current;
        let ally_hp = sim.world.healths.get(nearby_ally).unwrap().current;
        let far_ally_hp = sim.world.healths.get(far_ally).unwrap().current;

        assert_eq!(primary_hp0 - primary_hp, 120, "direct HeavyTank hit should deal full 120 dmg");
        assert!(
            nearby_hp < nearby_hp0 && (nearby_hp0 - nearby_hp) < 120,
            "nearby enemy should take partial splash damage (lost {})",
            nearby_hp0 - nearby_hp
        );
        assert!(
            ally_hp < ally_hp0 && (ally_hp0 - ally_hp) < 120,
            "nearby friendly unit should also take partial splash damage (lost {})",
            ally_hp0 - ally_hp
        );
        assert_eq!(far_hp, far_hp0, "enemy outside splash radius should take no damage");
        assert_eq!(far_ally_hp, far_ally_hp0, "friendly unit outside splash radius should take no damage");
    }

    #[test]
    fn projectile_direct_hits_friendly_unit_in_line_of_fire() {
        let mut sim = empty_sim();
        let shooter = sim.world.spawn_unit(UnitKind::LightTank, Position { x: -12.5, z: -8.5 }, 0);
        // Friendly HeavyTank standing directly between shooter and enemy
        let blocker = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -9.5, z: -8.5 }, 0);
        let enemy = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -6.5, z: -8.5 }, 1);
        sim.world.weapons.remove(blocker);
        sim.world.weapons.remove(enemy);

        let blocker_hp0 = sim.world.healths.get(blocker).unwrap().current;
        let enemy_hp0 = sim.world.healths.get(enemy).unwrap().current;

        sim.push_command(Command::AttackUnit { units: vec![shooter], target: enemy });
        for _ in 0..25 {
            sim.tick();
        }

        let blocker_hp = sim.world.healths.get(blocker).unwrap().current;
        let enemy_hp = sim.world.healths.get(enemy).unwrap().current;
        assert_eq!(
            blocker_hp0 - blocker_hp,
            UnitKind::LightTank.def().weapon.unwrap().damage,
            "shell should directly hit friendly blocker in the line of fire"
        );
        assert_eq!(enemy_hp, enemy_hp0, "enemy behind friendly blocker should be shielded by the impact");
    }

    #[test]
    fn explicit_attack_unit_and_attack_ground_allow_friendly_and_self_damage() {
        let mut sim = empty_sim();
        let shooter = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -11.5, z: -8.5 }, 0);
        let ally = sim.world.spawn_unit(UnitKind::Scout, Position { x: -6.5, z: -8.5 }, 0);

        // 1. Explicit AttackUnit command on a friendly unit destroys it
        sim.push_command(Command::AttackUnit { units: vec![shooter], target: ally });
        for _ in 0..40 {
            sim.tick();
        }
        assert!(!sim.world.entities.is_alive(ally), "AttackUnit should be allowed against friendly units");
        assert!(sim.world.attack_targets.get(shooter).is_none());

        // 2. AttackGround right in front of shooter damages both a nearby ally and the shooter itself
        let shooter2 = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -11.5, z: -4.5 }, 0);
        let close_ally = sim.world.spawn_unit(UnitKind::MediumTank, Position { x: -10.0, z: -3.5 }, 0);
        sim.world.weapons.remove(close_ally);
        let shooter2_hp0 = sim.world.healths.get(shooter2).unwrap().current;
        let close_ally_hp0 = sim.world.healths.get(close_ally).unwrap().current;

        sim.push_command(Command::AttackGround {
            units: vec![shooter2],
            target: Position { x: -10.5, z: -4.5 },
        });
        for _ in 0..15 {
            sim.tick();
        }

        assert!(
            sim.world.healths.get(close_ally).unwrap().current < close_ally_hp0,
            "AttackGround splash should damage friendly units"
        );
        assert!(
            sim.world.healths.get(shooter2).unwrap().current < shooter2_hp0,
            "point-blank splash should also damage the shooter itself"
        );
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

    #[test]
    fn artillery_requires_5s_anchor_fires_over_ridge_and_detaches_to_move() {
        let mut sim = empty_sim();
        // Artillery west of the rock ridge; enemy east of the rock ridge (14 units away, within 20.0 range!)
        let start = Position { x: -8.5, z: -8.5 };
        let enemy_pos = Position { x: 5.5, z: -8.5 };
        let art = sim.world.spawn_unit(UnitKind::Artillery, start, 0);
        let enemy = sim.world.spawn_unit(UnitKind::Soldier, enemy_pos, 1);

        // 1. Mobile artillery cannot fire even with an enemy in range
        for _ in 0..20 {
            sim.tick();
        }
        assert!(sim.world.projectiles.is_empty(), "unanchored artillery must not fire");
        assert_eq!(sim.world.anchors.get(art).unwrap().phase, AnchorPhase::Mobile);

        // 2. Anchor takes exactly 5.0s (100 ticks at 20 Hz); cannot move or fire during anchoring
        sim.push_command(Command::Anchor { units: vec![art] });
        sim.push_command(Command::Move {
            units: vec![art],
            target: Position { x: -12.5, z: -8.5 },
            append: false,
        });
        for tick in 1..100 {
            sim.tick();
            assert!(
                sim.world.projectiles.is_empty(),
                "artillery fired early on anchoring tick {tick} before 5.0s"
            );
            assert!(
                dist(*sim.world.positions.get(art).unwrap(), start) < 1e-4,
                "artillery must not move while anchoring"
            );
        }

        // 3. On tick 100 (exactly 5.0s), anchoring completes; holds fire until commanded, then fires an ArtilleryShell!
        sim.tick();
        assert_eq!(sim.world.anchors.get(art).unwrap().phase, AnchorPhase::Anchored);
        assert!(sim.world.projectiles.is_empty(), "anchored artillery should hold fire until commanded");

        sim.push_command(Command::AttackUnit { units: vec![art], target: enemy });
        sim.tick();
        assert_eq!(sim.world.projectiles.len(), 1, "anchored artillery should fire over ridge on Attack command");
        assert_eq!(sim.world.projectiles[0].kind, ProjectileKind::ArtilleryShell);

        // Cannot move while anchored
        sim.push_command(Command::Move {
            units: vec![art],
            target: Position { x: -12.5, z: -8.5 },
            append: false,
        });
        for _ in 0..60 {
            sim.tick();
        }
        assert!(
            dist(*sim.world.positions.get(art).unwrap(), start) < 1e-4,
            "anchored artillery must ignore Move commands"
        );
        assert!(
            !sim.world.entities.is_alive(enemy),
            "high-arc artillery shell should clear the rock ridge and destroy the enemy"
        );

        // 4. Detach takes the same 5.0s (100 ticks at 20 Hz) reversing deploy_progress from 1.0 -> 0.0;
        //    cannot move or fire while detaching
        let enemy2 = sim.world.spawn_unit(UnitKind::Soldier, enemy_pos, 1);
        sim.push_command(Command::Detach { units: vec![art] });
        sim.push_command(Command::Move {
            units: vec![art],
            target: Position { x: -11.5, z: -8.5 },
            append: false,
        });
        let mut prev_progress = 1.0_f32;
        for tick in 1..100 {
            sim.tick();
            let anchor = sim.world.anchors.get(art).unwrap();
            let progress = anchor.deploy_progress();
            assert!(
                matches!(anchor.phase, AnchorPhase::Detaching { .. }),
                "artillery finished detaching early on tick {tick}"
            );
            assert!(
                progress < prev_progress && progress > 0.0,
                "detach progress should decrease smoothly on tick {tick}: prev={prev_progress}, now={progress}"
            );
            prev_progress = progress;
            assert!(
                sim.world.projectiles.is_empty(),
                "artillery must not fire while detaching on tick {tick}"
            );
            assert!(
                dist(*sim.world.positions.get(art).unwrap(), start) < 1e-4,
                "artillery must not move while detaching on tick {tick}"
            );
        }

        // On tick 100 (exactly 5.0s), detach finishes and mobility is restored
        sim.tick();
        assert_eq!(sim.world.anchors.get(art).unwrap().phase, AnchorPhase::Mobile);
        assert_eq!(sim.world.anchors.get(art).unwrap().deploy_progress(), 0.0);
        assert!(sim.world.entities.is_alive(enemy2), "detaching/mobile artillery must not shoot enemy2");

        sim.push_command(Command::Move {
            units: vec![art],
            target: Position { x: -11.5, z: -8.5 },
            append: false,
        });
        for _ in 0..100 {
            sim.tick();
        }
        let moved_pos = *sim.world.positions.get(art).unwrap();
        assert!(
            dist(moved_pos, Position { x: -11.5, z: -8.5 }) < 0.05,
            "detached artillery should be able to move again"
        );
    }

    #[test]
    fn artillery_reverses_mid_anchor_and_mid_detach_seamlessly() {
        let mut sim = empty_sim();
        let art = sim.world.spawn_unit(UnitKind::Artillery, Position { x: -8.5, z: -8.5 }, 0);

        // Anchor for 40 ticks (progress = 0.40), then Detach: should keep progress 0.40 and finish in 40 ticks
        sim.push_command(Command::Anchor { units: vec![art] });
        for _ in 0..40 {
            sim.tick();
        }
        let mid_progress = sim.world.anchors.get(art).unwrap().deploy_progress();
        assert!((mid_progress - 0.40).abs() < 1e-5);

        sim.push_command(Command::Detach { units: vec![art] });
        sim.tick(); // 1 tick into retracting -> 39 ticks left
        let after_one = sim.world.anchors.get(art).unwrap();
        assert_eq!(
            after_one.phase,
            AnchorPhase::Detaching { ticks_remaining: 39, total_ticks: 100 }
        );
        assert!((after_one.deploy_progress() - 0.39).abs() < 1e-5);

        for _ in 0..38 {
            sim.tick();
        }
        assert!(matches!(sim.world.anchors.get(art).unwrap().phase, AnchorPhase::Detaching { .. }));
        sim.tick();
        assert_eq!(sim.world.anchors.get(art).unwrap().phase, AnchorPhase::Mobile);

        // Fully anchor (100 ticks), then Detach for 30 ticks (progress = 0.70), then re-Anchor:
        // should reverse seamlessly from 0.70 and complete in 30 ticks
        sim.push_command(Command::Anchor { units: vec![art] });
        for _ in 0..100 {
            sim.tick();
        }
        assert_eq!(sim.world.anchors.get(art).unwrap().phase, AnchorPhase::Anchored);

        sim.push_command(Command::Detach { units: vec![art] });
        for _ in 0..30 {
            sim.tick();
        }
        assert!((sim.world.anchors.get(art).unwrap().deploy_progress() - 0.70).abs() < 1e-5);

        sim.push_command(Command::Anchor { units: vec![art] });
        for _ in 0..29 {
            sim.tick();
            assert!(matches!(sim.world.anchors.get(art).unwrap().phase, AnchorPhase::Anchoring { .. }));
        }
        sim.tick();
        assert_eq!(sim.world.anchors.get(art).unwrap().phase, AnchorPhase::Anchored);
    }

    #[test]
    fn units_auto_attack_by_default_except_scout_and_artillery_and_can_toggle_hold_fire() {
        // 1. Default auto_attack flags match spec: enabled for all armed units except Artillery;
        //    unmounted Scouts spawn unarmed until a Soldier mounts them.
        for kind in UnitKind::ALL {
            let mut sim = empty_sim();
            let u = sim.world.spawn_unit(kind, Position { x: -10.5, z: -8.5 }, 0);
            if kind == UnitKind::Scout {
                assert!(sim.world.weapons.get(u).is_none(), "unmounted Scout should spawn unarmed");
            } else {
                let expected = kind != UnitKind::Artillery;
                assert_eq!(
                    sim.world.weapons.get(u).unwrap().auto_attack,
                    expected,
                    "{kind:?} default auto_attack should be {expected}"
                );
            }
        }

        // 2. Combat unit (MediumTank) automatically shoots approaching visible enemy by default
        let mut sim = empty_sim();
        let player_tank = sim.world.spawn_unit(UnitKind::MediumTank, Position { x: -10.5, z: -8.5 }, 0);
        let enemy_tank = sim.world.spawn_unit(UnitKind::MediumTank, Position { x: -4.5, z: -8.5 }, 1);
        sim.world.weapons.remove(enemy_tank);
        let e_hp0 = sim.world.healths.get(enemy_tank).unwrap().current;

        for _ in 0..30 {
            sim.tick();
        }
        assert!(
            sim.world.healths.get(enemy_tank).unwrap().current < e_hp0,
            "MediumTank should auto-fire at visible enemies in range by default"
        );
        assert!(sim.world.entities.is_alive(player_tank));

        // 3. Disabling auto-attack makes units hold fire until damaged (retaliation) or re-enabled
        let mut sim2 = empty_sim();
        let p_tank = sim2.world.spawn_unit(UnitKind::MediumTank, Position { x: -10.5, z: -8.5 }, 0);
        let e_tank = sim2.world.spawn_unit(UnitKind::MediumTank, Position { x: -4.5, z: -8.5 }, 1);
        sim2.push_command(Command::SetAutoAttack { units: vec![p_tank, e_tank], enabled: false });
        for _ in 0..40 {
            sim2.tick();
            assert!(
                sim2.world.projectiles.is_empty(),
                "units with auto-attack disabled must hold fire until commanded or damaged"
            );
        }

        // Player attacks enemy tank -> once hit, enemy tank retaliates even with auto-attack disabled
        sim2.push_command(Command::AttackUnit { units: vec![p_tank], target: e_tank });
        let mut enemy_returned_fire = false;
        for _ in 0..45 {
            sim2.tick();
            if sim2.world.projectiles.iter().any(|p| p.owner == 1) {
                enemy_returned_fire = true;
                break;
            }
        }
        assert!(
            enemy_returned_fire,
            "enemy tank should enter retaliatory auto-fire after taking damage from player shell"
        );
        assert!(
            sim2.world.weapons.get(e_tank).unwrap().retaliate_ticks > 0,
            "taking damage should activate retaliate_ticks"
        );

        // 4. Unmounted Scout and anchored Artillery hold fire by default; mounting a Soldier arms
        //    the Scout and enabling auto-attack makes Artillery fire on sight.
        let mut sim3 = empty_sim();
        let scout = sim3.world.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0);
        let art = sim3.world.spawn_unit(UnitKind::Artillery, Position { x: -18.5, z: -8.5 }, 0);
        sim3.world.anchors.get_mut(art).unwrap().phase = AnchorPhase::Anchored;
        let dummy = sim3.world.spawn_unit(UnitKind::HeavyTank, Position { x: -7.5, z: -8.5 }, 1);
        sim3.world.weapons.remove(dummy);

        for _ in 0..25 {
            sim3.tick();
            assert!(
                sim3.world.projectiles.is_empty(),
                "unmounted Scout and Artillery must not fire by default"
            );
        }

        let gunner = sim3.world.spawn_unit(UnitKind::Soldier, Position { x: -10.5, z: -8.5 }, 0);
        assert!(sim3.world.mount_soldier_into_scout(gunner, scout));
        sim3.push_command(Command::SetAutoAttack { units: vec![scout, art], enabled: true });
        for _ in 0..30 {
            sim3.tick();
        }
        assert!(
            sim3.world.healths.get(dummy).unwrap().current < UnitKind::HeavyTank.def().max_hp,
            "mounted Scout and auto-attacking Artillery should fire on sight"
        );
    }

    #[test]
    fn any_damage_triggers_retaliatory_auto_fire_and_expires_after_quiet_period() {
        let mut sim = empty_sim();
        let tank = sim.world.spawn_unit(UnitKind::LightTank, Position { x: -10.5, z: -8.5 }, 0);
        let enemy = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -5.5, z: -8.5 }, 1);
        sim.world.weapons.remove(enemy);
        sim.world.healths.get_mut(enemy).unwrap().current = 10_000;
        sim.world.healths.get_mut(enemy).unwrap().max = 10_000;

        // 1. Disable auto-attack so tank holds fire unless damaged
        sim.push_command(Command::SetAutoAttack { units: vec![tank], enabled: false });
        for _ in 0..20 {
            sim.tick();
        }
        assert!(sim.world.projectiles.is_empty(), "tank with auto-attack disabled must hold fire before taking damage");

        // 2. Taking damage in any form (here DebugDamage) triggers auto-fire for RETALIATE_DURATION_SECS (10s = 200 ticks)
        let retaliate_ticks = crate::sim::components::Weapon::retaliation_ticks();
        sim.push_command(Command::DebugDamage { units: vec![tank], amount: 1 });
        let mut shots_during_window = 0usize;
        for _ in 0..retaliate_ticks {
            sim.world.projectiles.clear();
            sim.tick();
            shots_during_window += sim.world.projectiles.len();
        }
        // LightTank has 4s (80 tick) reload -> fires on ticks 1, 81, 161 = 3 shots during the 200-tick window
        assert_eq!(shots_during_window, 3, "tank should auto-fire throughout the retaliation window");
        assert_eq!(
            sim.world.weapons.get(tank).unwrap().retaliate_ticks,
            0,
            "retaliation timer should expire after quiet period"
        );

        // 3. After the quiet period expires (even once reload finishes), tank returns to hold-fire
        for _ in 0..100 {
            sim.world.projectiles.clear();
            sim.tick();
            assert!(
                sim.world.projectiles.is_empty(),
                "tank must stop auto-firing after retaliation window expires"
            );
        }

        // 4. Taking damage again refreshes retaliation timer
        sim.push_command(Command::DebugDamage { units: vec![tank], amount: 1 });
        sim.tick();
        assert_eq!(sim.world.projectiles.len(), 1, "new damage should re-trigger auto-fire");
        let after_first = sim.world.weapons.get(tank).unwrap().retaliate_ticks;
        for _ in 0..50 {
            sim.tick();
        }
        assert!(sim.world.weapons.get(tank).unwrap().retaliate_ticks < after_first);
        sim.push_command(Command::DebugDamage { units: vec![tank], amount: 1 });
        sim.tick();
        assert_eq!(
            sim.world.weapons.get(tank).unwrap().retaliate_ticks,
            retaliate_ticks - 1,
            "subsequent damage should refresh retaliation duration back to full"
        );
    }

    #[test]
    fn unit_holds_fire_after_killing_ordered_target_when_auto_attack_disabled() {
        let mut sim = empty_sim();
        let tank = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -10.5, z: -8.5 }, 0);
        let target1 = sim.world.spawn_unit(UnitKind::Scout, Position { x: -5.5, z: -8.5 }, 1);
        let bystander = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -5.5, z: -4.5 }, 1);
        sim.world.weapons.remove(bystander);

        sim.push_command(Command::SetAutoAttack { units: vec![tank], enabled: false });
        sim.push_command(Command::AttackUnit { units: vec![tank], target: target1 });
        // Run enough ticks for HeavyTank to kill target1 and finish its 6s (120-tick) reload + extra margin
        for _ in 0..200 {
            sim.tick();
        }

        assert!(!sim.world.entities.is_alive(target1), "ordered target should be destroyed");
        assert!(
            sim.world.entities.is_alive(bystander)
                && sim.world.healths.get(bystander).unwrap().current
                    == sim.world.healths.get(bystander).unwrap().max,
            "tank with auto-attack disabled must not auto-fire at other enemies after killing its ordered target"
        );
    }

    #[test]
    fn cancel_attack_stops_bombarding_and_approaching_attack_position() {
        let mut sim = empty_sim();
        // Tank 1: in range of ground target (fires repeatedly until cancelled)
        let bombardier = sim.world.spawn_unit(UnitKind::LightTank, Position { x: -10.5, z: -8.5 }, 0);
        // Tank 2: out of range of ground target (drives toward it until cancelled)
        let approacher = sim.world.spawn_unit(UnitKind::MediumTank, Position { x: -14.5, z: -12.5 }, 0);
        // Tank 3: on a regular Move order (must not be interrupted by CancelAttack)
        let mover = sim.world.spawn_unit(UnitKind::LightTank, Position { x: -14.5, z: -5.5 }, 0);
        let move_dest = Position { x: -11.5, z: -5.5 };

        sim.push_command(Command::AttackGround {
            units: vec![bombardier],
            target: Position { x: -6.5, z: -8.5 },
        });
        sim.push_command(Command::AttackGround {
            units: vec![approacher],
            target: Position { x: -2.5, z: -12.5 },
        });
        sim.push_command(Command::Move {
            units: vec![mover],
            target: move_dest,
            append: false,
        });

        // Let bombardier fire its first shot and approacher start moving
        for _ in 0..10 {
            sim.tick();
        }
        assert!(sim.world.attack_targets.get(bombardier).is_some());
        assert!(sim.world.attack_targets.get(approacher).is_some());
        assert!(sim.world.move_targets.get(approacher).is_some());

        // CancelAttack stops both attacking units and leaves the unrelated mover untouched
        sim.push_command(Command::CancelAttack { units: vec![bombardier, approacher, mover] });
        sim.tick();
        let pos_after_cancel = *sim.world.positions.get(approacher).unwrap();
        assert!(sim.world.attack_targets.get(bombardier).is_none());
        assert!(sim.world.attack_targets.get(approacher).is_none());
        assert!(sim.world.move_targets.get(approacher).is_none());
        assert!(sim.world.move_targets.get(mover).is_some());

        // Advance well past LightTank's 4s (80-tick) reload: no new shots, approacher stays put, mover arrives
        sim.world.projectiles.clear();
        for _ in 0..120 {
            sim.tick();
            assert!(
                sim.world.projectiles.is_empty(),
                "cancelled unit must stop firing at the attack position"
            );
        }
        assert!(
            dist(*sim.world.positions.get(approacher).unwrap(), pos_after_cancel) < 1e-4,
            "cancelled approaching unit must stop moving"
        );
        assert!(
            dist(*sim.world.positions.get(mover).unwrap(), move_dest) < 0.05,
            "CancelAttack must not disturb a unit on a normal Move order"
        );
    }

    #[test]
    fn rocket_launcher_fires_12_rockets_rapidly_sprays_target_area_and_becomes_empty() {
        let mut sim = empty_sim();
        let w = 40;
        let d = 40;
        sim.world.map = Map::from_tiles(w, d, vec![TerrainKind::Grass; (w * d) as usize]);
        sim.world.fog = crate::sim::fog::FogOfWar::new(&sim.world.map);

        let start = Position { x: -8.5, z: 0.5 };
        let target = Position { x: 4.5, z: 0.5 }; // 13 units East (within 16.0 range, already facing East!)
        let mlrs = sim.world.spawn_unit(UnitKind::RocketLauncher, start, 0);
        let spread = UnitKind::RocketLauncher.def().weapon.unwrap().spread;

        assert_eq!(sim.world.weapons.get(mlrs).unwrap().ammo, Some(12));
        assert!(sim.world.can_fire(mlrs));

        sim.push_command(Command::AttackGround { units: vec![mlrs], target });

        let mut launch_ticks = Vec::new();
        let mut impact_positions = Vec::new();

        for tick in 1..=140 {
            sim.tick();
            // Detect newly spawned rockets (age_ticks == 0 before update_projectiles -> age_ticks == 1 after)
            let newly_launched = sim.world.projectiles.iter().filter(|p| p.age_ticks == 1).count();
            for _ in 0..newly_launched {
                launch_ticks.push(tick);
            }
            for imp in &sim.world.impacts {
                if imp.age == 0.0 {
                    impact_positions.push(Position { x: imp.pos.x, z: imp.pos.z });
                }
            }
        }

        // 1. Exactly 12 rockets launched in rapid succession (0.25s = 5 ticks apart)
        assert_eq!(launch_ticks.len(), 12, "RocketLauncher should fire exactly 12 rockets");
        for pair in launch_ticks.windows(2) {
            assert_eq!(pair[1] - pair[0], 5, "rockets should launch rapidly every 5 ticks (0.25s)");
        }
        assert_eq!(sim.world.weapons.get(mlrs).unwrap().ammo, Some(0));
        assert!(sim.world.weapons.get(mlrs).unwrap().is_empty());
        assert!(!sim.world.can_fire(mlrs));
        assert!(sim.world.attack_targets.get(mlrs).is_none(), "empty launcher should drop attack order");

        // 2. Impacts spray imprecisely across the target area within spread radius
        assert_eq!(impact_positions.len(), 12, "all 12 rockets should impact the ground");
        let mut dists_from_center = Vec::new();
        for p in &impact_positions {
            let d_center = dist(*p, target);
            assert!(
                d_center <= spread + 0.35,
                "rocket impact ({}, {}) landed outside spread radius {spread} (dist={d_center})",
                p.x,
                p.z
            );
            dists_from_center.push(d_center);
        }
        let mean_dist: f32 = dists_from_center.iter().sum::<f32>() / dists_from_center.len() as f32;
        assert!(
            mean_dist > 0.8,
            "rockets should be imprecise and spread around target area (mean_dist={mean_dist})"
        );
        // Check angular coverage: impacts should span both sides of X and Z around target
        assert!(impact_positions.iter().any(|p| p.x < target.x - 0.5));
        assert!(impact_positions.iter().any(|p| p.x > target.x + 0.5));
        assert!(impact_positions.iter().any(|p| p.z < target.z - 0.5));
        assert!(impact_positions.iter().any(|p| p.z > target.z + 0.5));

        // 3. Stays empty forever without a Depot even if re-ordered to attack or damaged
        let enemy = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -3.5, z: 0.5 }, 1);
        sim.push_command(Command::AttackUnit { units: vec![mlrs], target: enemy });
        sim.push_command(Command::AttackGround { units: vec![mlrs], target });
        sim.push_command(Command::DebugDamage { units: vec![mlrs], amount: 1 });
        for _ in 0..100 {
            sim.tick();
            assert!(
                sim.world.projectiles.is_empty(),
                "empty RocketLauncher must not fire or self-reload away from a Depot"
            );
        }
        assert_eq!(sim.world.weapons.get(mlrs).unwrap().ammo, Some(0));
    }

    #[test]
    fn rocket_launcher_refills_only_near_completed_friendly_depot() {
        use crate::sim::map::TileCoord;

        let mut sim = empty_sim();
        let w = 40;
        let d = 40;
        sim.world.map = Map::from_tiles(w, d, vec![TerrainKind::Grass; (w * d) as usize]);
        sim.world.fog = crate::sim::fog::FogOfWar::new(&sim.world.map);

        // Place friendly Depot (owner 0) at tile (18, 18) -> center at (-1.0, -1.0)
        let friendly_depot = sim
            .world
            .spawn_building(BuildingKind::Depot, TileCoord { x: 18, z: 18 }, 0)
            .expect("friendly depot spawns");
        let depot_pos = *sim.world.positions.get(friendly_depot).unwrap();

        // Place completed enemy Depot (owner 1) far away at tile (4, 4)
        let enemy_depot = sim
            .world
            .spawn_building(BuildingKind::Depot, TileCoord { x: 4, z: 4 }, 1)
            .expect("enemy depot spawns");
        sim.world.construction.remove(enemy_depot);
        let enemy_depot_pos = *sim.world.positions.get(enemy_depot).unwrap();

        // Spawn empty player RocketLauncher next to the COMPLETED ENEMY Depot: must NOT refill
        let mlrs = sim.world.spawn_unit(
            UnitKind::RocketLauncher,
            Position { x: enemy_depot_pos.x + 2.0, z: enemy_depot_pos.z },
            0,
        );
        sim.world.weapons.get_mut(mlrs).unwrap().ammo = Some(0);

        for _ in 0..40 {
            sim.tick();
        }
        assert_eq!(
            sim.world.weapons.get(mlrs).unwrap().ammo,
            Some(0),
            "enemy Depot must not refill player RocketLauncher"
        );
        assert!(!sim.world.weapons.get(mlrs).unwrap().resupplying);

        // Move next to the UNFINISHED friendly Depot: must NOT refill while under construction
        let near_friendly = Position { x: depot_pos.x + 2.5, z: depot_pos.z };
        sim.world.positions.insert(mlrs, near_friendly);
        sim.world.prev_positions.insert(mlrs, crate::sim::components::PrevPosition(near_friendly));
        for _ in 0..40 {
            sim.tick();
        }
        assert!(sim.world.construction.get(friendly_depot).is_some());
        assert_eq!(
            sim.world.weapons.get(mlrs).unwrap().ammo,
            Some(0),
            "unfinished Depot must not refill RocketLauncher"
        );

        // Complete the friendly Depot -> RocketLauncher begins refilling smoothly (1 rocket per 10 ticks)
        sim.world.construction.remove(friendly_depot);
        let interval = Weapon::resupply_interval_ticks();
        for _ in 0..(interval * 3) {
            sim.tick();
        }
        assert_eq!(
            sim.world.weapons.get(mlrs).unwrap().ammo,
            Some(3),
            "should refill 3 rockets after 3 resupply intervals near completed friendly Depot"
        );
        assert!(sim.world.weapons.get(mlrs).unwrap().resupplying);

        // Moving outside Depot resupply range pauses refilling and keeps partial ammo
        let far_pos = Position { x: depot_pos.x + 10.0, z: depot_pos.z };
        sim.world.positions.insert(mlrs, far_pos);
        sim.world.prev_positions.insert(mlrs, crate::sim::components::PrevPosition(far_pos));
        for _ in 0..(interval * 4) {
            sim.tick();
        }
        assert_eq!(sim.world.weapons.get(mlrs).unwrap().ammo, Some(3));
        assert!(!sim.world.weapons.get(mlrs).unwrap().resupplying);

        // Returning to the Depot finishes refilling back to 12/12 and stops resupplying
        sim.world.positions.insert(mlrs, near_friendly);
        sim.world.prev_positions.insert(mlrs, crate::sim::components::PrevPosition(near_friendly));
        for _ in 0..(interval * 9) {
            sim.tick();
        }
        assert_eq!(sim.world.weapons.get(mlrs).unwrap().ammo, Some(12));
        assert!(!sim.world.weapons.get(mlrs).unwrap().resupplying);
        assert!(sim.world.can_fire(mlrs));

        // Can fire a fresh rocket after refilling
        sim.push_command(Command::AttackGround {
            units: vec![mlrs],
            target: Position { x: near_friendly.x + 8.0, z: near_friendly.z },
        });
        sim.tick();
        assert_eq!(sim.world.projectiles.len(), 1);
        assert_eq!(sim.world.weapons.get(mlrs).unwrap().ammo, Some(11));
    }

    #[test]
    fn rocket_launcher_is_fragile_and_easily_destroyed_by_enemies() {
        let mut sim = empty_sim();
        let mlrs = sim.world.spawn_unit(UnitKind::RocketLauncher, Position { x: -6.5, z: -8.5 }, 0);
        let enemy_heavy = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -12.5, z: -8.5 }, 1);
        // Face enemy heavy east toward the rocket launcher
        sim.world.facings.insert(enemy_heavy, Facing::from_dir(1.0, 0.0));
        sim.world
            .prev_facings
            .insert(enemy_heavy, crate::sim::components::PrevFacing(Facing::from_dir(1.0, 0.0)));

        sim.push_command(Command::AttackUnit { units: vec![enemy_heavy], target: mlrs });
        for _ in 0..35 {
            sim.tick();
        }
        assert!(
            !sim.world.entities.is_alive(mlrs),
            "fragile RocketLauncher (80 HP) should be destroyed by a single Heavy Tank shell (120 dmg)"
        );
    }

    #[test]
    fn soldiers_and_scouts_chase_into_short_range_and_fire_machine_gun_bullets() {
        for kind in [UnitKind::Soldier, UnitKind::Scout] {
            let mut sim = empty_sim();
            let wpn = kind.def().weapon.expect("infantry machine gun");
            let start = Position { x: -13.5, z: -8.5 };
            // 7.5 units east: inside LightTank range (8.0), but outside Soldier/Scout short range
            let enemy_pos = Position { x: -6.0, z: -8.5 };
            let unit = sim.world.spawn_unit(kind, start, 0);
            if kind == UnitKind::Scout {
                let gunner = sim.world.spawn_unit(UnitKind::Soldier, start, 0);
                assert!(sim.world.mount_soldier_into_scout(gunner, unit));
            }
            let enemy = sim.world.spawn_unit(UnitKind::HeavyTank, enemy_pos, 1);
            sim.world.weapons.remove(enemy);
            let enemy_hp0 = sim.world.healths.get(enemy).unwrap().current;

            sim.push_command(Command::AttackUnit { units: vec![unit], target: enemy });

            // First tick: still out of short range, so must chase instead of firing
            sim.tick();
            assert!(
                sim.world.projectiles.is_empty(),
                "{kind:?} should not fire from 7.5 units away (range={})",
                wpn.range
            );
            assert!(
                sim.world.move_targets.get(unit).is_some(),
                "{kind:?} should chase out-of-range enemy"
            );

            // Advance until first shot is fired
            let mut first_proj_kind = None;
            let mut fire_dist = 0.0;
            for _ in 0..80 {
                sim.tick();
                if let Some(p) = sim.world.projectiles.first() {
                    first_proj_kind = Some(p.kind);
                    fire_dist = dist(*sim.world.positions.get(unit).unwrap(), enemy_pos);
                    break;
                }
            }
            assert_eq!(
                first_proj_kind,
                Some(ProjectileKind::MachineGunBullet),
                "{kind:?} should fire MachineGunBullet once within short range"
            );
            assert!(
                fire_dist <= wpn.range,
                "{kind:?} fired from {fire_dist}, outside its short range {}",
                wpn.range
            );
            assert!(
                sim.world.move_targets.get(unit).is_none(),
                "{kind:?} should stop advancing once within weapon range"
            );

            // Run a few more ticks so multiple low-damage bullets land
            for _ in 0..25 {
                sim.tick();
            }
            let dmg_dealt = enemy_hp0 - sim.world.healths.get(enemy).unwrap().current;
            assert!(
                dmg_dealt >= wpn.damage * 2 && dmg_dealt < 35,
                "{kind:?} should deal low cumulative machine gun damage over ~1.25s (dealt {dmg_dealt})"
            );
        }
    }

    #[test]
    fn soldiers_and_scouts_can_attack_ground_and_retaliate_when_damaged() {
        for kind in [UnitKind::Soldier, UnitKind::Scout] {
            let mut sim = empty_sim();
            let start = Position { x: -10.5, z: -8.5 };
            let enemy = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -7.5, z: -8.5 }, 1);
            sim.world.weapons.remove(enemy);
            let unit = sim.world.spawn_unit(kind, start, 0);
            if kind == UnitKind::Scout {
                let gunner = sim.world.spawn_unit(UnitKind::Soldier, start, 0);
                assert!(sim.world.mount_soldier_into_scout(gunner, unit));
            }

            // Both Soldier and mounted Scout auto-attack on sight by default; disabling auto-attack makes them hold fire
            sim.tick();
            assert_eq!(
                sim.world.projectiles.len(),
                1,
                "{kind:?} should auto-fire on sight by default when armed"
            );
            sim.world.projectiles.clear();
            sim.push_command(Command::SetAutoAttack { units: vec![unit], enabled: false });
            sim.tick();

            // 1. Holds fire when auto-attack is disabled
            for _ in 0..15 {
                sim.tick();
                assert!(
                    sim.world.projectiles.is_empty(),
                    "{kind:?} should hold fire when auto-attack is disabled"
                );
            }

            // 2. Taking damage triggers retaliatory machine-gun fire
            sim.push_command(Command::DebugDamage { units: vec![unit], amount: 1 });
            sim.tick();
            assert_eq!(sim.world.projectiles.len(), 1, "{kind:?} should retaliate when damaged");
            assert_eq!(sim.world.projectiles[0].kind, ProjectileKind::MachineGunBullet);

            // 3. Explicit AttackGround fires MachineGunBullet at a ground position in range
            let mut sim2 = empty_sim();
            let unit2 = sim2.world.spawn_unit(kind, start, 0);
            if kind == UnitKind::Scout {
                let gunner = sim2.world.spawn_unit(UnitKind::Soldier, start, 0);
                assert!(sim2.world.mount_soldier_into_scout(gunner, unit2));
            }
            let ground = Position { x: -7.5, z: -8.5 };
            sim2.push_command(Command::AttackGround { units: vec![unit2], target: ground });
            sim2.tick();
            assert_eq!(sim2.world.projectiles.len(), 1, "{kind:?} should fire on AttackGround");
            assert_eq!(sim2.world.projectiles[0].kind, ProjectileKind::MachineGunBullet);
        }
    }

    #[test]
    fn turret_auto_fires_when_completed_and_respects_manual_target_orders() {
        use crate::sim::map::TileCoord;

        let mut sim = empty_sim();
        sim.world.map = Map::from_tiles(30, 30, vec![TerrainKind::Grass; 900]);
        sim.world.fog = crate::sim::fog::FogOfWar::new(&sim.world.map);

        let turret = sim
            .world
            .spawn_building(BuildingKind::Turret, TileCoord { x: 14, z: 14 }, 0)
            .expect("turret spawns");
        let tpos = *sim.world.positions.get(turret).unwrap();

        // Near enemy 4 units east (aligned with initial facing), far enemy 8 units north
        let near_enemy = sim.world.spawn_unit(
            UnitKind::HeavyTank,
            Position { x: tpos.x + 4.0, z: tpos.z },
            1,
        );
        let far_enemy = sim.world.spawn_unit(
            UnitKind::HeavyTank,
            Position { x: tpos.x, z: tpos.z - 8.0 },
            1,
        );
        sim.world.weapons.remove(near_enemy);
        sim.world.weapons.remove(far_enemy);

        // 1. While under construction: turret cannot fire or accept manual Attack commands
        assert!(!sim.world.can_fire(turret));
        sim.push_command(Command::AttackUnit { units: vec![turret], target: far_enemy });
        for _ in 0..10 {
            sim.tick();
            assert!(sim.world.projectiles.is_empty(), "unfinished Turret must not fire");
        }
        assert!(sim.world.attack_targets.get(turret).is_none());

        // 2. Once completed: turret automatically fires at the nearest visible enemy in range (near_enemy)
        sim.world.construction.remove(turret);
        assert!(sim.world.can_fire(turret));
        let near_hp0 = sim.world.healths.get(near_enemy).unwrap().current;
        let far_hp0 = sim.world.healths.get(far_enemy).unwrap().current;

        for _ in 0..20 {
            sim.tick();
        }
        assert!(
            sim.world.healths.get(near_enemy).unwrap().current < near_hp0,
            "completed Turret should automatically fire at nearest enemy in range"
        );
        assert_eq!(
            sim.world.healths.get(far_enemy).unwrap().current,
            far_hp0,
            "auto-fire should engage the closer enemy first"
        );

        // 3. Manual AttackUnit order overrides auto-fire and rotates to engage the chosen enemy (far_enemy)
        sim.world.weapons.get_mut(turret).unwrap().cooldown_ticks = 0;
        let near_hp_before_manual = sim.world.healths.get(near_enemy).unwrap().current;
        sim.push_command(Command::AttackUnit { units: vec![turret], target: far_enemy });
        for _ in 0..30 {
            sim.tick();
        }
        assert!(
            sim.world.healths.get(far_enemy).unwrap().current < far_hp0,
            "Turret should rotate and fire at the manually chosen enemy"
        );
        assert_eq!(
            sim.world.healths.get(near_enemy).unwrap().current,
            near_hp_before_manual,
            "Turret should stay focused on the manually chosen enemy rather than near_enemy"
        );

        // 4. CancelAttack clears the manual order and immediately returns to auto-firing at near_enemy
        sim.push_command(Command::CancelAttack { units: vec![turret] });
        sim.world.weapons.get_mut(turret).unwrap().cooldown_ticks = 0;
        for _ in 0..30 {
            sim.tick();
        }
        assert!(sim.world.attack_targets.get(turret).is_none());
        assert!(
            sim.world.healths.get(near_enemy).unwrap().current < near_hp_before_manual,
            "after CancelAttack, Turret should resume auto-firing at nearest enemy"
        );

        // 5. Destroying a manually targeted enemy also returns the Turret to auto-firing seamlessly
        sim.world.healths.get_mut(far_enemy).unwrap().current = 1;
        sim.world.weapons.get_mut(turret).unwrap().cooldown_ticks = 0;
        sim.push_command(Command::AttackUnit { units: vec![turret], target: far_enemy });
        for _ in 0..30 {
            sim.tick();
        }
        assert!(!sim.world.entities.is_alive(far_enemy), "manual target should be destroyed");
        assert!(sim.world.attack_targets.get(turret).is_none());
        let near_hp_after_kill = sim.world.healths.get(near_enemy).unwrap().current;
        sim.world.weapons.get_mut(turret).unwrap().cooldown_ticks = 0;
        for _ in 0..30 {
            sim.tick();
        }
        assert!(
            sim.world.healths.get(near_enemy).unwrap().current < near_hp_after_kill,
            "Turret should automatically resume firing at remaining enemies after manual target dies"
        );
    }

    #[test]
    fn armistice_zone_prohibits_shooting_from_inside_into_or_within_zone() {
        use crate::sim::export_zone::ExportZone;
        use crate::sim::map::TileCoord;

        let mut sim = empty_sim();
        let w = 40;
        let d = 40;
        sim.world.map = Map::from_tiles(w, d, vec![TerrainKind::Grass; (w * d) as usize]);
        sim.world.fog = crate::sim::fog::FogOfWar::new(&sim.world.map);
        let zone = ExportZone::new(Position { x: 0.0, z: 0.0 }, 3.0, 7.5);
        sim.world.export_zones = vec![zone];

        // Two opposing units inside the Armistice / Export Zone
        let inside_p0 = sim.world.spawn_unit(UnitKind::LightTank, Position { x: -2.0, z: 0.0 }, 0);
        let inside_p1 = sim.world.spawn_unit(UnitKind::LightTank, Position { x: 2.0, z: 0.0 }, 1);
        // Opposing units outside the Armistice Zone within range of inside units
        let outside_p0 = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -10.0, z: 0.0 }, 0);
        let outside_p1 = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: 10.0, z: 0.0 }, 1);
        // Completed Turret just outside the Armistice Zone whose 11.0 range overlaps the zone
        let turret = sim
            .world
            .spawn_building(BuildingKind::Turret, TileCoord { x: 10, z: 22 }, 0)
            .expect("turret outside armistice should place");
        sim.world.construction.remove(turret);

        assert!(!sim.world.can_fire(inside_p0));
        assert!(!sim.world.can_fire(inside_p1));
        assert!(sim.world.can_fire(outside_p0));
        assert!(sim.world.can_fire(outside_p1));

        // 1. Explicit AttackUnit & AttackGround from inside -> rejected
        sim.push_command(Command::AttackUnit { units: vec![inside_p0], target: inside_p1 });
        sim.push_command(Command::AttackUnit { units: vec![inside_p0], target: outside_p1 });
        sim.push_command(Command::AttackGround {
            units: vec![inside_p0],
            target: Position { x: 10.0, z: 0.0 },
        });
        // 2. Explicit AttackUnit & AttackGround from outside INTO armistice -> rejected
        sim.push_command(Command::AttackUnit { units: vec![outside_p0], target: inside_p1 });
        sim.push_command(Command::AttackGround {
            units: vec![outside_p0],
            target: Position { x: 0.0, z: 0.0 },
        });
        // 3. Even retaliatory triggers inside the zone must not fire
        sim.push_command(Command::DebugDamage { units: vec![inside_p0, inside_p1], amount: 1 });

        for _ in 0..40 {
            sim.tick();
            assert!(
                sim.world.projectiles.is_empty(),
                "no unit or turret may fire from or into the Armistice Zone"
            );
        }
        assert!(sim.world.attack_targets.get(inside_p0).is_none());
        assert!(sim.world.attack_targets.get(outside_p0).is_none());
    }

    #[test]
    fn armistice_zone_cancels_chase_on_entry_and_blocks_border_splash_damage() {
        use crate::sim::export_zone::ExportZone;

        let mut sim = empty_sim();
        let w = 40;
        let d = 40;
        sim.world.map = Map::from_tiles(w, d, vec![TerrainKind::Grass; (w * d) as usize]);
        sim.world.fog = crate::sim::fog::FogOfWar::new(&sim.world.map);
        let zone = ExportZone::new(Position { x: 0.0, z: 0.0 }, 3.0, 7.5);
        sim.world.export_zones = vec![zone];

        // Enemy stands just inside the western border of the Armistice Zone (x = -7.0, r = 7.5)
        let sheltered = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -7.0, z: 0.0 }, 1);
        let sheltered_hp0 = sim.world.healths.get(sheltered).unwrap().current;

        // Player HeavyTank (splash radius 2.1) attacks ground just outside the border (x = -7.8)
        let heavy = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -13.5, z: 0.0 }, 0);
        sim.push_command(Command::AttackGround {
            units: vec![heavy],
            target: Position { x: -7.8, z: 0.0 },
        });

        for _ in 0..40 {
            sim.tick();
        }
        assert_eq!(
            sim.world.healths.get(sheltered).unwrap().current,
            sheltered_hp0,
            "splash damage from outside the Armistice border must not hurt units inside it"
        );

        // Chasing an enemy that runs into the Armistice Zone cancels the attack order
        let runner = sim.world.spawn_unit(UnitKind::Scout, Position { x: -9.5, z: 3.0 }, 1);
        let chaser = sim.world.spawn_unit(UnitKind::LightTank, Position { x: -14.5, z: 3.0 }, 0);
        sim.push_command(Command::AttackUnit { units: vec![chaser], target: runner });
        sim.push_command(Command::Move {
            units: vec![runner],
            target: Position { x: -2.0, z: 0.0 },
            append: false,
        });
        sim.tick();
        assert!(sim.world.attack_targets.get(chaser).is_some());

        for _ in 0..80 {
            sim.tick();
        }
        assert!(sim.world.is_entity_in_armistice_zone(runner));
        assert!(
            sim.world.attack_targets.get(chaser).is_none(),
            "attacker should drop attack target once target enters the Armistice Zone"
        );
    }
}

