use sola_raylib::ffi;
use sola_raylib::prelude::*;

use crate::config::LOCAL_PLAYER;
use crate::sim::components::Position;
use crate::sim::export_zone::{HelicopterPhase, PICKUP_FLASH_TICKS};
use crate::sim::fog::FogState;
use crate::sim::map::Map;
use crate::sim::World;

/// Renders the shared Export Zone and its encompassing Armistice Zone in 3D.
///
/// Both zones remain visible through black (Unexplored) and grey (Explored) Fog of War
/// using a radar-style glowing overlay, switching seamlessly to full physical pad/beacon
/// geometry wherever the local player has direct vision.
pub fn draw_export_zone(d3: &mut impl RaylibDraw3D, world: &World) {
    for &zone in &world.export_zones {
        draw_single_export_zone(d3, world, zone);
    }
}

fn draw_single_export_zone(
    d3: &mut impl RaylibDraw3D,
    world: &World,
    zone: crate::sim::export_zone::ExportZone,
) {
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

    // 4. Golden pickup confirmation pulse ring right after the cargo helicopter collects units
    if world.cargo_helicopter.pickup_flash_ticks > 0 {
        let frac = world.cargo_helicopter.pickup_flash_ticks as f32 / PICKUP_FLASH_TICKS as f32;
        let expand = 1.0 - frac;
        let pulse_r = zone.export_radius * (0.4 + 0.85 * expand);
        let alpha_u8 = (frac * 245.0).round().clamp(0.0, 255.0) as u8;
        let pulse_color = Color::new(255, 236, 130, alpha_u8);
        draw_fog_aware_ring(d3, world, center, pulse_r, 48, pulse_color, pulse_color, false);
    }
}

/// Renders the heavy twin-rotor cargo helicopter that flies across the map every minute to
/// collect units inside the Export Zone. Renders full 3D aircraft geometry inside direct
/// vision and a glowing radar-style aircraft overlay while flying over Fog of War.
pub fn draw_cargo_helicopter(d3: &mut impl RaylibDraw3D, world: &World, alpha: f32) {
    let Some(heli) = world.cargo_helicopter.active else {
        return;
    };
    let map = &world.map;

    let hx = heli.prev_pos.x + (heli.pos.x - heli.prev_pos.x) * alpha;
    let hz = heli.prev_pos.z + (heli.pos.z - heli.prev_pos.z) * alpha;
    let hy = heli.prev_altitude + (heli.altitude - heli.prev_altitude) * alpha;
    let pitch_deg = heli.prev_pitch_deg + (heli.pitch_deg - heli.prev_pitch_deg) * alpha;
    let rotor_deg = (heli.prev_rotor_angle + (heli.rotor_angle - heli.prev_rotor_angle) * alpha)
        .to_degrees();

    let in_bounds = hx >= map.min_x() && hx <= map.max_x() && hz >= map.min_z() && hz <= map.max_z();
    let visible = in_bounds
        && world.fog.state_at(LOCAL_PLAYER, map, Position { x: hx, z: hz }) == FogState::Visible;

    if visible {
        let ground_y = map.height_at(hx, hz);
        let clearance = (hy - ground_y).max(0.0);

        // Ground shadow directly beneath the helicopter
        let shadow_scale = (1.0 - clearance * 0.03).clamp(0.65, 1.0);
        d3.draw_cube(
            Vector3::new(hx, ground_y + 0.05, hz),
            4.6 * shadow_scale,
            0.03,
            1.8 * shadow_scale,
            Color::new(12, 16, 22, 125),
        );

        // Subtle golden collection vertical guidelines while hovering over the Export Zone
        if matches!(heli.phase, HelicopterPhase::Hovering { .. }) {
            let beam_col = Color::new(255, 215, 80, 175);
            for (ox, oz) in [(-1.3, -1.3), (1.3, -1.3), (1.3, 1.3), (-1.3, 1.3)] {
                let bx = hx + ox;
                let bz = hz + oz;
                let by = map.height_at(bx, bz) + 0.08;
                d3.draw_line_3D(
                    Vector3::new(bx, by, bz),
                    Vector3::new(hx + ox * 0.35, hy - 0.55, hz + oz * 0.35),
                    beam_col,
                );
            }
        }

        draw_chinook_model(d3, Vector3::new(hx, hy, hz), pitch_deg, rotor_deg, heli.ramp_open());
    } else {
        // Radar-style glowing amber aircraft overlay through black/grey Fog of War
        draw_radar_helicopter(d3, Vector3::new(hx, hy, hz), pitch_deg, rotor_deg);
    }
}

