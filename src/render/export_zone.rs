use sola_raylib::prelude::*;

use crate::config::LOCAL_PLAYER;
use crate::sim::components::Position;
use crate::sim::fog::FogState;
use crate::sim::map::Map;
use crate::sim::World;

/// Renders the shared Export Zone and its encompassing Armistice Zone in 3D.
///
/// Both zones remain visible through black (Unexplored) and grey (Explored) Fog of War
/// using a radar-style glowing overlay, switching seamlessly to full physical pad/beacon
/// geometry wherever the local player has direct vision.
pub fn draw_export_zone(d3: &mut impl RaylibDraw3D, world: &World) {
    let Some(zone) = world.export_zone else {
        return;
    };
    let map = &world.map;
    let center = zone.center;

    // 1. Outer Armistice Zone perimeter ring (solid cyan-white in sight, dashed radar-cyan in fog)
    draw_fog_aware_ring(
        d3,
        world,
        center,
        zone.armistice_radius,
        72,
        Color::new(125, 228, 255, 240),
        Color::new(76, 196, 245, 235),
        true,
    );

    // 8 perimeter boundary beacons around the Armistice Zone
    const BEACONS: usize = 8;
    for i in 0..BEACONS {
        let angle = (i as f32 / BEACONS as f32) * std::f32::consts::TAU;
        let bx = (center.x + angle.cos() * zone.armistice_radius).clamp(map.min_x(), map.max_x());
        let bz = (center.z + angle.sin() * zone.armistice_radius).clamp(map.min_z(), map.max_z());
        let by = map.height_at(bx, bz);
        let vis = world.fog.state_at(LOCAL_PLAYER, map, Position { x: bx, z: bz })
            == FogState::Visible;
        if vis {
            // Physical low truce bollard with glowing cyan cap
            d3.draw_cube(Vector3::new(bx, by + 0.16, bz), 0.22, 0.32, 0.22, Color::new(115, 128, 142, 255));
            d3.draw_cube(Vector3::new(bx, by + 0.36, bz), 0.28, 0.12, 0.28, Color::new(125, 228, 255, 255));
        } else {
            // Radar-style flat glowing cyan marker through Fog of War
            let pos = Vector3::new(bx, by + 0.14, bz);
            d3.draw_cube(pos, 0.36, 0.12, 0.36, Color::new(62, 185, 235, 220));
            d3.draw_cube_wires(pos, 0.40, 0.14, 0.40, Color::new(150, 235, 255, 255));
        }
    }

    // 2. Inner Export Zone concentric gold/amber perimeter rings (always visible through fog)
    let export_vis_color = Color::new(248, 198, 52, 250);
    let export_fog_color = Color::new(235, 174, 34, 235);
    draw_fog_aware_ring(
        d3,
        world,
        center,
        zone.export_radius,
        48,
        export_vis_color,
        export_fog_color,
        false,
    );
    if zone.export_radius > 0.6 {
        draw_fog_aware_ring(
            d3,
            world,
            center,
            zone.export_radius - 0.35,
            48,
            Color::new(225, 165, 36, 210),
            Color::new(195, 138, 24, 195),
            false,
        );
    }

    // 3. Export Pad surface / radar-style center marker
    let cy = map.height_at(center.x, center.z);
    let center_visible =
        world.fog.state_at(LOCAL_PLAYER, map, center) == FogState::Visible;
    let diamond_r = (zone.export_radius * 0.58).max(0.8);

    if center_visible {
        // Flat concrete/steel loading pad flush with terrain so units drive cleanly across it
        let pad_side = zone.export_radius * 1.25;
        let pad_pos = Vector3::new(center.x, cy + 0.03, center.z);
        d3.draw_cube(pad_pos, pad_side, 0.06, pad_side, Color::new(64, 70, 80, 255));
        d3.draw_cube_wires(pad_pos, pad_side + 0.02, 0.07, pad_side + 0.02, export_vis_color);

        // Four low corner trade beacons around the pad perimeter
        let d = zone.export_radius * 0.65;
        for (sx, sz) in [(-d, -d), (d, -d), (d, d), (-d, d)] {
            let px = center.x + sx;
            let pz = center.z + sz;
            let py = map.height_at(px, pz);
            d3.draw_cube(Vector3::new(px, py + 0.14, pz), 0.24, 0.28, 0.24, Color::new(98, 106, 118, 255));
            d3.draw_cube(Vector3::new(px, py + 0.32, pz), 0.28, 0.12, 0.28, export_vis_color);
        }

        // Amber center diamond & cross markings on the pad
        draw_ground_diamond(d3, map, center, diamond_r, 0.09, export_vis_color);
        draw_ground_cross(d3, map, center, diamond_r * 0.55, 0.09, Color::new(255, 224, 110, 240));
    } else {
        // Radar-style glowing amber Export Zone marker visible through black/grey Fog of War
        let blip_size = (zone.export_radius * 0.52).clamp(1.1, 1.8);
        let blip_pos = Vector3::new(center.x, cy + 0.14, center.z);
        d3.draw_cube(blip_pos, blip_size, 0.12, blip_size, Color::new(230, 166, 30, 220));
        d3.draw_cube_wires(
            blip_pos,
            blip_size + 0.06,
            0.14,
            blip_size + 0.06,
            Color::new(255, 224, 118, 255),
        );
        draw_ground_diamond(d3, map, center, diamond_r, 0.13, Color::new(255, 212, 90, 235));
    }
}

