use sola_raylib::prelude::*;

use crate::config::TILE_SIZE;
use crate::render::units::{
    draw_ground_line, owner_color_by_id, render_facing, render_position, Obb,
};
use crate::selection::Selection;
use crate::sim::components::Position;
use crate::sim::defs::{BuildingKind, BuildingUpgrade, EntityKind};
use crate::sim::map::{Map, TileCoord};
use crate::sim::systems::construction::is_tile_buildable;
use crate::sim::World;

/// Live placement ghost state rendered in 3D while the player is choosing a build spot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildPreview {
    pub kind: BuildingKind,
    pub origin: TileCoord,
    pub valid: bool,
}

#[derive(Clone, Copy)]
enum PartTone {
    Base,      // concrete / stone foundation
    Primary,   // main team-colored hull/walls
    Secondary, // darker team-colored roof/trim
    Steel,     // structural poles / braces / masts
    Dark,      // doorways / windows / vents / gun barrel
}

#[derive(Clone, Copy)]
struct BuildingPart {
    center: (f32, f32, f32),
    size: (f32, f32, f32),
    pitch_deg: f32,
    tone: PartTone,
}

impl BuildingPart {
    const fn flat(center: (f32, f32, f32), size: (f32, f32, f32), tone: PartTone) -> Self {
        Self { center, size, pitch_deg: 0.0, tone }
    }

    const fn pitched(
        center: (f32, f32, f32),
        size: (f32, f32, f32),
        pitch_deg: f32,
        tone: PartTone,
    ) -> Self {
        Self { center, size, pitch_deg, tone }
    }
}

const OBSERVATION_TOWER_PARTS: &[BuildingPart] = &[
    // Foundation plinth (slightly recessed downward to sit cleanly on gentle slopes)
    BuildingPart::flat((0.0, 0.05, 0.0), (1.65, 0.34, 1.65), PartTone::Base),
    // Four structural tower legs
    BuildingPart::flat((-0.52, 1.05, -0.52), (0.20, 1.72, 0.20), PartTone::Steel),
    BuildingPart::flat((0.52, 1.05, -0.52), (0.20, 1.72, 0.20), PartTone::Steel),
    BuildingPart::flat((-0.52, 1.05, 0.52), (0.20, 1.72, 0.20), PartTone::Steel),
    BuildingPart::flat((0.52, 1.05, 0.52), (0.20, 1.72, 0.20), PartTone::Steel),
    // Mid-height cross-brace platform
    BuildingPart::flat((0.0, 0.98, 0.0), (1.16, 0.14, 1.16), PartTone::Steel),
    // Upper watch cabin (owner color)
    BuildingPart::flat((0.0, 2.16, 0.0), (1.42, 0.62, 1.42), PartTone::Primary),
    // Wrap-around dark observation slit
    BuildingPart::flat((0.0, 2.22, 0.0), (1.48, 0.20, 1.48), PartTone::Dark),
    // Overhanging roof
    BuildingPart::flat((0.0, 2.55, 0.0), (1.76, 0.16, 1.76), PartTone::Secondary),
    // Comm antenna mast
    BuildingPart::flat((0.36, 2.90, -0.36), (0.10, 0.56, 0.10), PartTone::Steel),
];

const BARRACKS_PARTS: &[BuildingPart] = &[
    BuildingPart::flat((0.0, 0.02, 0.0), (2.75, 0.28, 1.75), PartTone::Base),
    BuildingPart::flat((0.0, 0.58, 0.0), (2.50, 0.88, 1.48), PartTone::Primary),
    BuildingPart::flat((0.0, 1.12, 0.0), (2.64, 0.22, 1.24), PartTone::Secondary),
    BuildingPart::flat((0.0, 1.32, 0.0), (2.46, 0.20, 0.70), PartTone::Secondary),
    BuildingPart::flat((0.0, 0.42, 0.72), (0.56, 0.54, 0.14), PartTone::Dark),
];