fn draw_chinook_model(
    d3: &mut impl RaylibDraw3D,
    center: Vector3,
    pitch_deg: f32,
    rotor_deg: f32,
    ramp_open: f32,
) {
    let body_light = Color::new(180, 186, 192, 255);
    let body_mid = Color::new(136, 144, 152, 255);
    let hull_dark = Color::new(72, 80, 90, 255);
    let stripe_gold = Color::new(245, 190, 44, 255);
    let glass = Color::new(32, 48, 66, 255);
    let rotor_dark = Color::new(36, 40, 48, 255);

    unsafe {
        ffi::rlPushMatrix();
        ffi::rlTranslatef(center.x, center.y, center.z);
        ffi::rlRotatef(pitch_deg, 0.0, 0.0, 1.0);
    }

    // Main cargo fuselage & lower belly
    d3.draw_cube(Vector3::new(0.0, 0.06, 0.0), 4.4, 1.12, 1.50, body_light);
    d3.draw_cube(Vector3::new(-0.05, -0.42, 0.0), 4.1, 0.34, 1.54, hull_dark);
    // High-visibility gold export stripe along fuselage sides
    d3.draw_cube(Vector3::new(0.0, -0.04, 0.0), 4.44, 0.24, 1.56, stripe_gold);

    // Tapered cockpit nose (+X forward) & dark visor windshield
    d3.draw_cube(Vector3::new(2.38, -0.06, 0.0), 0.84, 0.88, 1.32, body_light);
    d3.draw_cube(Vector3::new(2.60, 0.12, 0.0), 0.54, 0.40, 1.22, glass);
    d3.draw_cube(Vector3::new(2.74, -0.22, 0.0), 0.34, 0.36, 1.12, hull_dark);

    // Left & right side fuel sponsons
    d3.draw_cube(Vector3::new(-0.10, -0.34, 0.92), 2.95, 0.42, 0.38, hull_dark);
    d3.draw_cube(Vector3::new(-0.10, -0.34, -0.92), 2.95, 0.42, 0.38, hull_dark);
    d3.draw_cube(Vector3::new(-0.10, -0.22, 1.08), 2.60, 0.10, 0.10, stripe_gold);
    d3.draw_cube(Vector3::new(-0.10, -0.22, -1.08), 2.60, 0.10, 0.10, stripe_gold);

    // Quad landing wheels under the sponsons
    for (wx, wz) in [(1.30, 0.78), (1.30, -0.78), (-1.45, 0.78), (-1.45, -0.78)] {
        d3.draw_cube(Vector3::new(wx, -0.68, wz), 0.32, 0.28, 0.22, rotor_dark);
    }

    // Rear cargo bay opening & hinged loading ramp (-X rear)
    d3.draw_cube(Vector3::new(-2.22, -0.08, 0.0), 0.16, 0.78, 1.08, Color::new(28, 32, 38, 255));
    let ramp_angle_deg = -15.0 + ramp_open * 50.0; // closed angled up, lowers open while loading
    unsafe {
        ffi::rlPushMatrix();
        ffi::rlTranslatef(-2.22, -0.44, 0.0);
        ffi::rlRotatef(ramp_angle_deg, 0.0, 0.0, 1.0);
    }
    d3.draw_cube(Vector3::new(-0.48, 0.0, 0.0), 0.96, 0.12, 1.06, body_mid);
    d3.draw_cube(Vector3::new(-0.88, 0.04, 0.0), 0.18, 0.08, 1.08, stripe_gold);
    unsafe {
        ffi::rlPopMatrix();
    }

    // Front rotor mast & tall Chinook rear pylon
    d3.draw_cube(Vector3::new(1.42, 0.78, 0.0), 0.68, 0.56, 0.60, body_mid);
    d3.draw_cube(Vector3::new(-1.76, 1.04, 0.0), 0.96, 1.12, 0.68, body_mid);
    d3.draw_cube(Vector3::new(-1.76, 1.24, 0.0), 1.00, 0.24, 0.72, stripe_gold);

    // Side twin turbine pods mounted near rear pylon
    d3.draw_cube(Vector3::new(-1.40, 0.56, 0.68), 1.15, 0.36, 0.36, hull_dark);
    d3.draw_cube(Vector3::new(-1.40, 0.56, -0.68), 1.15, 0.36, 0.36, hull_dark);

    // Front and rear counter-rotating 4-blade tandem rotors
    draw_rotor(d3, Vector3::new(1.42, 1.12, 0.0), rotor_deg, 4.4, rotor_dark, stripe_gold);
    draw_rotor(d3, Vector3::new(-1.76, 1.66, 0.0), -rotor_deg + 45.0, 4.4, rotor_dark, stripe_gold);

    unsafe {
        ffi::rlPopMatrix();
    }
}