fn draw_fog_aware_ring(
    d3: &mut impl RaylibDraw3D,
    world: &World,
    center: Position,
    radius: f32,
    segments: usize,
    visible_color: Color,
    fog_color: Color,
    dashed_in_fog: bool,
) {
    let map = &world.map;
    let min_x = map.min_x();
    let max_x = map.max_x();
    let min_z = map.min_z();
    let max_z = map.max_z();

    for i in 0..segments {
        let a0 = (i as f32 / segments as f32) * std::f32::consts::TAU;
        let a1 = ((i + 1) as f32 / segments as f32) * std::f32::consts::TAU;
        let x0 = (center.x + a0.cos() * radius).clamp(min_x, max_x);
        let z0 = (center.z + a0.sin() * radius).clamp(min_z, max_z);
        let x1 = (center.x + a1.cos() * radius).clamp(min_x, max_x);
        let z1 = (center.z + a1.sin() * radius).clamp(min_z, max_z);
        let mid = Position { x: 0.5 * (x0 + x1), z: 0.5 * (z0 + z1) };
        let vis = world.fog.state_at(LOCAL_PLAYER, map, mid) == FogState::Visible;
        if !vis && dashed_in_fog && i % 3 == 2 {
            continue;
        }
        let y_off = if vis { 0.09 } else { 0.12 };
        let color = if vis { visible_color } else { fog_color };
        let y0 = map.height_at(x0, z0) + y_off;
        let y1 = map.height_at(x1, z1) + y_off;
        d3.draw_line_3D(Vector3::new(x0, y0, z0), Vector3::new(x1, y1, z1), color);
    }
}

fn draw_ground_diamond(
    d3: &mut impl RaylibDraw3D,
    map: &Map,
    center: Position,
    r: f32,
    y_off: f32,
    color: Color,
) {
    let n = Vector3::new(center.x, map.height_at(center.x, center.z - r) + y_off, center.z - r);
    let e = Vector3::new(center.x + r, map.height_at(center.x + r, center.z) + y_off, center.z);
    let s = Vector3::new(center.x, map.height_at(center.x, center.z + r) + y_off, center.z + r);
    let w = Vector3::new(center.x - r, map.height_at(center.x - r, center.z) + y_off, center.z);
    d3.draw_line_3D(n, e, color);
    d3.draw_line_3D(e, s, color);
    d3.draw_line_3D(s, w, color);
    d3.draw_line_3D(w, n, color);
}

fn draw_ground_cross(
    d3: &mut impl RaylibDraw3D,
    map: &Map,
    center: Position,
    r: f32,
    y_off: f32,
    color: Color,
) {
    let n = Vector3::new(center.x, map.height_at(center.x, center.z - r) + y_off, center.z - r);
    let s = Vector3::new(center.x, map.height_at(center.x, center.z + r) + y_off, center.z + r);
    let e = Vector3::new(center.x + r, map.height_at(center.x + r, center.z) + y_off, center.z);
    let w = Vector3::new(center.x - r, map.height_at(center.x - r, center.z) + y_off, center.z);
    d3.draw_line_3D(n, s, color);
    d3.draw_line_3D(w, e, color);
}