const FACTORY_PARTS: &[BuildingPart] = &[
    BuildingPart::flat((0.0, 0.02, 0.0), (2.82, 0.28, 2.82), PartTone::Base),
    BuildingPart::flat((0.0, 0.72, -0.10), (2.50, 1.14, 2.20), PartTone::Primary),
    // Sawtooth roof ribs
    BuildingPart::flat((-0.55, 1.42, -0.10), (0.86, 0.28, 2.12), PartTone::Secondary),
    BuildingPart::flat((0.55, 1.42, -0.10), (0.86, 0.28, 2.12), PartTone::Secondary),
    // Vehicle exit bay
    BuildingPart::flat((0.0, 0.54, 0.98), (1.28, 0.76, 0.20), PartTone::Dark),
    // Smokestack
    BuildingPart::flat((0.88, 1.56, -0.78), (0.38, 1.62, 0.38), PartTone::Steel),
    BuildingPart::flat((0.88, 2.40, -0.78), (0.44, 0.12, 0.44), PartTone::Dark),
];

const TURRET_PARTS: &[BuildingPart] = &[
    BuildingPart::flat((0.0, 0.12, 0.0), (0.86, 0.44, 0.86), PartTone::Base),
    BuildingPart::flat((0.0, 0.52, 0.0), (0.62, 0.36, 0.62), PartTone::Primary),
    BuildingPart::flat((0.0, 0.56, 0.42), (0.16, 0.14, 0.62), PartTone::Dark),
];

const WALL_PARTS: &[BuildingPart] = &[
    BuildingPart::flat((0.0, 0.36, 0.0), (0.98, 0.92, 0.98), PartTone::Base),
    BuildingPart::flat((0.0, 0.76, 0.0), (0.94, 0.14, 0.94), PartTone::Secondary),
    // Corner merlons
    BuildingPart::flat((-0.34, 0.95, -0.34), (0.26, 0.24, 0.26), PartTone::Primary),
    BuildingPart::flat((0.34, 0.95, -0.34), (0.26, 0.24, 0.26), PartTone::Primary),
    BuildingPart::flat((-0.34, 0.95, 0.34), (0.26, 0.24, 0.26), PartTone::Primary),
    BuildingPart::flat((0.34, 0.95, 0.34), (0.26, 0.24, 0.26), PartTone::Primary),
];

const DEPOT_PARTS: &[BuildingPart] = &[
    BuildingPart::flat((0.0, 0.02, 0.0), (1.84, 0.26, 1.84), PartTone::Base),
    BuildingPart::flat((0.0, 0.52, 0.0), (1.56, 0.76, 1.42), PartTone::Primary),
    BuildingPart::flat((0.0, 0.98, 0.0), (1.72, 0.18, 1.58), PartTone::Secondary),
    BuildingPart::flat((0.0, 0.44, 0.70), (0.48, 0.44, 0.14), PartTone::Dark),
];

const RADAR_PARTS: &[BuildingPart] = &[
    BuildingPart::flat((0.0, 0.04, 0.0), (1.72, 0.28, 1.72), PartTone::Base),
    BuildingPart::flat((0.0, 0.50, 0.0), (1.28, 0.66, 1.28), PartTone::Primary),
    BuildingPart::flat((0.0, 1.12, 0.0), (0.32, 0.60, 0.32), PartTone::Steel),
    BuildingPart::pitched((0.0, 1.56, 0.04), (1.26, 0.78, 0.16), -35.0, PartTone::Secondary),
    BuildingPart::flat((0.0, 1.66, 0.32), (0.14, 0.14, 0.28), PartTone::Dark),
];

fn parts(kind: BuildingKind) -> &'static [BuildingPart] {
    match kind {
        BuildingKind::ObservationTower => OBSERVATION_TOWER_PARTS,
        BuildingKind::Barracks => BARRACKS_PARTS,
        BuildingKind::Factory => FACTORY_PARTS,
        BuildingKind::Turret => TURRET_PARTS,
        BuildingKind::Wall => WALL_PARTS,
        BuildingKind::Depot => DEPOT_PARTS,
        BuildingKind::Radar => RADAR_PARTS,
    }
}

/// Visual height of a building in world units, used for portraits, construction progress, and picking.
pub fn building_model_height(kind: BuildingKind) -> f32 {
    parts(kind)
        .iter()
        .map(|p| p.center.1 + p.size.1 * 0.5)
        .fold(1.0_f32, f32::max)
}

/// Vertical midpoint for picking tie-breaking and portrait focus.
pub fn building_visual_center(kind: BuildingKind) -> f32 {
    building_model_height(kind) * 0.5
}

/// Largest horizontal footprint dimension in world units.
pub fn building_footprint_extent(kind: BuildingKind) -> f32 {
    let (fw, fd) = kind.def().footprint;
    (fw.max(fd) as f32) * TILE_SIZE
}