fn draw_rotor(
    d3: &mut impl RaylibDraw3D,
    hub: Vector3,
    angle_deg: f32,
    diameter: f32,
    blade_color: Color,
    tip_color: Color,
) {
    unsafe {
        ffi::rlPushMatrix();
        ffi::rlTranslatef(hub.x, hub.y, hub.z);
        ffi::rlRotatef(angle_deg, 0.0, 1.0, 0.0);
    }
    // Rotor hub & crossed 4 blades
    d3.draw_cube(Vector3::zero(), 0.28, 0.16, 0.28, tip_color);
    d3.draw_cube(Vector3::zero(), diameter, 0.05, 0.16, blade_color);
    d3.draw_cube(Vector3::zero(), 0.16, 0.05, diameter, blade_color);
    // Gold tip markers for high-contrast motion visibility
    let tip = diameter * 0.47;
    d3.draw_cube(Vector3::new(tip, 0.0, 0.0), 0.28, 0.06, 0.17, tip_color);
    d3.draw_cube(Vector3::new(-tip, 0.0, 0.0), 0.28, 0.06, 0.17, tip_color);
    d3.draw_cube(Vector3::new(0.0, 0.0, tip), 0.17, 0.06, 0.28, tip_color);
    d3.draw_cube(Vector3::new(0.0, 0.0, -tip), 0.17, 0.06, 0.28, tip_color);
    unsafe {
        ffi::rlPopMatrix();
    }
}

fn draw_radar_helicopter(
    d3: &mut impl RaylibDraw3D,
    center: Vector3,
    pitch_deg: f32,
    rotor_deg: f32,
) {
    let fill = Color::new(235, 174, 34, 220);
    let wire = Color::new(255, 228, 125, 255);

    unsafe {
        ffi::rlPushMatrix();
        ffi::rlTranslatef(center.x, center.y, center.z);
        ffi::rlRotatef(pitch_deg, 0.0, 0.0, 1.0);
    }

    d3.draw_cube(Vector3::zero(), 4.2, 0.30, 1.30, fill);
    d3.draw_cube_wires(Vector3::zero(), 4.28, 0.34, 1.38, wire);
    draw_rotor(d3, Vector3::new(1.35, 0.35, 0.0), rotor_deg, 3.8, wire, wire);
    draw_rotor(d3, Vector3::new(-1.55, 0.45, 0.0), -rotor_deg + 45.0, 3.8, wire, wire);

    unsafe {
        ffi::rlPopMatrix();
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