/// World-space bounding box of a building placed at `ground` (used for 3D mouse picking).
pub fn building_bounds(kind: BuildingKind, ground: Vector3) -> Obb {
    let (fw, fd) = kind.def().footprint;
    let half_w = fw as f32 * TILE_SIZE * 0.48;
    let half_d = fd as f32 * TILE_SIZE * 0.48;
    let h = building_model_height(kind);
    Obb {
        local_min: Vector3::new(-half_w, 0.0, -half_d),
        local_max: Vector3::new(half_w, h, half_d),
        origin: ground,
        yaw: 0.0,
    }
}

fn shade_part(tone: PartTone, team: Color) -> Color {
    match tone {
        PartTone::Base => Color::new(96, 102, 112, team.a),
        PartTone::Primary => team,
        PartTone::Secondary => Color::new(
            (team.r as f32 * 0.72) as u8,
            (team.g as f32 * 0.72) as u8,
            (team.b as f32 * 0.72) as u8,
            team.a,
        ),
        PartTone::Steel => Color::new(134, 142, 154, team.a),
        PartTone::Dark => Color::new(34, 40, 50, team.a),
    }
}

fn draw_box(
    d3: &mut impl RaylibDraw3D,
    ground: Vector3,
    center: (f32, f32, f32),
    size: (f32, f32, f32),
    pitch_deg: f32,
    color: Color,
) {
    let world_c = Vector3::new(ground.x + center.0, ground.y + center.1, ground.z + center.2);
    if pitch_deg.abs() > 1e-3 {
        use sola_raylib::ffi;
        unsafe {
            ffi::rlPushMatrix();
            ffi::rlTranslatef(world_c.x, world_c.y, world_c.z);
            ffi::rlRotatef(pitch_deg, 1.0, 0.0, 0.0);
        }
        d3.draw_cube(Vector3::zero(), size.0, size.1, size.2, color);
        unsafe {
            ffi::rlPopMatrix();
        }
    } else {
        d3.draw_cube(world_c, size.0, size.1, size.2, color);
    }
}

fn draw_box_wires(
    d3: &mut impl RaylibDraw3D,
    ground: Vector3,
    center: (f32, f32, f32),
    size: (f32, f32, f32),
    pitch_deg: f32,
    pad: f32,
    color: Color,
) {
    let world_c = Vector3::new(ground.x + center.0, ground.y + center.1, ground.z + center.2);
    if pitch_deg.abs() > 1e-3 {
        use sola_raylib::ffi;
        unsafe {
            ffi::rlPushMatrix();
            ffi::rlTranslatef(world_c.x, world_c.y, world_c.z);
            ffi::rlRotatef(pitch_deg, 1.0, 0.0, 0.0);
        }
        d3.draw_cube_wires(
            Vector3::zero(),
            size.0 + pad,
            size.1 + pad,
            size.2 + pad,
            color,
        );
        unsafe {
            ffi::rlPopMatrix();
        }
    } else {
        d3.draw_cube_wires(
            world_c,
            size.0 + pad,
            size.1 + pad,
            size.2 + pad,
            color,
        );
    }
}

/// Renders a completed building model at `ground`. Also reused by 3D portraits.
pub fn draw_building_model(
    d3: &mut impl RaylibDraw3D,
    kind: BuildingKind,
    ground: Vector3,
    color: Color,
) {
    for &p in parts(kind) {
        draw_box(d3, ground, p.center, p.size, p.pitch_deg, shade_part(p.tone, color));
    }
}

/// Renders a building under construction: corner scaffolding poles, rising solid structure
/// clipped to `progress`, faint wireframe of unfinished parts, and a floating progress bar.
fn draw_building_under_construction(
    d3: &mut impl RaylibDraw3D,
    kind: BuildingKind,
    ground: Vector3,
    team_color: Color,
    progress: f32,
) {
    let p_clamped = progress.clamp(0.0, 1.0);
    let total_h = building_model_height(kind);
    let cutoff_y = p_clamped * total_h;
    let (fw, fd) = kind.def().footprint;
    let half_w = fw as f32 * TILE_SIZE * 0.46;
    let half_d = fd as f32 * TILE_SIZE * 0.46;

    // Construction site pad + corner scaffolding poles
    let scaffold_color = Color::new(220, 175, 58, 220);
    let pole_color = Color::new(110, 118, 130, 255);
    d3.draw_cube(
        Vector3::new(ground.x, ground.y + 0.03, ground.z),
        half_w * 2.0,
        0.06,
        half_d * 2.0,
        Color::new(72, 76, 84, 255),
    );
    for &(sx, sz) in &[(-1.0_f32, -1.0_f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        d3.draw_cube(
            Vector3::new(ground.x + sx * half_w, ground.y + total_h * 0.5, ground.z + sz * half_d),
            0.07,
            total_h,
            0.07,
            pole_color,
        );
    }
    d3.draw_cube_wires(
        Vector3::new(ground.x, ground.y + total_h * 0.5, ground.z),
        half_w * 2.0,
        total_h,
        half_d * 2.0,
        Color::new(180, 155, 78, 140),
    );

    // Rising building parts clipped smoothly at `cutoff_y`
    let wire_unfinished = Color::new(175, 195, 220, 135);
    for &part in parts(kind) {
        let y_min = part.center.1 - part.size.1 * 0.5;
        let y_max = part.center.1 + part.size.1 * 0.5;
        let col = shade_part(part.tone, team_color);

        if cutoff_y <= y_min + 1e-3 {
            draw_box_wires(d3, ground, part.center, part.size, part.pitch_deg, 0.0, wire_unfinished);
        } else if cutoff_y >= y_max - 1e-3 {
            draw_box(d3, ground, part.center, part.size, part.pitch_deg, col);
        } else {
            let built_h = (cutoff_y - y_min).max(0.02);
            let built_cy = y_min + built_h * 0.5;
            draw_box(
                d3,
                ground,
                (part.center.0, built_cy, part.center.2),
                (part.size.0, built_h, part.size.2),
                part.pitch_deg,
                col,
            );
            draw_box_wires(d3, ground, part.center, part.size, part.pitch_deg, 0.01, scaffold_color);
        }
    }

    // Floating construction progress bar above the structure
    let bar_y = ground.y + total_h + 0.45;
    let total_w = (fw as f32 * 0.85).clamp(0.95, 2.2);
    let filled_w = (total_w * p_clamped).max(0.05);
    d3.draw_cube(
        Vector3::new(ground.x, bar_y, ground.z),
        total_w + 0.08,
        0.12,
        0.12,
        Color::new(20, 24, 32, 230),
    );
    let fill_x = ground.x - (total_w - filled_w) * 0.5;
    d3.draw_cube(
        Vector3::new(fill_x, bar_y + 0.01, ground.z),
        filled_w,
        0.09,
        0.14,
        Color::new(90, 210, 245, 255),
    );
}

fn draw_building_outline(
    d3: &mut impl RaylibDraw3D,
    kind: BuildingKind,
    ground: Vector3,
    yaw: f32,
    color: Color,
) {
    const PAD: f32 = 0.08;
    if kind == BuildingKind::Turret && yaw.abs() > 1e-4 {
        draw_box_wires(
            d3,
            ground,
            TURRET_PARTS[0].center,
            TURRET_PARTS[0].size,
            TURRET_PARTS[0].pitch_deg,
            PAD,
            color,
        );
        use sola_raylib::ffi;
        unsafe {
            ffi::rlPushMatrix();
            ffi::rlTranslatef(ground.x, ground.y, ground.z);
            ffi::rlRotatef(yaw.to_degrees(), 0.0, 1.0, 0.0);
        }
        for &part in &TURRET_PARTS[1..] {
            draw_box_wires(d3, Vector3::zero(), part.center, part.size, part.pitch_deg, PAD, color);
        }
        unsafe {
            ffi::rlPopMatrix();
        }
        return;
    }
    for &part in parts(kind) {
        draw_box_wires(d3, ground, part.center, part.size, part.pitch_deg, PAD, color);
    }
}

/// Draws a completed Turret with a stationary base plinth and a rotating gun head/barrel.
fn draw_turret_model_with_yaw(
    d3: &mut impl RaylibDraw3D,
    ground: Vector3,
    yaw: f32,
    team_color: Color,
) {
    let base = TURRET_PARTS[0];
    draw_box(d3, ground, base.center, base.size, base.pitch_deg, shade_part(base.tone, team_color));
    use sola_raylib::ffi;
    unsafe {
        ffi::rlPushMatrix();
        ffi::rlTranslatef(ground.x, ground.y, ground.z);
        ffi::rlRotatef(yaw.to_degrees(), 0.0, 1.0, 0.0);
    }
    for &p in &TURRET_PARTS[1..] {
        draw_box(d3, Vector3::zero(), p.center, p.size, p.pitch_deg, shade_part(p.tone, team_color));
    }
    unsafe {
        ffi::rlPopMatrix();
    }
}

fn draw_floating_bar(
    d3: &mut impl RaylibDraw3D,
    ground: Vector3,
    y_offset: f32,
    total_w: f32,
    progress: f32,
    fill_color: Color,
) {
    let bar_y = ground.y + y_offset;
    let filled_w = (total_w * progress.clamp(0.0, 1.0)).max(0.05);
    d3.draw_cube(
        Vector3::new(ground.x, bar_y, ground.z),
        total_w + 0.08,
        0.12,
        0.12,
        Color::new(20, 24, 32, 230),
    );
    let fill_x = ground.x - (total_w - filled_w) * 0.5;
    d3.draw_cube(
        Vector3::new(fill_x, bar_y + 0.01, ground.z),
        filled_w,
        0.09,
        0.14,
        fill_color,
    );
}

/// Draws the roof-mounted rotating Machine Gun nest atop an upgraded Observation Tower.
fn draw_observation_tower_mg(
    d3: &mut impl RaylibDraw3D,
    ground: Vector3,
    yaw: f32,
    team_color: Color,
    wireframe_only: bool,
) {
    use sola_raylib::ffi;
    // Roof top of Observation Tower sits at y = 2.63
    let mount_y = ground.y + 2.63;
    unsafe {
        ffi::rlPushMatrix();
        ffi::rlTranslatef(ground.x, mount_y, ground.z);
        ffi::rlRotatef(yaw.to_degrees(), 0.0, 1.0, 0.0);
    }
    if wireframe_only {
        let wire = Color::new(235, 185, 70, 220);
        d3.draw_cube_wires(Vector3::new(0.0, 0.12, 0.0), 0.44, 0.24, 0.44, wire);
        d3.draw_cube_wires(Vector3::new(0.0, 0.24, 0.10), 0.24, 0.20, 0.46, wire);
        d3.draw_cube_wires(Vector3::new(0.0, 0.26, 0.58), 0.12, 0.12, 0.68, wire);
    } else {
        let steel = Color::new(82, 90, 102, 255);
        let gun_metal = Color::new(34, 38, 46, 255);
        let brass = Color::new(196, 162, 68, 255);
        // Swivel turret base
        d3.draw_cube(Vector3::new(0.0, 0.09, 0.0), 0.44, 0.18, 0.44, steel);
        // Armored gun shield facing forward (+Z)
        d3.draw_cube(Vector3::new(0.0, 0.24, 0.26), 0.56, 0.26, 0.10, shade_part(PartTone::Secondary, team_color));
        // Heavy MG receiver body
        d3.draw_cube(Vector3::new(0.0, 0.24, 0.06), 0.22, 0.20, 0.44, gun_metal);
        // Side ammo box
        d3.draw_cube(Vector3::new(0.18, 0.22, 0.04), 0.14, 0.16, 0.18, brass);
        // Extended heavy barrel + cooling jacket
        d3.draw_cube(Vector3::new(0.0, 0.26, 0.58), 0.10, 0.10, 0.68, gun_metal);
    }
    unsafe {
        ffi::rlPopMatrix();
    }
}

/// Draws all placed buildings visible to the local player.
pub fn draw_buildings(
    d3: &mut impl RaylibDraw3D,
    world: &World,
    alpha: f32,
    selection: &Selection,
    hovered: Option<(EntityKind, u8)>,
) {
    for (e, b) in world.buildings.iter() {
        if !world.is_unit_visible_to_local(e) {
            continue;
        }
        let Some(&pos) = world.positions.get(e) else {
            continue;
        };
        let is_selected = selection.contains(e);
        let owner = world.owners.get(e).map(|o| o.0);
        let team_color = if is_selected {
            Color::GREEN
        } else {
            owner.map_or(Color::LIGHTGRAY, owner_color_by_id)
        };
        let ground = Vector3::new(pos.x, world.map.height_at(pos.x, pos.z), pos.z);
        let yaw = if world.construction.get(e).is_none() {
            render_facing(world, e, alpha)
        } else {
            0.0
        };

        if let Some(c) = world.construction.get(e) {
            draw_building_under_construction(d3, b.kind, ground, team_color, c.progress());
        } else if b.kind == BuildingKind::Turret {
            draw_turret_model_with_yaw(d3, ground, yaw, team_color);
        } else {
            draw_building_model(d3, b.kind, ground, team_color);
            if b.kind == BuildingKind::ObservationTower {
                if b.has_upgrade(BuildingUpgrade::MachineGun) {
                    draw_observation_tower_mg(d3, ground, yaw, team_color, false);
                } else if let Some(up) = world.upgrades.get(e) {
                    if up.upgrade == BuildingUpgrade::MachineGun {
                        draw_observation_tower_mg(d3, ground, 0.0, team_color, true);
                        draw_floating_bar(
                            d3,
                            ground,
                            building_model_height(b.kind) + 0.45,
                            1.5,
                            up.progress(),
                            Color::new(235, 175, 65, 255),
                        );
                    }
                }
            }
            if let Some(pq) = world.production.get(e) {
                if let Some(front) = pq.front() {
                    draw_floating_bar(
                        d3,
                        ground,
                        building_model_height(b.kind) + 0.45,
                        1.8,
                        front.progress(),
                        Color::new(82, 224, 142, 255),
                    );
                }
            }
        }

        if is_selected {
            draw_footprint_outline(d3, &world.map, b.origin, b.width, b.depth, Color::GREEN);
            if world.construction.get(e).is_none() {
                let resupply_range = b.kind.def().resupply_range;
                if resupply_range > 0.0 {
                    draw_ground_circle(
                        d3,
                        &world.map,
                        pos,
                        resupply_range,
                        Color::new(235, 195, 75, 205),
                    );
                }
            }
            if hovered == owner.map(|o| (EntityKind::Building(b.kind), o)) {
                draw_building_outline(d3, b.kind, ground, yaw, Color::YELLOW);
            }
        }
    }
}

/// Draws the 3D ghost preview of a building under the cursor while placing a structure.
/// Rendered green when placement is valid, red when blocked by obstacles/steep ground/other structures.
pub fn draw_build_preview(
    d3: &mut impl RaylibDraw3D,
    world: &World,
    preview: BuildPreview,
) {
    let def = preview.kind.def();
    let (fw, fd) = def.footprint;
    let center = world.map.footprint_center(preview.origin, fw, fd);
    let ground_y = world.map.height_at(center.x, center.z);
    let ground = Vector3::new(center.x, ground_y, center.z);

    let (fill_color, wire_color) = if preview.valid {
        (Color::new(50, 224, 92, 130), Color::new(110, 255, 145, 255))
    } else {
        (Color::new(232, 54, 54, 130), Color::new(255, 110, 110, 255))
    };

    // 1. Per-tile ground footprint grid (terrain-hugging)
    for dz in 0..fd as i32 {
        for dx in 0..fw as i32 {
            let t = TileCoord { x: preview.origin.x + dx, z: preview.origin.z + dz };
            let tile_ok = preview.valid && is_tile_buildable(&world.map, t);
            let tile_color = if tile_ok {
                Color::new(80, 240, 115, 235)
            } else {
                Color::new(245, 72, 72, 235)
            };
            draw_tile_quad_lines(d3, &world.map, t, tile_color, !tile_ok);
        }
    }

    // 2. Translucent 3D building preview silhouette + crisp wireframe
    for &part in parts(preview.kind) {
        draw_box(d3, ground, part.center, part.size, part.pitch_deg, fill_color);
        draw_box_wires(d3, ground, part.center, part.size, part.pitch_deg, 0.02, wire_color);
    }

    // 3. Preview building coverage rings: Observation Tower vision, Depot resupply, or Turret weapon range
    if preview.valid && preview.kind == BuildingKind::ObservationTower {
        draw_vision_preview_ring(
            d3,
            &world.map,
            center,
            def.vision_range,
            def.eye_height,
            Color::new(95, 235, 130, 190),
        );
    } else if preview.valid && def.resupply_range > 0.0 {
        draw_ground_circle(
            d3,
            &world.map,
            center,
            def.resupply_range,
            Color::new(235, 195, 75, 200),
        );
    } else if preview.valid {
        if let Some(wpn) = def.weapon {
            draw_ground_circle(
                d3,
                &world.map,
                center,
                wpn.range,
                Color::new(235, 78, 78, 200),
            );
        }
    }
}

/// Renders basic red radar blips through black or grey Fog of War for enemy units and buildings
/// detected by a completed local-player Radar while outside direct line-of-sight.
pub fn draw_radar_blips(d3: &mut impl RaylibDraw3D, world: &World, alpha: f32) {
    let fill = Color::new(225, 42, 42, 235);
    let border = Color::new(255, 118, 118, 255);

    for (e, _) in world.positions.iter() {
        if !world.is_radar_blip_for_local(e) {
            continue;
        }
        let at = render_position(world, e, alpha);
        let y = world.map.height_at(at.x, at.z) + 0.16;
        let (sx, sz) = if let Some(b) = world.buildings.get(e) {
            (b.width as f32 * TILE_SIZE * 0.72, b.depth as f32 * TILE_SIZE * 0.72)
        } else {
            (0.72, 0.72)
        };
        let pos = Vector3::new(at.x, y, at.z);
        d3.draw_cube(pos, sx, 0.14, sz, fill);
        d3.draw_cube_wires(pos, sx + 0.04, 0.16, sz + 0.04, border);
    }
}

/// Renders collection (rally) point lines and 3D flag markers for selected Barracks and Factories,
/// plus a live preview line/flag while the player is placing a new collection point.
pub fn draw_rally_points(
    d3: &mut impl RaylibDraw3D,
    world: &World,
    selection: &Selection,
    preview: Option<Position>,
) {
    let active_color = if preview.is_some() {
        Color::new(72, 225, 168, 130)
    } else {
        Color::new(72, 225, 168, 255)
    };
    let preview_color = Color::new(110, 245, 195, 255);
    let pole_color = Color::new(210, 220, 232, 255);
    let map = &world.map;

    let mut any_selected_producer = false;
    for (e, b) in world.buildings.iter() {
        if !selection.contains(e) || !b.kind.supports_rally_point() {
            continue;
        }
        any_selected_producer = true;
        let Some(&bpos) = world.positions.get(e) else {
            continue;
        };

        if let Some(rp) = world.rally_points.get(e) {
            draw_ground_line(d3, map, (bpos.x, bpos.z), (rp.0.x, rp.0.z), 0.09, active_color);
            draw_rally_flag(d3, map, rp.0, active_color, pole_color);
        }

        if let Some(pv) = preview {
            draw_ground_line(d3, map, (bpos.x, bpos.z), (pv.x, pv.z), 0.10, preview_color);
        }
    }

    if any_selected_producer {
        if let Some(pv) = preview {
            draw_rally_flag(d3, map, pv, preview_color, pole_color);
        }
    }
}

fn draw_rally_flag(
    d3: &mut impl RaylibDraw3D,
    map: &Map,
    pos: Position,
    flag_color: Color,
    pole_color: Color,
) {
    let y = map.height_at(pos.x, pos.z);
    // Ground diamond marker
    let r = 0.42;
    let y_ring = 0.09;
    let n = Vector3::new(pos.x, map.height_at(pos.x, pos.z - r) + y_ring, pos.z - r);
    let e = Vector3::new(pos.x + r, map.height_at(pos.x + r, pos.z) + y_ring, pos.z);
    let s = Vector3::new(pos.x, map.height_at(pos.x, pos.z + r) + y_ring, pos.z + r);
    let w = Vector3::new(pos.x - r, map.height_at(pos.x - r, pos.z) + y_ring, pos.z);
    d3.draw_line_3D(n, e, flag_color);
    d3.draw_line_3D(e, s, flag_color);
    d3.draw_line_3D(s, w, flag_color);
    d3.draw_line_3D(w, n, flag_color);

    // Base plinth, vertical flagpole, and pennant banner
    d3.draw_cube(Vector3::new(pos.x, y + 0.06, pos.z), 0.24, 0.10, 0.24, flag_color);
    d3.draw_cube(Vector3::new(pos.x, y + 0.65, pos.z), 0.07, 1.25, 0.07, pole_color);
    d3.draw_cube(
        Vector3::new(pos.x + 0.28, y + 1.08, pos.z),
        0.52,
        0.30,
        0.07,
        flag_color,
    );
}

fn draw_footprint_outline(
    d3: &mut impl RaylibDraw3D,
    map: &Map,
    origin: TileCoord,
    width: u32,
    depth: u32,
    color: Color,
) {
    let x0 = map.min_x() + origin.x as f32 * TILE_SIZE;
    let x1 = x0 + width as f32 * TILE_SIZE;
    let z0 = map.min_z() + origin.z as f32 * TILE_SIZE;
    let z1 = z0 + depth as f32 * TILE_SIZE;
    let y_off = 0.07;

    let p00 = Vector3::new(x0, map.height_at(x0, z0) + y_off, z0);
    let p10 = Vector3::new(x1, map.height_at(x1, z0) + y_off, z0);
    let p11 = Vector3::new(x1, map.height_at(x1, z1) + y_off, z1);
    let p01 = Vector3::new(x0, map.height_at(x0, z1) + y_off, z1);
    d3.draw_line_3D(p00, p10, color);
    d3.draw_line_3D(p10, p11, color);
    d3.draw_line_3D(p11, p01, color);
    d3.draw_line_3D(p01, p00, color);
}

fn draw_tile_quad_lines(
    d3: &mut impl RaylibDraw3D,
    map: &Map,
    t: TileCoord,
    color: Color,
    draw_cross: bool,
) {
    let x0 = map.min_x() + t.x as f32 * TILE_SIZE;
    let x1 = x0 + TILE_SIZE;
    let z0 = map.min_z() + t.z as f32 * TILE_SIZE;
    let z1 = z0 + TILE_SIZE;
    let y_off = 0.09;

    let p00 = Vector3::new(x0, map.height_at(x0, z0) + y_off, z0);
    let p10 = Vector3::new(x1, map.height_at(x1, z0) + y_off, z0);
    let p11 = Vector3::new(x1, map.height_at(x1, z1) + y_off, z1);
    let p01 = Vector3::new(x0, map.height_at(x0, z1) + y_off, z1);
    d3.draw_line_3D(p00, p10, color);
    d3.draw_line_3D(p10, p11, color);
    d3.draw_line_3D(p11, p01, color);
    d3.draw_line_3D(p01, p00, color);
    if draw_cross {
        d3.draw_line_3D(p00, p11, color);
        d3.draw_line_3D(p10, p01, color);
    }
}

fn draw_vision_preview_ring(
    d3: &mut impl RaylibDraw3D,
    map: &Map,
    center: crate::sim::components::Position,
    radius: f32,
    eye_height: f32,
    color: Color,
) {
    use crate::sim::fog::los_visible_distance;

    const SEGMENTS: usize = 96;
    let mut pts = [(0.0_f32, 0.0_f32); SEGMENTS];
    for (i, slot) in pts.iter_mut().enumerate() {
        let angle = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
        let (sin_a, cos_a) = angle.sin_cos();
        let d = los_visible_distance(map, center, radius, eye_height, cos_a, sin_a);
        *slot = (center.x + cos_a * d, center.z + sin_a * d);
    }

    for i in 0..SEGMENTS {
        let a = pts[i];
        let b = pts[(i + 1) % SEGMENTS];
        let dx = b.0 - a.0;
        let dz = b.1 - a.1;
        let len = (dx * dx + dz * dz).sqrt();
        if len <= 1e-4 {
            continue;
        }
        // Subdivide long shadow-edge segments so the line hugs terrain smoothly
        let sub = (len / 1.0).ceil().max(1.0) as usize;
        let mut prev = Vector3::new(a.0, map.height_at(a.0, a.1) + 0.09, a.1);
        for s in 1..=sub {
            let t = s as f32 / sub as f32;
            let x = a.0 + dx * t;
            let z = a.1 + dz * t;
            let next = Vector3::new(x, map.height_at(x, z) + 0.09, z);
            d3.draw_line_3D(prev, next, color);
            prev = next;
        }
    }
}

fn draw_ground_circle(
    d3: &mut impl RaylibDraw3D,
    map: &Map,
    center: Position,
    radius: f32,
    color: Color,
) {
    const SEGMENTS: usize = 64;
    let min_x = map.min_x();
    let max_x = map.max_x();
    let min_z = map.min_z();
    let max_z = map.max_z();

    for i in 0..SEGMENTS {
        let a0 = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
        let a1 = ((i + 1) as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
        let x0 = (center.x + a0.cos() * radius).clamp(min_x, max_x);
        let z0 = (center.z + a0.sin() * radius).clamp(min_z, max_z);
        let x1 = (center.x + a1.cos() * radius).clamp(min_x, max_x);
        let z1 = (center.z + a1.sin() * radius).clamp(min_z, max_z);
        let y0 = map.height_at(x0, z0) + 0.09;
        let y1 = map.height_at(x1, z1) + 0.09;
        d3.draw_line_3D(Vector3::new(x0, y0, z0), Vector3::new(x1, y1, z1), color);
    }
}

