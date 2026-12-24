use std::collections::HashMap;

use sola_raylib::ffi;
use sola_raylib::prelude::*;

use crate::sim::components::Facing;
use crate::sim::defs::UnitKind;
use crate::sim::ecs::Entity;
use crate::sim::World;

const LIGHT_TANK_PATH: &str = "assets/Light Tank_blocky.glb";
const HEAVY_TANK_PATH: &str = "assets/Heavy Tank_blocky.glb";
const ARTILLERY_PATH: &str = "assets/Artillery_blocky.glb";
const ROCKET_LAUNCHER_PATH: &str = "assets/Rocket Launcher_blocky.glb";
const SOLDIER_PATH: &str = "assets/Soldier_blocky.glb";
const SCOUT_PATH: &str = "assets/Scout_blocky.glb";
const TRANSPORTER_PATH: &str = "assets/Transporter_blocky.glb";

/// Uniform scale applied to `assets/Light Tank_blocky.glb` (matches Heavy Tank's 0.30 voxel scale
/// so hull width ~0.71 world units aligns with `UnitKind::LightTank`'s `0.45` collision radius).
pub const LIGHT_TANK_SCALE: f32 = 0.30;

/// Uniform scale applied to `assets/Heavy Tank_blocky.glb` so its hull width (~1.05 world units)
/// matches `UnitKind::HeavyTank`'s `0.5` collision radius and stands imposingly above lighter vehicles.
pub const HEAVY_TANK_SCALE: f32 = 0.30;

/// Uniform scale applied to `assets/Artillery_blocky.glb` so its hull width (~1.02 world units)
/// matches `UnitKind::Artillery`'s `0.5` collision radius and deployed outriggers span ~1.32 units.
pub const ARTILLERY_SCALE: f32 = 0.22;

/// Uniform scale applied to `assets/Rocket Launcher_blocky.glb` so its 6-wheel truck width (~0.82
/// world units) fits `UnitKind::RocketLauncher`'s `0.45` collision radius cleanly.
pub const ROCKET_LAUNCHER_SCALE: f32 = 0.28;

/// Uniform scale applied to `assets/Soldier_blocky.glb` so standing height (~0.53 world units)
/// reads as infantry-sized next to tanks and trucks while staying crisp at low resolution.
pub const SOLDIER_SCALE: f32 = 0.27;

/// Uniform scale applied to `assets/Scout_blocky.glb` so the armored Humvee jeep (~0.67 wide,
/// ~1.02 long, ~0.42 roof / ~0.64 mounted gunner) fits `UnitKind::Scout`'s `0.35` collision radius
/// and reads as a nimble 4x4 lighter than the Light Tank.
pub const SCOUT_SCALE: f32 = 0.25;

/// Uniform scale applied to `assets/Transporter_blocky.glb` so the 8x8 armored troop carrier
/// (~0.80 wide, ~1.40 long, ~0.68 roof / ~0.82 antenna) fits `UnitKind::Transporter`'s `0.5`
/// collision radius cleanly while reading as a chunky 12-soldier wheeled APC.
pub const TRANSPORTER_SCALE: f32 = 0.28;

/// Directional-lit vertex shader for 3D unit models.
/// Transforms normals into world space via `matModel` so lighting stays aligned with the terrain
/// sun as units rotate.
const UNIT_MODEL_VERTEX_SHADER: &str = r#"#version 330

in vec3 vertexPosition;
in vec3 vertexNormal;
in vec4 vertexColor;

uniform mat4 mvp;
uniform mat4 matModel;

out vec3 fragNormal;
out vec4 fragColor;

void main() {
    fragNormal = normalize(mat3(matModel) * vertexNormal);
    fragColor = vertexColor;
    gl_Position = mvp * vec4(vertexPosition, 1.0);
}
"#;

/// Directional-lit fragment shader matching the terrain sun direction `(-0.55, 0.72, -0.42)`
/// with hemisphere sky/ground ambient so bevels, tracks, skirts, and turret geometry read crisply
/// at the game's low-res pixel-art target resolution.
const UNIT_MODEL_FRAGMENT_SHADER: &str = r#"#version 330

in vec3 fragNormal;
in vec4 fragColor;

uniform vec4 colDiffuse;

out vec4 finalColor;

void main() {
    vec3 n = normalize(fragNormal);
    vec3 sunDir = normalize(vec3(-0.55, 0.72, -0.42));
    float ndotl = max(dot(n, sunDir), 0.0);
    float hemi = 0.5 + 0.5 * n.y;
    float shade = 0.36 + 0.18 * hemi + 0.54 * ndotl;

    vec4 base = fragColor * colDiffuse;
    finalColor = vec4(clamp(base.rgb * shade, 0.0, 1.0), base.a);
}
"#;

/// CPU-side indexed triangle mesh batch (Raylib-free so it can be unit-tested headless).
/// Always stays within `u16::MAX` vertices to match Raylib's `u16` index buffer.
#[derive(Debug, Default)]
pub struct MeshBatch {
    pub vertices: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u16>,
}

/// CPU geometry split into four material roles so team/selection tinting applies cleanly
/// to armor while mechanical details and emissive lights retain their own material palette.
#[derive(Debug, Default)]
pub struct MeshBuckets {
    pub primary_armor: Vec<MeshBatch>,
    pub secondary_armor: Vec<MeshBatch>,
    pub fixed_details: Vec<MeshBatch>,
    pub emissive: Vec<MeshBatch>,
}

impl MeshBuckets {
    fn all_batches(&self) -> impl Iterator<Item = &MeshBatch> {
        self.primary_armor
            .iter()
            .chain(&self.secondary_armor)
            .chain(&self.fixed_details)
            .chain(&self.emissive)
    }

    fn all_batches_mut(&mut self) -> impl Iterator<Item = &mut MeshBatch> {
        self.primary_armor
            .iter_mut()
            .chain(&mut self.secondary_armor)
            .chain(&mut self.fixed_details)
            .chain(&mut self.emissive)
    }

    fn push(
        &mut self,
        bucket: MaterialBucket,
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        indices: &[u32],
        color: [u8; 4],
    ) {
        let target = match bucket {
            MaterialBucket::PrimaryArmor => &mut self.primary_armor,
            MaterialBucket::SecondaryArmor => &mut self.secondary_armor,
            MaterialBucket::FixedDetails => &mut self.fixed_details,
            MaterialBucket::Emissive => &mut self.emissive,
        };
        push_primitive(target, positions, normals, indices, color);
    }
}

/// Parsed and scaled CPU geometry for the Heavy Tank.
#[derive(Debug)]
pub struct HeavyTankMeshSet {
    pub primary_armor: Vec<MeshBatch>,
    pub secondary_armor: Vec<MeshBatch>,
    pub fixed_details: Vec<MeshBatch>,
    pub emissive: Vec<MeshBatch>,
    #[allow(dead_code)]
    pub bounds_min: [f32; 3],
    #[allow(dead_code)]
    pub bounds_max: [f32; 3],
    #[allow(dead_code)]
    pub muzzle_pos: Option<[f32; 3]>,
}

/// CPU geometry + keyframed pivot transform tracks for one articulated part (e.g. spade, side jack,
/// travel lock, elevating gun cradle, or telescoping barrel). Vertices live in scaled pivot-local space.
#[derive(Debug)]
pub struct ArticulatedPartData {
    #[allow(dead_code)]
    pub name: String,
    pub parent: Option<usize>,
    pub base_translation: [f32; 3],
    pub base_rotation: [f32; 4],
    pub rotation_keys: Vec<(f32, [f32; 4])>,
    pub translation_keys: Vec<(f32, [f32; 3])>,
    pub meshes: MeshBuckets,
}

/// Parsed and scaled CPU geometry for the Artillery unit (static hull/tracks/turret plus
/// keyframed anchor-mechanism and barrel-elevation parts driven by `deploy_progress`).
#[derive(Debug)]
pub struct ArtilleryMeshSet {
    pub base: MeshBuckets,
    pub parts: Vec<ArticulatedPartData>,
    #[allow(dead_code)]
    pub deployed_muzzle_pos: Option<[f32; 3]>,
}

/// Parsed and scaled CPU geometry for the Rocket Launcher truck (static chassis/cab/axles/pod
/// plus 12 individual rocket meshes ordered `Rocket_01..=Rocket_12` toggled by live ammo count).
#[derive(Debug)]
pub struct RocketLauncherMeshSet {
    pub base: MeshBuckets,
    pub rockets: Vec<MeshBuckets>,
    #[allow(dead_code)]
    pub bounds_min: [f32; 3],
    #[allow(dead_code)]
    pub bounds_max: [f32; 3],
}

/// Animation pose state for rendering a Soldier (`Idle`, `Running` loop, or `Shooting` burst).
#[derive(Clone, Copy, Debug)]
pub enum SoldierAnimState {
    Idle,
    Running { phase: f32 },
    Shooting { progress: f32 },
}

/// Per-clip TRS keyframe curves for one Soldier joint (normalized onto `0.0..=1.0`).
#[derive(Clone, Debug, Default)]
pub struct SoldierClipTracks {
    pub translation_keys: Vec<(f32, [f32; 3])>,
    pub rotation_keys: Vec<(f32, [f32; 4])>,
    pub scale_keys: Vec<(f32, [f32; 3])>,
}

/// Hierarchical CPU geometry + run/idle/shoot animation tracks for one Soldier joint.
#[derive(Debug)]
pub struct SoldierPartData {
    #[allow(dead_code)]
    pub name: String,
    pub parent: Option<usize>,
    pub base_translation: [f32; 3],
    pub base_rotation: [f32; 4],
    pub base_scale: [f32; 3],
    pub run: SoldierClipTracks,
    pub idle_translation: [f32; 3],
    pub idle_rotation: [f32; 4],
    pub idle_scale: [f32; 3],
    pub shoot: SoldierClipTracks,
    pub meshes: MeshBuckets,
}

/// Parsed and scaled CPU geometry + run/idle/shoot clips for `Soldier_blocky.glb`.
#[derive(Debug)]
pub struct SoldierMeshSet {
    pub base: MeshBuckets,
    pub parts: Vec<SoldierPartData>,
}

/// Animation state for rendering the Armored Scout Jeep (spinning axles, roof MG turret aim,
/// empty vs. mounted roof gunner transition, and firing recoil + emissive muzzle flash).
#[derive(Clone, Copy, Debug)]
pub struct ScoutAnimState {
    /// Wheel spin angle in radians around local `+X` (rolls forward with distance traveled).
    pub wheel_angle: f32,
    /// Roof MG turret yaw relative to the jeep chassis in radians around `+Y`.
    pub turret_yaw: f32,
    /// Roof gunner mount progress (`0.0` = empty recessed hatch, `1.0` = gunner mounted on MG).
    pub mount_progress: f32,
    /// Shot burst progress (`Some(0.0..=1.0)` during firing recoil + muzzle flash, `None` when idle).
    pub shoot_progress: Option<f32>,
}

impl ScoutAnimState {
    pub const EMPTY: Self = Self {
        wheel_angle: 0.0,
        turret_yaw: 0.0,
        mount_progress: 0.0,
        shoot_progress: None,
    };

    /// Posed portrait showcase: gunner mounted on the roof .50-cal with slight turret angle.
    pub const PORTRAIT: Self = Self {
        wheel_angle: 0.0,
        turret_yaw: -0.25,
        mount_progress: 1.0,
        shoot_progress: None,
    };
}

/// Parsed and scaled CPU geometry + animation curves for `Scout_blocky.glb`.
#[derive(Debug)]
pub struct ScoutMeshSet {
    pub body: MeshBuckets,
    pub front_axle_pivot: [f32; 3],
    pub front_axle: MeshBuckets,
    pub rear_axle_pivot: [f32; 3],
    pub rear_axle: MeshBuckets,
    pub wheel_radius: f32,
    pub turret_pivot: [f32; 3],
    pub turret: MeshBuckets,
    pub turret_recoil_keys: Vec<(f32, f32)>,
    pub gunner_base_translation: [f32; 3],
    pub gunner_mount_translation_keys: Vec<(f32, [f32; 3])>,
    pub gunner_mount_scale_keys: Vec<(f32, [f32; 3])>,
    pub gunner: MeshBuckets,
    pub muzzle_flash_pivot: [f32; 3],
    pub muzzle_flash_scale_keys: Vec<(f32, [f32; 3])>,
    pub muzzle_flash: MeshBuckets,
}

/// CPU geometry + axle pivot point (scaled, ground-aligned) for one spinning axle of the 8x8 Transporter.
#[derive(Debug)]
pub struct TransporterAxleData {
    #[allow(dead_code)]
    pub name: String,
    pub pivot: [f32; 3],
    pub meshes: MeshBuckets,
}

/// Parsed and scaled CPU geometry for `Transporter_blocky.glb` (armored 8x8 troop hull + 4 spinning axles).
#[derive(Debug)]
pub struct TransporterMeshSet {
    pub body: MeshBuckets,
    pub axles: Vec<TransporterAxleData>,
    pub wheel_radius: f32,
    #[allow(dead_code)]
    pub bounds_min: [f32; 3],
    #[allow(dead_code)]
    pub bounds_max: [f32; 3],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MaterialBucket {
    PrimaryArmor,
    SecondaryArmor,
    FixedDetails,
    Emissive,
}

fn linear_to_srgb_u8(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

fn classify_material(name: &str, base_color: Option<[f32; 4]>, emissive: Option<[f32; 3]>) -> (MaterialBucket, [u8; 4]) {
    match name {
        // 4-tone pixel-art armor ramp preserves baked voxel contrast under team/selection tint
        "Pix_olive_hi" => (MaterialBucket::PrimaryArmor, [255, 255, 255, 255]),
        "Pix_olive_mid" => (MaterialBucket::PrimaryArmor, [216, 216, 216, 255]),
        "Pix_olive_dark" => (MaterialBucket::PrimaryArmor, [164, 164, 164, 255]),
        "Pix_olive_deep" => (MaterialBucket::PrimaryArmor, [116, 116, 116, 255]),
        "Pix_lamp_glow" => (MaterialBucket::Emissive, [255, 219, 92, 255]),
        "Pix_visor_cyan" => (MaterialBucket::Emissive, [83, 249, 255, 255]),
        "Pix_beacon_amber" => (MaterialBucket::Emissive, [255, 112, 32, 255]),
        "Pix_red_glow" => (MaterialBucket::Emissive, [255, 48, 34, 255]),
        // Legacy retro material names kept for compatibility
        "Mat_Retro_Armor_Olive" => (MaterialBucket::PrimaryArmor, [255, 255, 255, 255]),
        "Mat_Retro_Armor_DarkOlive" => (MaterialBucket::SecondaryArmor, [255, 255, 255, 255]),
        "Mat_Retro_Headlight" => (MaterialBucket::Emissive, [255, 214, 112, 255]),
        "Mat_Retro_Optics" => (MaterialBucket::Emissive, [72, 206, 218, 255]),
        _ => {
            if let Some(em) = emissive {
                let peak = em[0].max(em[1]).max(em[2]);
                if peak > 0.05 {
                    let scale = if peak < 0.75 { 0.85 / peak } else { 1.0 };
                    return (
                        MaterialBucket::Emissive,
                        [
                            linear_to_srgb_u8(em[0] * scale),
                            linear_to_srgb_u8(em[1] * scale),
                            linear_to_srgb_u8(em[2] * scale),
                            255,
                        ],
                    );
                }
            }
            if let Some(bc) = base_color {
                return (
                    MaterialBucket::FixedDetails,
                    [
                        linear_to_srgb_u8(bc[0]),
                        linear_to_srgb_u8(bc[1]),
                        linear_to_srgb_u8(bc[2]),
                        (bc[3] * 255.0).round().clamp(0.0, 255.0) as u8,
                    ],
                );
            }
            let color = match name {
                "Pix_steel_hi" => [150, 158, 170, 255],
                "Pix_steel_mid" => [102, 108, 118, 255],
                "Pix_steel_dark" => [62, 66, 74, 255],
                "Pix_chrome" => [199, 209, 219, 255],
                "Pix_brass_shell" => [235, 173, 57, 255],
                "Pix_track_a" => [76, 80, 86, 255],
                "Pix_track_b" => [48, 52, 58, 255],
                "Pix_rubber" | "Mat_Retro_Rubber" => [36, 38, 42, 255],
                "Pix_void_black" | "Mat_Retro_Void" => [18, 20, 24, 255],
                "Pix_rust_hi" => [168, 98, 60, 255],
                "Pix_rust_dark" => [112, 62, 40, 255],
                "Pix_wood_hi" => [168, 122, 74, 255],
                "Pix_wood_dark" => [116, 82, 48, 255],
                "Pix_canvas" => [184, 172, 136, 255],
                "Pix_cream" => [238, 228, 200, 255],
                "Pix_red_mid" => [206, 56, 46, 255],
                "Pix_hazard_yel" => [240, 194, 42, 255],
                "Mat_Retro_Gunmetal" => [78, 84, 94, 255],
                "Mat_Retro_TrackSteel" => [62, 66, 72, 255],
                "Mat_Retro_ExhaustRust" => [134, 80, 54, 255],
                "Mat_Retro_Wood" => [144, 104, 64, 255],
                "Mat_Retro_Canvas" => [178, 166, 132, 255],
                "Mat_Retro_Cream" => [236, 226, 198, 255],
                "Mat_Retro_Vermilion" => [204, 58, 46, 255],
                _ => [180, 184, 190, 255],
            };
            (MaterialBucket::FixedDetails, color)
        }
    }
}

fn push_primitive(
    batches: &mut Vec<MeshBatch>,
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    indices: &[u32],
    color: [u8; 4],
) {
    if positions.is_empty() || indices.is_empty() {
        return;
    }
    let needs_new = batches
        .last()
        .map_or(true, |b| b.vertices.len() + positions.len() > u16::MAX as usize);
    if needs_new {
        batches.push(MeshBatch::default());
    }
    let batch = batches.last_mut().unwrap();
    let base = batch.vertices.len() as u32;
    batch.vertices.extend_from_slice(positions);
    batch.normals.extend_from_slice(normals);
    batch.colors.resize(batch.vertices.len(), color);
    batch.indices.extend(indices.iter().map(|&idx| (base + idx) as u16));
}

/// Parses a static tank GLB (e.g. Heavy Tank or Light Tank) into scaled, ground-aligned,
/// turret-straightened mesh batches, automatically skipping any diorama staging nodes.
fn parse_static_unit_glb(
    bytes: &[u8],
    preferred_root: &str,
    scale: f32,
    gun_node_names: &[&str],
) -> Result<HeavyTankMeshSet, String> {
    let (root, bin) = unpack_glb(bytes)?;
    let nodes = root.get("nodes").and_then(Json::as_arr).ok_or("GLB missing nodes")?;
    let meshes = root.get("meshes").and_then(Json::as_arr).ok_or("GLB missing meshes")?;
    let accessors = root
        .get("accessors")
        .and_then(Json::as_arr)
        .ok_or("GLB missing accessors")?;
    let buffer_views = root
        .get("bufferViews")
        .and_then(Json::as_arr)
        .ok_or("GLB missing bufferViews")?;
    let materials = root
        .get("materials")
        .and_then(Json::as_arr)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let root_indices: Vec<usize> = if let Some(idx) = nodes
        .iter()
        .position(|n| n.get("name").and_then(Json::as_str) == Some(preferred_root))
    {
        vec![idx]
    } else {
        scene_non_diorama_roots(&root, nodes)?
    };

    let mut buckets = MeshBuckets::default();
    let mut cannon_points: Vec<[f32; 3]> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn visit_node(
        node_idx: usize,
        parent: Mat4,
        nodes: &[Json],
        meshes: &[Json],
        accessors: &[Json],
        buffer_views: &[Json],
        materials: &[Json],
        bin: &[u8],
        gun_node_names: &[&str],
        buckets: &mut MeshBuckets,
        cannon_points: &mut Vec<[f32; 3]>,
    ) -> Result<(), String> {
        let node = nodes.get(node_idx).ok_or("node index out of bounds")?;
        let name = node.get("name").and_then(Json::as_str).unwrap_or("");
        if name.to_ascii_lowercase().contains("diorama") {
            return Ok(());
        }

        // Straighten any diorama pose yaw baked onto `Turret_Pivot` so the main gun points
        // straight ahead along local `+Z` to match unit facing and projectile launches.
        let zero_rotation = name == "Turret_Pivot";
        let world = mat4_mul(parent, node_transform(node, zero_rotation));
        let normal_mat = normal_matrix_3x3(world);

        if let Some(mesh_idx) = node.get("mesh").and_then(Json::as_usize) {
            let record_gun = gun_node_names.contains(&name);
            append_mesh_to_buckets(
                meshes,
                mesh_idx,
                world,
                normal_mat,
                accessors,
                buffer_views,
                materials,
                bin,
                buckets,
                if record_gun { Some(cannon_points) } else { None },
            )?;
        }

        if let Some(children) = node.get("children").and_then(Json::as_arr) {
            for child in children {
                if let Some(child_idx) = child.as_usize() {
                    visit_node(
                        child_idx,
                        world,
                        nodes,
                        meshes,
                        accessors,
                        buffer_views,
                        materials,
                        bin,
                        gun_node_names,
                        buckets,
                        cannon_points,
                    )?;
                }
            }
        }
        Ok(())
    }

    for ri in root_indices {
        visit_node(
            ri,
            MAT4_IDENTITY,
            nodes,
            meshes,
            accessors,
            buffer_views,
            materials,
            bin,
            gun_node_names,
            &mut buckets,
            &mut cannon_points,
        )?;
    }

    // Compute raw vertical minimum so tracks sit flush on Y = 0, then scale uniformly.
    let mut raw_min_y = f32::INFINITY;
    for batch in buckets.all_batches() {
        for v in &batch.vertices {
            raw_min_y = raw_min_y.min(v[1]);
        }
    }
    if !raw_min_y.is_finite() {
        return Err(format!("{preferred_root} GLB produced no vertices"));
    }

    let mut bounds_min = [f32::INFINITY; 3];
    let mut bounds_max = [f32::NEG_INFINITY; 3];
    for batch in buckets.all_batches_mut() {
        for v in &mut batch.vertices {
            v[0] *= scale;
            v[1] = (v[1] - raw_min_y) * scale;
            v[2] *= scale;
            for axis in 0..3 {
                bounds_min[axis] = bounds_min[axis].min(v[axis]);
                bounds_max[axis] = bounds_max[axis].max(v[axis]);
            }
        }
    }

    let muzzle_pos = if !cannon_points.is_empty() {
        let max_z = cannon_points
            .iter()
            .map(|p| p[2])
            .fold(f32::NEG_INFINITY, f32::max);
        let mut sum = [0.0_f64; 3];
        let mut count = 0usize;
        for &p in &cannon_points {
            if p[2] >= max_z - 0.08 {
                sum[0] += p[0] as f64;
                sum[1] += p[1] as f64;
                sum[2] += p[2] as f64;
                count += 1;
            }
        }
        let inv = 1.0 / count.max(1) as f64;
        Some([
            (sum[0] * inv) as f32 * scale,
            ((sum[1] * inv) as f32 - raw_min_y) * scale,
            (sum[2] * inv) as f32 * scale,
        ])
    } else {
        None
    };

    Ok(HeavyTankMeshSet {
        primary_armor: buckets.primary_armor,
        secondary_armor: buckets.secondary_armor,
        fixed_details: buckets.fixed_details,
        emissive: buckets.emissive,
        bounds_min,
        bounds_max,
        muzzle_pos,
    })
}

/// Parses `Heavy Tank_blocky.glb` into scaled, ground-aligned, turret-straightened mesh batches.
pub fn parse_heavy_tank_glb(bytes: &[u8]) -> Result<HeavyTankMeshSet, String> {
    parse_static_unit_glb(
        bytes,
        "HeavyTank_Root",
        HEAVY_TANK_SCALE,
        &["Gun_BoreVoid", "Voxel_MainCannon"],
    )
}

/// Parses `Light Tank_blocky.glb` into scaled, ground-aligned, turret-straightened mesh batches.
pub fn parse_light_tank_glb(bytes: &[u8]) -> Result<HeavyTankMeshSet, String> {
    parse_static_unit_glb(
        bytes,
        "LightTank_Root",
        LIGHT_TANK_SCALE,
        &["LightTank_MainGun"],
    )
}

/// Parses `Transporter_blocky.glb` into a ground-aligned armored 8x8 body plus 4 spinning wheel
/// axles (`Transporter_Axle_1..=4`) stored in axle-pivot-local coordinates.
pub fn parse_transporter_glb(bytes: &[u8]) -> Result<TransporterMeshSet, String> {
    let (root, bin) = unpack_glb(bytes)?;
    let nodes = root.get("nodes").and_then(Json::as_arr).ok_or("GLB missing nodes")?;
    let meshes = root.get("meshes").and_then(Json::as_arr).ok_or("GLB missing meshes")?;
    let accessors = root
        .get("accessors")
        .and_then(Json::as_arr)
        .ok_or("GLB missing accessors")?;
    let buffer_views = root
        .get("bufferViews")
        .and_then(Json::as_arr)
        .ok_or("GLB missing bufferViews")?;
    let materials = root
        .get("materials")
        .and_then(Json::as_arr)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let root_indices: Vec<usize> = if let Some(idx) = nodes
        .iter()
        .position(|n| n.get("name").and_then(Json::as_str) == Some("Transporter_Root"))
    {
        vec![idx]
    } else {
        scene_non_diorama_roots(&root, nodes)?
    };

    struct Collector {
        body: MeshBuckets,
        axles: Vec<TransporterAxleData>,
    }
    let mut col = Collector {
        body: MeshBuckets::default(),
        axles: Vec::new(),
    };

    #[allow(clippy::too_many_arguments)]
    fn visit_node(
        node_idx: usize,
        rel_mat: Mat4,
        axle_idx: Option<usize>,
        nodes: &[Json],
        meshes: &[Json],
        accessors: &[Json],
        buffer_views: &[Json],
        materials: &[Json],
        bin: &[u8],
        col: &mut Collector,
    ) -> Result<(), String> {
        let node = nodes.get(node_idx).ok_or("node index out of bounds")?;
        let name = node.get("name").and_then(Json::as_str).unwrap_or("");
        if name.to_ascii_lowercase().contains("diorama") {
            return Ok(());
        }

        let (next_axle, next_mat) = if axle_idx.is_none() && name.starts_with("Transporter_Axle_") {
            let m = mat4_mul(rel_mat, node_transform(node, false));
            let pivot = [m[0][3], m[1][3], m[2][3]];
            let idx = col.axles.len();
            col.axles.push(TransporterAxleData {
                name: name.to_string(),
                pivot,
                meshes: MeshBuckets::default(),
            });
            (Some(idx), MAT4_IDENTITY)
        } else {
            (axle_idx, mat4_mul(rel_mat, node_transform(node, false)))
        };

        let normal_mat = normal_matrix_3x3(next_mat);
        if let Some(mesh_idx) = node.get("mesh").and_then(Json::as_usize) {
            let target = match next_axle {
                Some(i) => &mut col.axles[i].meshes,
                None => &mut col.body,
            };
            append_mesh_to_buckets(
                meshes,
                mesh_idx,
                next_mat,
                normal_mat,
                accessors,
                buffer_views,
                materials,
                bin,
                target,
                None,
            )?;
        }

        if let Some(children) = node.get("children").and_then(Json::as_arr) {
            for child in children {
                if let Some(ci) = child.as_usize() {
                    visit_node(
                        ci,
                        next_mat,
                        next_axle,
                        nodes,
                        meshes,
                        accessors,
                        buffer_views,
                        materials,
                        bin,
                        col,
                    )?;
                }
            }
        }
        Ok(())
    }

    for ri in root_indices {
        visit_node(
            ri,
            MAT4_IDENTITY,
            None,
            nodes,
            meshes,
            accessors,
            buffer_views,
            materials,
            bin,
            &mut col,
        )?;
    }

    // Compute raw vertical minimum across body and all 4 axles so tires sit flush on Y = 0.
    let mut raw_min_y = f32::INFINITY;
    for batch in col.body.all_batches() {
        for v in &batch.vertices {
            raw_min_y = raw_min_y.min(v[1]);
        }
    }
    for axle in &col.axles {
        for batch in axle.meshes.all_batches() {
            for v in &batch.vertices {
                raw_min_y = raw_min_y.min(axle.pivot[1] + v[1]);
            }
        }
    }
    if !raw_min_y.is_finite() {
        return Err("Transporter GLB produced no vertices".into());
    }

    let mut bounds_min = [f32::INFINITY; 3];
    let mut bounds_max = [f32::NEG_INFINITY; 3];
    let mut include_bound = |p: [f32; 3]| {
        for axis in 0..3 {
            bounds_min[axis] = bounds_min[axis].min(p[axis]);
            bounds_max[axis] = bounds_max[axis].max(p[axis]);
        }
    };

    for batch in col.body.all_batches_mut() {
        for v in &mut batch.vertices {
            v[0] *= TRANSPORTER_SCALE;
            v[1] = (v[1] - raw_min_y) * TRANSPORTER_SCALE;
            v[2] *= TRANSPORTER_SCALE;
            include_bound(*v);
        }
    }

    let mut wheel_radius = 0.12_f32;
    for axle in &mut col.axles {
        axle.pivot = [
            axle.pivot[0] * TRANSPORTER_SCALE,
            (axle.pivot[1] - raw_min_y) * TRANSPORTER_SCALE,
            axle.pivot[2] * TRANSPORTER_SCALE,
        ];
        if axle.pivot[1] > 0.02 {
            wheel_radius = axle.pivot[1];
        }
        for batch in axle.meshes.all_batches_mut() {
            for v in &mut batch.vertices {
                v[0] *= TRANSPORTER_SCALE;
                v[1] *= TRANSPORTER_SCALE;
                v[2] *= TRANSPORTER_SCALE;
                include_bound([
                    axle.pivot[0] + v[0],
                    axle.pivot[1] + v[1],
                    axle.pivot[2] + v[2],
                ]);
            }
        }
    }

    Ok(TransporterMeshSet {
        body: col.body,
        axles: col.axles,
        wheel_radius,
        bounds_min,
        bounds_max,
    })
}

/// Parses `Rocket Launcher_blocky.glb` into the static 6-wheel truck + 12-tube launcher pod plus
/// 12 individual rocket meshes (`Rocket_01..=Rocket_12`) so live ammo visibly depletes and refills.
pub fn parse_rocket_launcher_glb(bytes: &[u8]) -> Result<RocketLauncherMeshSet, String> {
    let (root, bin) = unpack_glb(bytes)?;
    let nodes = root.get("nodes").and_then(Json::as_arr).ok_or("GLB missing nodes")?;
    let meshes = root.get("meshes").and_then(Json::as_arr).ok_or("GLB missing meshes")?;
    let accessors = root
        .get("accessors")
        .and_then(Json::as_arr)
        .ok_or("GLB missing accessors")?;
    let buffer_views = root
        .get("bufferViews")
        .and_then(Json::as_arr)
        .ok_or("GLB missing bufferViews")?;
    let materials = root
        .get("materials")
        .and_then(Json::as_arr)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let root_indices: Vec<usize> = if let Some(idx) = nodes
        .iter()
        .position(|n| n.get("name").and_then(Json::as_str) == Some("RocketTruck_Root"))
    {
        vec![idx]
    } else {
        scene_non_diorama_roots(&root, nodes)?
    };

    let mut base = MeshBuckets::default();
    let mut named_rockets: Vec<(String, MeshBuckets)> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn visit_node(
        node_idx: usize,
        parent: Mat4,
        nodes: &[Json],
        meshes: &[Json],
        accessors: &[Json],
        buffer_views: &[Json],
        materials: &[Json],
        bin: &[u8],
        base: &mut MeshBuckets,
        named_rockets: &mut Vec<(String, MeshBuckets)>,
    ) -> Result<(), String> {
        let node = nodes.get(node_idx).ok_or("node index out of bounds")?;
        let name = node.get("name").and_then(Json::as_str).unwrap_or("");
        if name.to_ascii_lowercase().contains("diorama") {
            return Ok(());
        }

        // Straighten `Launcher_Yaw_Pivot` so the 12-tube pod points straight along `+Z`
        // while keeping `Launcher_Pitch_Pivot`'s `-28°` launch angle.
        let zero_rotation = name == "Launcher_Yaw_Pivot" || name == "Turret_Pivot";
        let world = mat4_mul(parent, node_transform(node, zero_rotation));
        let normal_mat = normal_matrix_3x3(world);

        if let Some(mesh_idx) = node.get("mesh").and_then(Json::as_usize) {
            if name.starts_with("Rocket_") {
                let mut rocket_buckets = MeshBuckets::default();
                append_mesh_to_buckets(
                    meshes,
                    mesh_idx,
                    world,
                    normal_mat,
                    accessors,
                    buffer_views,
                    materials,
                    bin,
                    &mut rocket_buckets,
                    None,
                )?;
                named_rockets.push((name.to_string(), rocket_buckets));
            } else {
                append_mesh_to_buckets(
                    meshes,
                    mesh_idx,
                    world,
                    normal_mat,
                    accessors,
                    buffer_views,
                    materials,
                    bin,
                    base,
                    None,
                )?;
            }
        }

        if let Some(children) = node.get("children").and_then(Json::as_arr) {
            for child in children {
                if let Some(ci) = child.as_usize() {
                    visit_node(
                        ci,
                        world,
                        nodes,
                        meshes,
                        accessors,
                        buffer_views,
                        materials,
                        bin,
                        base,
                        named_rockets,
                    )?;
                }
            }
        }
        Ok(())
    }

    for ri in root_indices {
        visit_node(
            ri,
            MAT4_IDENTITY,
            nodes,
            meshes,
            accessors,
            buffer_views,
            materials,
            bin,
            &mut base,
            &mut named_rockets,
        )?;
    }

    // Sort rockets deterministically (`Rocket_01`..=`Rocket_12`) so ammo depletes cleanly row by row.
    named_rockets.sort_by(|a, b| a.0.cmp(&b.0));
    let mut rockets: Vec<MeshBuckets> = named_rockets.into_iter().map(|(_, b)| b).collect();

    let mut raw_min_y = f32::INFINITY;
    for batch in base.all_batches() {
        for v in &batch.vertices {
            raw_min_y = raw_min_y.min(v[1]);
        }
    }
    if !raw_min_y.is_finite() {
        return Err("Rocket Launcher GLB produced no vertices".into());
    }

    let mut bounds_min = [f32::INFINITY; 3];
    let mut bounds_max = [f32::NEG_INFINITY; 3];
    for batch in base
        .all_batches_mut()
        .chain(rockets.iter_mut().flat_map(|r| r.all_batches_mut()))
    {
        for v in &mut batch.vertices {
            v[0] *= ROCKET_LAUNCHER_SCALE;
            v[1] = (v[1] - raw_min_y) * ROCKET_LAUNCHER_SCALE;
            v[2] *= ROCKET_LAUNCHER_SCALE;
            for axis in 0..3 {
                bounds_min[axis] = bounds_min[axis].min(v[axis]);
                bounds_max[axis] = bounds_max[axis].max(v[axis]);
            }
        }
    }

    Ok(RocketLauncherMeshSet {
        base,
        rockets,
        bounds_min,
        bounds_max,
    })
}

/// Parses `Soldier_blocky.glb` into hierarchical articulated body/rifle/muzzle-flash parts with
/// separate Run (`frames 0..=24`), Idle (aim-ready combat stance), and Shoot (recoil + muzzle flash)
/// animation clips. Excludes `Soldier_DioramaBase`.
pub fn parse_soldier_glb(bytes: &[u8]) -> Result<SoldierMeshSet, String> {
    let (root, bin) = unpack_glb(bytes)?;
    let nodes = root.get("nodes").and_then(Json::as_arr).ok_or("GLB missing nodes")?;
    let meshes = root.get("meshes").and_then(Json::as_arr).ok_or("GLB missing meshes")?;
    let accessors = root
        .get("accessors")
        .and_then(Json::as_arr)
        .ok_or("GLB missing accessors")?;
    let buffer_views = root
        .get("bufferViews")
        .and_then(Json::as_arr)
        .ok_or("GLB missing bufferViews")?;
    let materials = root
        .get("materials")
        .and_then(Json::as_arr)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    // Parse rotation, translation, and scale channels for all Soldier joints.
    let raw_tracks = parse_trs_tracks(&root, accessors, buffer_views, bin)?;

    // Determine clip frame ranges directly from the animation data:
    // - Run loop: frames 0..=24 (seamless 1.0s sprint cycle)
    // - First muzzle-flash peak: first frame where Muzzle_Flash_Pivot scale > 0.5 (frame 39)
    // - Idle stance: settled aim-ready frame 3 frames before the first burst (frame 36)
    // - Shoot burst: from peak flash frame through first recovered zero-flash frame (frames 39..=42)
    let flash_node = nodes
        .iter()
        .position(|n| n.get("name").and_then(Json::as_str) == Some("Muzzle_Flash_Pivot"));
    let total_frames = raw_tracks
        .iter()
        .map(|t| t.rot_times.len().max(t.trans_times.len()).max(t.scale_times.len()))
        .max()
        .unwrap_or(1);

    let (shoot_start, shoot_end) = flash_node
        .and_then(|fi| raw_tracks.iter().find(|t| t.node_idx == fi))
        .and_then(|ft| {
            let start = ft.scales.iter().position(|s| s[0] > 0.5)?;
            let end = ((start + 1)..ft.scales.len())
                .find(|&i| ft.scales[i][0] <= 0.01)
                .unwrap_or((start + 3).min(ft.scales.len().saturating_sub(1)));
            Some((start, end))
        })
        .unwrap_or((39.min(total_frames - 1), 42.min(total_frames - 1)));
    let idle_frame = shoot_start.saturating_sub(3);
    let run_end = 24.min(total_frames.saturating_sub(1));

    let root_indices: Vec<usize> = if let Some(idx) = nodes
        .iter()
        .position(|n| n.get("name").and_then(Json::as_str) == Some("Soldier_Root"))
    {
        vec![idx]
    } else {
        scene_non_diorama_roots(&root, nodes)?
    };

    let mut base = MeshBuckets::default();
    let mut parts: Vec<SoldierPartData> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn visit_node(
        node_idx: usize,
        rel_mat: Mat4,
        current_part: Option<usize>,
        nodes: &[Json],
        meshes: &[Json],
        accessors: &[Json],
        buffer_views: &[Json],
        materials: &[Json],
        bin: &[u8],
        raw_tracks: &[RawTrsTrack],
        run_end: usize,
        idle_frame: usize,
        shoot_start: usize,
        shoot_end: usize,
        base: &mut MeshBuckets,
        parts: &mut Vec<SoldierPartData>,
    ) -> Result<(), String> {
        let node = nodes.get(node_idx).ok_or("node index out of bounds")?;
        let name = node.get("name").and_then(Json::as_str).unwrap_or("");
        if name.to_ascii_lowercase().contains("diorama") {
            return Ok(());
        }

        if let Some(track) = raw_tracks.iter().find(|t| t.node_idx == node_idx) {
            let pivot_mat = mat4_mul(rel_mat, node_transform(node, true));
            let base_translation = [pivot_mat[0][3], pivot_mat[1][3], pivot_mat[2][3]];
            let base_rotation = node
                .get("rotation")
                .and_then(read_f32_array_4)
                .map(quat_normalize)
                .unwrap_or([0.0, 0.0, 0.0, 1.0]);
            let base_scale = node
                .get("scale")
                .and_then(read_f32_array_3)
                .unwrap_or([1.0, 1.0, 1.0]);

            let run = slice_trs_clip(track, 0, run_end);
            let shoot = slice_trs_clip(track, shoot_start, shoot_end);
            let idle_translation = track
                .translations
                .get(idle_frame)
                .copied()
                .unwrap_or(base_translation);
            let idle_rotation = track
                .rotations
                .get(idle_frame)
                .copied()
                .map(quat_normalize)
                .unwrap_or(base_rotation);
            let idle_scale = track
                .scales
                .get(idle_frame)
                .copied()
                .unwrap_or(base_scale);

            let part_idx = parts.len();
            parts.push(SoldierPartData {
                name: name.to_string(),
                parent: current_part,
                base_translation,
                base_rotation,
                base_scale,
                run,
                idle_translation,
                idle_rotation,
                idle_scale,
                shoot,
                meshes: MeshBuckets::default(),
            });

            if let Some(mesh_idx) = node.get("mesh").and_then(Json::as_usize) {
                append_mesh_to_buckets(
                    meshes,
                    mesh_idx,
                    MAT4_IDENTITY,
                    normal_matrix_3x3(MAT4_IDENTITY),
                    accessors,
                    buffer_views,
                    materials,
                    bin,
                    &mut parts[part_idx].meshes,
                    None,
                )?;
            }
            if let Some(children) = node.get("children").and_then(Json::as_arr) {
                for child in children {
                    if let Some(ci) = child.as_usize() {
                        visit_node(
                            ci,
                            MAT4_IDENTITY,
                            Some(part_idx),
                            nodes,
                            meshes,
                            accessors,
                            buffer_views,
                            materials,
                            bin,
                            raw_tracks,
                            run_end,
                            idle_frame,
                            shoot_start,
                            shoot_end,
                            base,
                            parts,
                        )?;
                    }
                }
            }
            return Ok(());
        }

        // Non-animated child mesh (e.g. `Muzzle_Flash` exported with frame-0 `[0, 0, 0]` scale
        // under animated `Muzzle_Flash_Pivot`): ignore degenerate zero static scale so the parent's
        // animated scale channel controls visibility cleanly.
        let mut local = node_transform(node, false);
        if let Some([sx, sy, sz]) = node.get("scale").and_then(read_f32_array_3) {
            if sx.abs() < 1e-6 && sy.abs() < 1e-6 && sz.abs() < 1e-6 {
                local = node_transform_no_scale(node);
            }
        }
        let world = mat4_mul(rel_mat, local);
        let normal_mat = normal_matrix_3x3(world);
        if let Some(mesh_idx) = node.get("mesh").and_then(Json::as_usize) {
            let target = match current_part {
                Some(pi) => &mut parts[pi].meshes,
                None => base,
            };
            append_mesh_to_buckets(
                meshes,
                mesh_idx,
                world,
                normal_mat,
                accessors,
                buffer_views,
                materials,
                bin,
                target,
                None,
            )?;
        }
        if let Some(children) = node.get("children").and_then(Json::as_arr) {
            for child in children {
                if let Some(ci) = child.as_usize() {
                    visit_node(
                        ci,
                        world,
                        current_part,
                        nodes,
                        meshes,
                        accessors,
                        buffer_views,
                        materials,
                        bin,
                        raw_tracks,
                        run_end,
                        idle_frame,
                        shoot_start,
                        shoot_end,
                        base,
                        parts,
                    )?;
                }
            }
        }
        Ok(())
    }

    for ri in root_indices {
        visit_node(
            ri,
            MAT4_IDENTITY,
            None,
            nodes,
            meshes,
            accessors,
            buffer_views,
            materials,
            bin,
            &raw_tracks,
            run_end,
            idle_frame,
            shoot_start,
            shoot_end,
            &mut base,
            &mut parts,
        )?;
    }

    // Scale all meshes and translations uniformly by `SOLDIER_SCALE`.
    let scale_v3 = |v: &mut [f32; 3]| {
        v[0] *= SOLDIER_SCALE;
        v[1] *= SOLDIER_SCALE;
        v[2] *= SOLDIER_SCALE;
    };
    for batch in base.all_batches_mut() {
        for v in &mut batch.vertices {
            scale_v3(v);
        }
    }
    for part in &mut parts {
        scale_v3(&mut part.base_translation);
        scale_v3(&mut part.idle_translation);
        for (_, t) in &mut part.run.translation_keys {
            scale_v3(t);
        }
        for (_, t) in &mut part.shoot.translation_keys {
            scale_v3(t);
        }
        for batch in part.meshes.all_batches_mut() {
            for v in &mut batch.vertices {
                scale_v3(v);
            }
        }
    }

    Ok(SoldierMeshSet { base, parts })
}

#[allow(dead_code)]
fn eval_soldier_data_matrices(parts: &[SoldierPartData], anim: SoldierAnimState) -> Vec<(Mat4, [f32; 3])> {
    let mut out: Vec<(Mat4, [f32; 3])> = Vec::with_capacity(parts.len());
    for part in parts {
        let (t, q, s) = match anim {
            SoldierAnimState::Idle => (part.idle_translation, part.idle_rotation, part.idle_scale),
            SoldierAnimState::Running { phase } => {
                let p = phase.rem_euclid(1.0);
                (
                    if part.run.translation_keys.is_empty() {
                        part.base_translation
                    } else {
                        sample_vec3_track(&part.run.translation_keys, p)
                    },
                    if part.run.rotation_keys.is_empty() {
                        part.base_rotation
                    } else {
                        sample_quat_track(&part.run.rotation_keys, p)
                    },
                    if part.run.scale_keys.is_empty() {
                        part.base_scale
                    } else {
                        sample_vec3_track(&part.run.scale_keys, p)
                    },
                )
            }
            SoldierAnimState::Shooting { progress } => {
                let p = progress.clamp(0.0, 1.0);
                (
                    if part.shoot.translation_keys.is_empty() {
                        part.idle_translation
                    } else {
                        sample_vec3_track(&part.shoot.translation_keys, p)
                    },
                    if part.shoot.rotation_keys.is_empty() {
                        part.idle_rotation
                    } else {
                        sample_quat_track(&part.shoot.rotation_keys, p)
                    },
                    if part.shoot.scale_keys.is_empty() {
                        part.idle_scale
                    } else {
                        sample_vec3_track(&part.shoot.scale_keys, p)
                    },
                )
            }
        };
        let local = pivot_local_matrix_trs(t, q, s);
        let world = match part.parent {
            Some(pi) => mat4_mul(out[pi].0, local),
            None => local,
        };
        out.push((world, s));
    }
    out
}

/// Evaluates local-space transforms for all articulated Scout Jeep sub-parts from `ScoutAnimState`.
#[derive(Clone, Copy, Debug)]
struct ScoutEvaluatedTransforms {
    front_axle: Mat4,
    rear_axle: Mat4,
    turret: Mat4,
    gunner: Option<Mat4>,
    muzzle_flash: Option<Mat4>,
}

fn sample_scalar_track(keyframes: &[(f32, f32)], progress: f32) -> f32 {
    if keyframes.is_empty() {
        return 0.0;
    }
    let p = progress.clamp(0.0, 1.0);
    if p <= keyframes[0].0 || keyframes.len() == 1 {
        return keyframes[0].1;
    }
    let last = keyframes.len() - 1;
    if p >= keyframes[last].0 {
        return keyframes[last].1;
    }
    for w in keyframes.windows(2) {
        let (t0, v0) = w[0];
        let (t1, v1) = w[1];
        if p >= t0 && p <= t1 {
            let span = t1 - t0;
            if span <= 1e-6 {
                return v1;
            }
            return v0 + (v1 - v0) * ((p - t0) / span);
        }
    }
    keyframes[last].1
}

#[allow(clippy::too_many_arguments)]
fn eval_scout_transforms(
    front_axle_pivot: [f32; 3],
    rear_axle_pivot: [f32; 3],
    turret_pivot: [f32; 3],
    turret_recoil_keys: &[(f32, f32)],
    gunner_base_translation: [f32; 3],
    gunner_mount_translation_keys: &[(f32, [f32; 3])],
    gunner_mount_scale_keys: &[(f32, [f32; 3])],
    muzzle_flash_pivot: [f32; 3],
    muzzle_flash_scale_keys: &[(f32, [f32; 3])],
    anim: ScoutAnimState,
) -> ScoutEvaluatedTransforms {
    let half_w = anim.wheel_angle * 0.5;
    let q_wheel = [half_w.sin(), 0.0, 0.0, half_w.cos()];
    let front_axle = pivot_local_matrix(front_axle_pivot, q_wheel);
    let rear_axle = pivot_local_matrix(rear_axle_pivot, q_wheel);

    let half_y = anim.turret_yaw * 0.5;
    let q_turret = [0.0, half_y.sin(), 0.0, half_y.cos()];
    let recoil_z = anim
        .shoot_progress
        .map_or(0.0, |p| sample_scalar_track(turret_recoil_keys, p));
    let turret_rot = pivot_local_matrix(turret_pivot, q_turret);
    let recoil_mat = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, recoil_z],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let turret = mat4_mul(turret_rot, recoil_mat);

    let mount_p = anim.mount_progress.clamp(0.0, 1.0);
    let gunner = if mount_p <= 0.01 {
        None
    } else {
        let g_trans = if gunner_mount_translation_keys.is_empty() {
            gunner_base_translation
        } else {
            sample_vec3_track(gunner_mount_translation_keys, mount_p)
        };
        let g_scale = if gunner_mount_scale_keys.is_empty() {
            [mount_p, mount_p, mount_p]
        } else {
            sample_vec3_track(gunner_mount_scale_keys, mount_p)
        };
        if g_scale[0].abs() < 0.01 && g_scale[1].abs() < 0.01 && g_scale[2].abs() < 0.01 {
            None
        } else {
            let local = pivot_local_matrix_trs(g_trans, [0.0, 0.0, 0.0, 1.0], g_scale);
            Some(mat4_mul(turret, local))
        }
    };

    let muzzle_flash = anim.shoot_progress.and_then(|p| {
        let f_scale = sample_vec3_track(muzzle_flash_scale_keys, p);
        if f_scale[0].abs() < 0.01 && f_scale[1].abs() < 0.01 && f_scale[2].abs() < 0.01 {
            None
        } else {
            let local = pivot_local_matrix_trs(muzzle_flash_pivot, [0.0, 0.0, 0.0, 1.0], f_scale);
            Some(mat4_mul(turret, local))
        }
    });

    ScoutEvaluatedTransforms {
        front_axle,
        rear_axle,
        turret,
        gunner,
        muzzle_flash,
    }
}

/// Parses `Scout_blocky.glb` into armored Humvee chassis, spin-ready front/rear axles,
/// yaw-tracking + recoiling roof MG turret, mountable roof gunner, and emissive muzzle flash.
/// Excludes `Scout_DioramaBase`.
pub fn parse_scout_glb(bytes: &[u8]) -> Result<ScoutMeshSet, String> {
    let (root, bin) = unpack_glb(bytes)?;
    let nodes = root.get("nodes").and_then(Json::as_arr).ok_or("GLB missing nodes")?;
    let meshes = root.get("meshes").and_then(Json::as_arr).ok_or("GLB missing meshes")?;
    let accessors = root
        .get("accessors")
        .and_then(Json::as_arr)
        .ok_or("GLB missing accessors")?;
    let buffer_views = root
        .get("bufferViews")
        .and_then(Json::as_arr)
        .ok_or("GLB missing bufferViews")?;
    let materials = root
        .get("materials")
        .and_then(Json::as_arr)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let raw_tracks = parse_trs_tracks(&root, accessors, buffer_views, bin)?;

    let find_node = |target: &str| -> Option<usize> {
        nodes
            .iter()
            .position(|n| n.get("name").and_then(Json::as_str) == Some(target))
    };

    let turret_node = find_node("Turret_MG_Pivot");
    let gunner_node = find_node("Mounted_Gunner_Pivot");
    let flash_node = find_node("MG_Muzzle_Flash_Pivot");

    let total_frames = raw_tracks
        .iter()
        .map(|t| t.rot_times.len().max(t.trans_times.len()).max(t.scale_times.len()))
        .max()
        .unwrap_or(1);

    // Slice mounting ramp from Mounted_Gunner_PivotAction (empty 0.001 -> mounted 1.0).
    let (gunner_mount_translation_keys_raw, gunner_mount_scale_keys) = gunner_node
        .and_then(|gi| raw_tracks.iter().find(|t| t.node_idx == gi))
        .map(|gt| {
            let start = gt
                .scales
                .iter()
                .position(|s| s[0] > 0.01)
                .map(|i| i.saturating_sub(1))
                .unwrap_or(19.min(total_frames.saturating_sub(1)));
            let end = ((start + 1)..gt.scales.len())
                .find(|&i| gt.scales[i][0] >= 0.99)
                .unwrap_or((start + 10).min(gt.scales.len().saturating_sub(1)));
            let clip = slice_trs_clip(gt, start, end);
            (clip.translation_keys, clip.scale_keys)
        })
        .unwrap_or_default();

    // Slice single-round muzzle flash + turret recoil burst from the first shot peak.
    let (shoot_start, shoot_end) = flash_node
        .and_then(|fi| raw_tracks.iter().find(|t| t.node_idx == fi))
        .and_then(|ft| {
            let start = ft.scales.iter().position(|s| s[0] > 0.5)?;
            let end = ((start + 1)..ft.scales.len())
                .find(|&i| ft.scales[i][0] <= 0.01)
                .unwrap_or((start + 5).min(ft.scales.len().saturating_sub(1)));
            Some((start, end))
        })
        .unwrap_or((37.min(total_frames.saturating_sub(1)), 42.min(total_frames.saturating_sub(1))));

    let muzzle_flash_scale_keys = flash_node
        .and_then(|fi| raw_tracks.iter().find(|t| t.node_idx == fi))
        .map(|ft| slice_trs_clip(ft, shoot_start, shoot_end).scale_keys)
        .unwrap_or_default();

    let root_indices: Vec<usize> = if let Some(idx) = find_node("ScoutJeep_Root") {
        vec![idx]
    } else {
        scene_non_diorama_roots(&root, nodes)?
    };

    #[derive(Clone, Copy)]
    enum ScoutBucketTarget {
        Body,
        FrontAxle,
        RearAxle,
        Turret,
        Gunner,
        MuzzleFlash,
    }

    struct ScoutCollector {
        body: MeshBuckets,
        front_axle_pivot: [f32; 3],
        front_axle: MeshBuckets,
        rear_axle_pivot: [f32; 3],
        rear_axle: MeshBuckets,
        turret_pivot: [f32; 3],
        turret: MeshBuckets,
        gunner_base_translation: [f32; 3],
        gunner: MeshBuckets,
        muzzle_flash_pivot: [f32; 3],
        muzzle_flash: MeshBuckets,
    }

    let mut col = ScoutCollector {
        body: MeshBuckets::default(),
        front_axle_pivot: [0.0, 0.35, 1.26],
        front_axle: MeshBuckets::default(),
        rear_axle_pivot: [0.0, 0.35, -1.12],
        rear_axle: MeshBuckets::default(),
        turret_pivot: [0.0, 1.61, -0.14],
        turret: MeshBuckets::default(),
        gunner_base_translation: [0.0, 0.0, -0.119],
        gunner: MeshBuckets::default(),
        muzzle_flash_pivot: [0.0, 0.28, 1.54],
        muzzle_flash: MeshBuckets::default(),
    };

    #[allow(clippy::too_many_arguments)]
    fn visit_scout_node(
        node_idx: usize,
        rel_mat: Mat4,
        target: ScoutBucketTarget,
        nodes: &[Json],
        meshes: &[Json],
        accessors: &[Json],
        buffer_views: &[Json],
        materials: &[Json],
        bin: &[u8],
        col: &mut ScoutCollector,
    ) -> Result<(), String> {
        let node = nodes.get(node_idx).ok_or("node index out of bounds")?;
        let name = node.get("name").and_then(Json::as_str).unwrap_or("");
        if name.to_ascii_lowercase().contains("diorama") {
            return Ok(());
        }

        // Pivot nodes reset local transform to identity so their child meshes live in pivot space
        // (and ignore tiny exported frame-0 static scale like 0.001 on Mounted_Gunner / Muzzle_Flash).
        let (next_target, next_mat) = match name {
            "Scout_Axle_Front_Pivot" => {
                let m = mat4_mul(rel_mat, node_transform_no_scale(node));
                col.front_axle_pivot = [m[0][3], m[1][3], m[2][3]];
                (ScoutBucketTarget::FrontAxle, MAT4_IDENTITY)
            }
            "Scout_Axle_Rear_Pivot" => {
                let m = mat4_mul(rel_mat, node_transform_no_scale(node));
                col.rear_axle_pivot = [m[0][3], m[1][3], m[2][3]];
                (ScoutBucketTarget::RearAxle, MAT4_IDENTITY)
            }
            "Turret_MG_Pivot" => {
                let m = mat4_mul(rel_mat, node_transform_no_scale(node));
                col.turret_pivot = [m[0][3], m[1][3], m[2][3]];
                (ScoutBucketTarget::Turret, MAT4_IDENTITY)
            }
            "Mounted_Gunner_Pivot" => {
                let m = mat4_mul(rel_mat, node_transform_no_scale(node));
                col.gunner_base_translation = [m[0][3], m[1][3], m[2][3]];
                (ScoutBucketTarget::Gunner, MAT4_IDENTITY)
            }
            "MG_Muzzle_Flash_Pivot" => {
                let m = mat4_mul(rel_mat, node_transform_no_scale(node));
                col.muzzle_flash_pivot = [m[0][3], m[1][3], m[2][3]];
                (ScoutBucketTarget::MuzzleFlash, MAT4_IDENTITY)
            }
            _ => {
                let mut local = node_transform(node, false);
                if let Some([sx, sy, sz]) = node.get("scale").and_then(read_f32_array_3) {
                    if sx.abs() < 1e-2 && sy.abs() < 1e-2 && sz.abs() < 1e-2 {
                        local = node_transform_no_scale(node);
                    }
                }
                (target, mat4_mul(rel_mat, local))
            }
        };

        if let Some(mesh_idx) = node.get("mesh").and_then(Json::as_usize) {
            let normal_mat = normal_matrix_3x3(next_mat);
            let bucket = match next_target {
                ScoutBucketTarget::Body => &mut col.body,
                ScoutBucketTarget::FrontAxle => &mut col.front_axle,
                ScoutBucketTarget::RearAxle => &mut col.rear_axle,
                ScoutBucketTarget::Turret => &mut col.turret,
                ScoutBucketTarget::Gunner => &mut col.gunner,
                ScoutBucketTarget::MuzzleFlash => &mut col.muzzle_flash,
            };
            append_mesh_to_buckets(
                meshes,
                mesh_idx,
                next_mat,
                normal_mat,
                accessors,
                buffer_views,
                materials,
                bin,
                bucket,
                None,
            )?;
        }

        if let Some(children) = node.get("children").and_then(Json::as_arr) {
            for child in children {
                if let Some(ci) = child.as_usize() {
                    visit_scout_node(
                        ci,
                        next_mat,
                        next_target,
                        nodes,
                        meshes,
                        accessors,
                        buffer_views,
                        materials,
                        bin,
                        col,
                    )?;
                }
            }
        }
        Ok(())
    }

    for ri in root_indices {
        visit_scout_node(
            ri,
            MAT4_IDENTITY,
            ScoutBucketTarget::Body,
            nodes,
            meshes,
            accessors,
            buffer_views,
            materials,
            bin,
            &mut col,
        )?;
    }

    // Extract turret recoil curve relative to its un-recoiled rest Z.
    let turret_rest_z = col.turret_pivot[2];
    let turret_recoil_keys: Vec<(f32, f32)> = turret_node
        .and_then(|ti| raw_tracks.iter().find(|t| t.node_idx == ti))
        .map(|tt| {
            slice_trs_clip(tt, shoot_start, shoot_end)
                .translation_keys
                .into_iter()
                .map(|(p, t)| (p, (t[2] - turret_rest_z) * SCOUT_SCALE))
                .collect()
        })
        .unwrap_or_default();

    // Ground the entire vehicle using the lowest tire/body point so tires rest flush on Y = 0
    // while preserving chassis ground clearance above the axles.
    let mut raw_min_y = f32::INFINITY;
    for batch in col.body.all_batches() {
        for v in &batch.vertices {
            raw_min_y = raw_min_y.min(v[1]);
        }
    }
    let mut axle_min_y = f32::INFINITY;
    let mut axle_max_y = f32::NEG_INFINITY;
    for (pivot_y, buckets) in [
        (col.front_axle_pivot[1], &col.front_axle),
        (col.rear_axle_pivot[1], &col.rear_axle),
    ] {
        for batch in buckets.all_batches() {
            for v in &batch.vertices {
                raw_min_y = raw_min_y.min(pivot_y + v[1]);
                axle_min_y = axle_min_y.min(v[1]);
                axle_max_y = axle_max_y.max(v[1]);
            }
        }
    }
    if !raw_min_y.is_finite() {
        return Err("Scout GLB produced no geometry".into());
    }
    let wheel_radius = if axle_min_y.is_finite() && axle_max_y > axle_min_y {
        ((axle_max_y - axle_min_y) * 0.5 * SCOUT_SCALE).max(0.02)
    } else {
        0.35 * SCOUT_SCALE
    };

    // Scale body (grounded by raw_min_y) and all pivot-local meshes uniformly by SCOUT_SCALE.
    for batch in col.body.all_batches_mut() {
        for v in &mut batch.vertices {
            v[0] *= SCOUT_SCALE;
            v[1] = (v[1] - raw_min_y) * SCOUT_SCALE;
            v[2] *= SCOUT_SCALE;
        }
    }
    for buckets in [
        &mut col.front_axle,
        &mut col.rear_axle,
        &mut col.turret,
        &mut col.gunner,
        &mut col.muzzle_flash,
    ] {
        for batch in buckets.all_batches_mut() {
            for v in &mut batch.vertices {
                v[0] *= SCOUT_SCALE;
                v[1] *= SCOUT_SCALE;
                v[2] *= SCOUT_SCALE;
            }
        }
    }

    let scale_root_pivot = |p: [f32; 3]| -> [f32; 3] {
        [p[0] * SCOUT_SCALE, (p[1] - raw_min_y) * SCOUT_SCALE, p[2] * SCOUT_SCALE]
    };
    let scale_child_pivot = |p: [f32; 3]| -> [f32; 3] {
        [p[0] * SCOUT_SCALE, p[1] * SCOUT_SCALE, p[2] * SCOUT_SCALE]
    };

    let gunner_mount_translation_keys: Vec<(f32, [f32; 3])> = gunner_mount_translation_keys_raw
        .into_iter()
        .map(|(p, t)| (p, scale_child_pivot(t)))
        .collect();

    Ok(ScoutMeshSet {
        body: col.body,
        front_axle_pivot: scale_root_pivot(col.front_axle_pivot),
        front_axle: col.front_axle,
        rear_axle_pivot: scale_root_pivot(col.rear_axle_pivot),
        rear_axle: col.rear_axle,
        wheel_radius,
        turret_pivot: scale_root_pivot(col.turret_pivot),
        turret: col.turret,
        turret_recoil_keys,
        gunner_base_translation: scale_child_pivot(col.gunner_base_translation),
        gunner_mount_translation_keys,
        gunner_mount_scale_keys,
        gunner: col.gunner,
        muzzle_flash_pivot: scale_child_pivot(col.muzzle_flash_pivot),
        muzzle_flash_scale_keys,
        muzzle_flash: col.muzzle_flash,
    })
}

/// Parses `Artillery_blocky.glb` into static hull/tracks/platform geometry plus hierarchical
/// articulated anchor-mechanism, barrel-elevation, and telescoping-barrel parts driven by
/// `deploy_progress` (`0.0..=1.0`). Excludes `Artillery_DioramaBase` and keeps `Turret_Pivot` `+Z`.
pub fn parse_artillery_glb(bytes: &[u8]) -> Result<ArtilleryMeshSet, String> {
    let (root, bin) = unpack_glb(bytes)?;
    let nodes = root.get("nodes").and_then(Json::as_arr).ok_or("GLB missing nodes")?;
    let meshes = root.get("meshes").and_then(Json::as_arr).ok_or("GLB missing meshes")?;
    let accessors = root
        .get("accessors")
        .and_then(Json::as_arr)
        .ok_or("GLB missing accessors")?;
    let buffer_views = root
        .get("bufferViews")
        .and_then(Json::as_arr)
        .ok_or("GLB missing bufferViews")?;
    let materials = root
        .get("materials")
        .and_then(Json::as_arr)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    // Parse rotation and translation animation tracks (excluding `Turret_Pivot`, kept straight `+Z`).
    let raw_tracks = parse_anim_tracks(&root, nodes, accessors, buffer_views, bin)?;
    let deploy_tracks = extract_deploy_window(&raw_tracks);

    let root_indices: Vec<usize> = if let Some(idx) = nodes
        .iter()
        .position(|n| n.get("name").and_then(Json::as_str) == Some("Artillery_Root"))
    {
        vec![idx]
    } else {
        scene_non_diorama_roots(&root, nodes)?
    };

    let mut base = MeshBuckets::default();
    let mut parts: Vec<ArticulatedPartData> = Vec::new();
    let mut barrel_local_points: Vec<[f32; 3]> = Vec::new();
    let mut barrel_part_idx: Option<usize> = None;

    // Single unified pre-order DFS:
    // - If `current_part == None`, non-animated meshes go into `base` (in root space).
    // - If `current_part == Some(pi)`, non-animated meshes go into `parts[pi].meshes` (in `pi`'s local space).
    // - Whenever we hit an animated node, we create a new `ArticulatedPartData` whose `parent` is
    //   `current_part`, ensuring topological parent-before-child order for arbitrary nesting depth
    //   (e.g. `Gun_Slide_Pivot` nested inside `Gun_Elevation_Pivot`).
    #[allow(clippy::too_many_arguments)]
    fn visit_node(
        node_idx: usize,
        rel_mat: Mat4,
        current_part: Option<usize>,
        nodes: &[Json],
        meshes: &[Json],
        accessors: &[Json],
        buffer_views: &[Json],
        materials: &[Json],
        bin: &[u8],
        deploy_tracks: &[DeployTrack],
        base: &mut MeshBuckets,
        parts: &mut Vec<ArticulatedPartData>,
        barrel_local_points: &mut Vec<[f32; 3]>,
        barrel_part_idx: &mut Option<usize>,
    ) -> Result<(), String> {
        let node = nodes.get(node_idx).ok_or("node index out of bounds")?;
        let name = node.get("name").and_then(Json::as_str).unwrap_or("");
        if name.to_ascii_lowercase().contains("diorama") {
            return Ok(());
        }

        if let Some(track) = deploy_tracks.iter().find(|t| t.node_idx == node_idx) {
            let pivot_mat = mat4_mul(rel_mat, node_transform(node, true));
            let base_translation = [pivot_mat[0][3], pivot_mat[1][3], pivot_mat[2][3]];
            let base_rotation = node
                .get("rotation")
                .and_then(read_f32_array_4)
                .map(quat_normalize)
                .unwrap_or([0.0, 0.0, 0.0, 1.0]);
            let part_idx = parts.len();
            parts.push(ArticulatedPartData {
                name: name.to_string(),
                parent: current_part,
                base_translation,
                base_rotation,
                rotation_keys: track.rotation_keys.clone(),
                translation_keys: track.translation_keys.clone(),
                meshes: MeshBuckets::default(),
            });

            if let Some(mesh_idx) = node.get("mesh").and_then(Json::as_usize) {
                let record_barrel =
                    name == "Artillery_TelescopingBarrel" || name == "Artillery_Howitzer";
                append_mesh_to_buckets(
                    meshes,
                    mesh_idx,
                    MAT4_IDENTITY,
                    normal_matrix_3x3(MAT4_IDENTITY),
                    accessors,
                    buffer_views,
                    materials,
                    bin,
                    &mut parts[part_idx].meshes,
                    if record_barrel {
                        *barrel_part_idx = Some(part_idx);
                        Some(barrel_local_points)
                    } else {
                        None
                    },
                )?;
            }
            if let Some(children) = node.get("children").and_then(Json::as_arr) {
                for child in children {
                    if let Some(ci) = child.as_usize() {
                        visit_node(
                            ci,
                            MAT4_IDENTITY,
                            Some(part_idx),
                            nodes,
                            meshes,
                            accessors,
                            buffer_views,
                            materials,
                            bin,
                            deploy_tracks,
                            base,
                            parts,
                            barrel_local_points,
                            barrel_part_idx,
                        )?;
                    }
                }
            }
            return Ok(());
        }

        let zero_rotation = name == "Turret_Pivot";
        let world = mat4_mul(rel_mat, node_transform(node, zero_rotation));
        let normal_mat = normal_matrix_3x3(world);
        if let Some(mesh_idx) = node.get("mesh").and_then(Json::as_usize) {
            let record_barrel =
                name == "Artillery_TelescopingBarrel" || name == "Artillery_Howitzer";
            let target = match current_part {
                Some(pi) => &mut parts[pi].meshes,
                None => base,
            };
            append_mesh_to_buckets(
                meshes,
                mesh_idx,
                world,
                normal_mat,
                accessors,
                buffer_views,
                materials,
                bin,
                target,
                if record_barrel {
                    *barrel_part_idx = current_part;
                    Some(barrel_local_points)
                } else {
                    None
                },
            )?;
        }
        if let Some(children) = node.get("children").and_then(Json::as_arr) {
            for child in children {
                if let Some(ci) = child.as_usize() {
                    visit_node(
                        ci,
                        world,
                        current_part,
                        nodes,
                        meshes,
                        accessors,
                        buffer_views,
                        materials,
                        bin,
                        deploy_tracks,
                        base,
                        parts,
                        barrel_local_points,
                        barrel_part_idx,
                    )?;
                }
            }
        }
        Ok(())
    }

    for ri in root_indices {
        visit_node(
            ri,
            MAT4_IDENTITY,
            None,
            nodes,
            meshes,
            accessors,
            buffer_views,
            materials,
            bin,
            &deploy_tracks,
            &mut base,
            &mut parts,
            &mut barrel_local_points,
            &mut barrel_part_idx,
        )?;
    }

    // Ground the static tracks/chassis so its bottom sits flush at Y = 0, then scale uniformly.
    let mut raw_min_y = f32::INFINITY;
    for batch in base.all_batches() {
        for v in &batch.vertices {
            raw_min_y = raw_min_y.min(v[1]);
        }
    }
    if !raw_min_y.is_finite() {
        return Err("Artillery GLB produced no base vertices".into());
    }

    for batch in base.all_batches_mut() {
        for v in &mut batch.vertices {
            v[0] *= ARTILLERY_SCALE;
            v[1] = (v[1] - raw_min_y) * ARTILLERY_SCALE;
            v[2] *= ARTILLERY_SCALE;
        }
    }
    for part in &mut parts {
        let y_shift = if part.parent.is_none() { raw_min_y } else { 0.0 };
        part.base_translation[0] *= ARTILLERY_SCALE;
        part.base_translation[1] = (part.base_translation[1] - y_shift) * ARTILLERY_SCALE;
        part.base_translation[2] *= ARTILLERY_SCALE;
        for (_, t) in &mut part.translation_keys {
            t[0] *= ARTILLERY_SCALE;
            t[1] = (t[1] - y_shift) * ARTILLERY_SCALE;
            t[2] *= ARTILLERY_SCALE;
        }
        for batch in part.meshes.all_batches_mut() {
            for v in &mut batch.vertices {
                v[0] *= ARTILLERY_SCALE;
                v[1] *= ARTILLERY_SCALE;
                v[2] *= ARTILLERY_SCALE;
            }
        }
    }

    let deployed_muzzle_pos = barrel_part_idx.and_then(|pi| {
        if barrel_local_points.is_empty() {
            return None;
        }
        let mats = eval_articulated_data_matrices(&parts, 1.0);
        let m = mats[pi];
        let world_pts: Vec<[f32; 3]> = barrel_local_points
            .iter()
            .map(|&p| {
                let sp = [p[0] * ARTILLERY_SCALE, p[1] * ARTILLERY_SCALE, p[2] * ARTILLERY_SCALE];
                mat4_transform_point(m, sp)
            })
            .collect();
        let max_z = world_pts.iter().map(|p| p[2]).fold(f32::NEG_INFINITY, f32::max);
        let mut sum = [0.0_f64; 3];
        let mut count = 0usize;
        for &p in &world_pts {
            if p[2] >= max_z - 0.03 {
                sum[0] += p[0] as f64;
                sum[1] += p[1] as f64;
                sum[2] += p[2] as f64;
                count += 1;
            }
        }
        let inv = 1.0 / count.max(1) as f64;
        Some([(sum[0] * inv) as f32, (sum[1] * inv) as f32, (sum[2] * inv) as f32])
    });

    Ok(ArtilleryMeshSet {
        base,
        parts,
        deployed_muzzle_pos,
    })
}

fn eval_articulated_data_matrices(parts: &[ArticulatedPartData], progress: f32) -> Vec<Mat4> {
    let mut mats = Vec::with_capacity(parts.len());
    for part in parts {
        let t = if part.translation_keys.is_empty() {
            part.base_translation
        } else {
            sample_vec3_track(&part.translation_keys, progress)
        };
        let q = if part.rotation_keys.is_empty() {
            part.base_rotation
        } else {
            sample_quat_track(&part.rotation_keys, progress)
        };
        let local = pivot_local_matrix(t, q);
        let world = match part.parent {
            Some(pi) => mat4_mul(mats[pi], local),
            None => local,
        };
        mats.push(world);
    }
    mats
}

fn unpack_glb(bytes: &[u8]) -> Result<(Json, &[u8]), String> {
    if bytes.len() < 20 || &bytes[0..4] != b"glTF" {
        return Err("invalid GLB header".into());
    }
    let version = read_u32(bytes, 4);
    if version != 2 {
        return Err(format!("unsupported GLB version {version}"));
    }

    let mut offset = 12usize;
    let mut json_chunk: Option<&[u8]> = None;
    let mut bin_chunk: Option<&[u8]> = None;
    while offset + 8 <= bytes.len() {
        let chunk_len = read_u32(bytes, offset) as usize;
        let chunk_type = &bytes[offset + 4..offset + 8];
        let start = offset + 8;
        let end = start.checked_add(chunk_len).ok_or("GLB chunk length overflow")?;
        if end > bytes.len() {
            return Err("truncated GLB chunk".into());
        }
        if chunk_type == b"JSON" {
            json_chunk = Some(&bytes[start..end]);
        } else if chunk_type.starts_with(b"BIN") {
            bin_chunk = Some(&bytes[start..end]);
        }
        offset = end;
    }

    let json_bytes = json_chunk.ok_or("missing JSON chunk in GLB")?;
    let bin = bin_chunk.ok_or("missing BIN chunk in GLB")?;
    let json_str = std::str::from_utf8(json_bytes).map_err(|e| format!("invalid JSON utf-8: {e}"))?;
    Ok((Json::parse(json_str)?, bin))
}

fn scene_non_diorama_roots(root: &Json, nodes: &[Json]) -> Result<Vec<usize>, String> {
    let scene_idx = root.get("scene").and_then(Json::as_usize).unwrap_or(0);
    let scene_nodes = root
        .get("scenes")
        .and_then(Json::as_arr)
        .and_then(|scenes| scenes.get(scene_idx))
        .and_then(|s| s.get("nodes"))
        .and_then(Json::as_arr)
        .ok_or("GLB missing active scene nodes")?;
    Ok(scene_nodes
        .iter()
        .filter_map(Json::as_usize)
        .filter(|&i| {
            let name = nodes
                .get(i)
                .and_then(|n| n.get("name"))
                .and_then(Json::as_str)
                .unwrap_or("");
            !name.to_ascii_lowercase().contains("diorama")
        })
        .collect())
}

#[allow(clippy::too_many_arguments)]
fn append_mesh_to_buckets(
    meshes: &[Json],
    mesh_idx: usize,
    world: Mat4,
    normal_mat: Mat3,
    accessors: &[Json],
    buffer_views: &[Json],
    materials: &[Json],
    bin: &[u8],
    out: &mut MeshBuckets,
    mut record_positions: Option<&mut Vec<[f32; 3]>>,
) -> Result<(), String> {
    let mesh = meshes.get(mesh_idx).ok_or("mesh index out of bounds")?;
    let primitives = mesh
        .get("primitives")
        .and_then(Json::as_arr)
        .ok_or("mesh missing primitives")?;

    for prim in primitives {
        let attrs = prim.get("attributes").ok_or("primitive missing attributes")?;
        let pos_acc = attrs
            .get("POSITION")
            .and_then(Json::as_usize)
            .ok_or("primitive missing POSITION")?;
        let raw_positions = read_vec3_accessor(accessors, buffer_views, bin, pos_acc)?;
        let positions: Vec<[f32; 3]> = raw_positions
            .iter()
            .map(|&p| mat4_transform_point(world, p))
            .collect();

        if let Some(rec) = record_positions.as_deref_mut() {
            rec.extend_from_slice(&positions);
        }

        let indices: Vec<u32> = if let Some(idx_acc) = prim.get("indices").and_then(Json::as_usize) {
            read_index_accessor(accessors, buffer_views, bin, idx_acc)?
        } else {
            (0..positions.len() as u32).collect()
        };

        let normals: Vec<[f32; 3]> = if let Some(nrm_acc) = attrs.get("NORMAL").and_then(Json::as_usize) {
            let raw_normals = read_vec3_accessor(accessors, buffer_views, bin, nrm_acc)?;
            raw_normals
                .iter()
                .map(|&n| normalize3(mat3_mul_vec(normal_mat, n)))
                .collect()
        } else {
            compute_flat_normals(&positions, &indices)
        };

        let (mat_name, base_color, emissive_factor) = prim
            .get("material")
            .and_then(Json::as_usize)
            .and_then(|mi| materials.get(mi))
            .map(|m| {
                let mname = m.get("name").and_then(Json::as_str).unwrap_or("");
                let bc = m
                    .get("pbrMetallicRoughness")
                    .and_then(|pbr| pbr.get("baseColorFactor"))
                    .and_then(read_f32_array_4);
                let em = m.get("emissiveFactor").and_then(read_f32_array_3);
                (mname, bc, em)
            })
            .unwrap_or(("", None, None));

        let (bucket, color) = classify_material(mat_name, base_color, emissive_factor);
        out.push(bucket, &positions, &normals, &indices, color);
    }
    Ok(())
}

struct RawAnimTrack {
    node_idx: usize,
    rot_times: Vec<f32>,
    rotations: Vec<[f32; 4]>,
    trans_times: Vec<f32>,
    translations: Vec<[f32; 3]>,
}

struct DeployTrack {
    node_idx: usize,
    rotation_keys: Vec<(f32, [f32; 4])>,
    translation_keys: Vec<(f32, [f32; 3])>,
}

fn parse_anim_tracks(
    root: &Json,
    nodes: &[Json],
    accessors: &[Json],
    buffer_views: &[Json],
    bin: &[u8],
) -> Result<Vec<RawAnimTrack>, String> {
    let mut tracks: Vec<RawAnimTrack> = Vec::new();
    let Some(animations) = root.get("animations").and_then(Json::as_arr) else {
        return Ok(tracks);
    };
    for anim in animations {
        let Some(channels) = anim.get("channels").and_then(Json::as_arr) else {
            continue;
        };
        let Some(samplers) = anim.get("samplers").and_then(Json::as_arr) else {
            continue;
        };
        for ch in channels {
            let Some(target) = ch.get("target") else { continue };
            let Some(path) = target.get("path").and_then(Json::as_str) else { continue };
            if path != "rotation" && path != "translation" {
                continue;
            }
            let Some(node_idx) = target.get("node").and_then(Json::as_usize) else {
                continue;
            };
            let node_name = nodes
                .get(node_idx)
                .and_then(|n| n.get("name"))
                .and_then(Json::as_str)
                .unwrap_or("");
            // Keep turret yaw aligned straight forward along `+Z` in-game.
            if node_name == "Turret_Pivot" {
                continue;
            }
            let Some(samp_idx) = ch.get("sampler").and_then(Json::as_usize) else {
                continue;
            };
            let Some(samp) = samplers.get(samp_idx) else {
                continue;
            };
            let Some(in_acc) = samp.get("input").and_then(Json::as_usize) else {
                continue;
            };
            let Some(out_acc) = samp.get("output").and_then(Json::as_usize) else {
                continue;
            };
            let times = read_scalar_f32_accessor(accessors, buffer_views, bin, in_acc)?;
            if times.is_empty() {
                continue;
            }
            let entry_idx = match tracks.iter().position(|t| t.node_idx == node_idx) {
                Some(idx) => idx,
                None => {
                    tracks.push(RawAnimTrack {
                        node_idx,
                        rot_times: Vec::new(),
                        rotations: Vec::new(),
                        trans_times: Vec::new(),
                        translations: Vec::new(),
                    });
                    tracks.len() - 1
                }
            };
            if path == "rotation" {
                let quats = read_vec4_accessor(accessors, buffer_views, bin, out_acc)?;
                if times.len() == quats.len() {
                    tracks[entry_idx].rot_times = times;
                    tracks[entry_idx].rotations = quats;
                }
            } else {
                let trans = read_vec3_accessor(accessors, buffer_views, bin, out_acc)?;
                if times.len() == trans.len() {
                    tracks[entry_idx].trans_times = times;
                    tracks[entry_idx].translations = trans;
                }
            }
        }
    }
    Ok(tracks)
}

/// Trims a full deploy-hold-retract showcase loop down to the active deploy ramp
/// (`[first_motion_time, first_peak_deployed_time]`) normalized onto `progress ∈ [0.0, 1.0]`.
fn extract_deploy_window(tracks: &[RawAnimTrack]) -> Vec<DeployTrack> {
    let Some(ref_times) = tracks
        .iter()
        .map(|t| if !t.rot_times.is_empty() { &t.rot_times } else { &t.trans_times })
        .find(|ts| !ts.is_empty())
    else {
        return Vec::new();
    };
    let n = ref_times.len();

    let vec3_dist = |a: [f32; 3], b: [f32; 3]| -> f32 {
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let dz = b[2] - a[2];
        (dx * dx + dy * dy + dz * dz).sqrt()
    };

    // Last keyframe index before any track departs from its stowed frame-0 pose
    let mut start_idx = 0usize;
    for i in 1..n {
        let moved = tracks.iter().any(|t| {
            let rot_moved = i < t.rotations.len()
                && quat_dot(t.rotations[0], t.rotations[i]).abs() < 0.9999;
            let trans_moved = i < t.translations.len()
                && vec3_dist(t.translations[0], t.translations[i]) > 1e-4;
            rot_moved || trans_moved
        });
        if moved {
            start_idx = i - 1;
            break;
        }
    }

    // First keyframe index achieving peak combined angular + linear deployment from frame 0
    let mut best_disp = 0.0_f32;
    let mut end_idx = n.saturating_sub(1);
    for i in start_idx..n {
        let disp: f32 = tracks
            .iter()
            .map(|t| {
                let r = t
                    .rotations
                    .get(i)
                    .map_or(0.0, |&q| 1.0 - quat_dot(t.rotations[0], q).abs());
                let tr = t
                    .translations
                    .get(i)
                    .map_or(0.0, |&v| vec3_dist(t.translations[0], v));
                r + tr
            })
            .sum();
        if disp > best_disp + 1e-4 {
            best_disp = disp;
            end_idx = i;
        }
    }

    let t_start = ref_times[start_idx];
    let t_end = ref_times[end_idx];
    let span = (t_end - t_start).max(1e-6);

    tracks
        .iter()
        .map(|t| {
            let mut rotation_keys = Vec::new();
            if !t.rotations.is_empty() {
                for i in start_idx..=end_idx.min(t.rot_times.len().saturating_sub(1)) {
                    let p = ((t.rot_times[i] - t_start) / span).clamp(0.0, 1.0);
                    rotation_keys.push((p, quat_normalize(t.rotations[i])));
                }
            }
            let mut translation_keys = Vec::new();
            if !t.translations.is_empty() {
                for i in start_idx..=end_idx.min(t.trans_times.len().saturating_sub(1)) {
                    let p = ((t.trans_times[i] - t_start) / span).clamp(0.0, 1.0);
                    translation_keys.push((p, t.translations[i]));
                }
            }
            DeployTrack {
                node_idx: t.node_idx,
                rotation_keys,
                translation_keys,
            }
        })
        .collect()
}

/// GPU-uploaded static sub-models grouped by tinting role.
struct ModelGroup {
    primary_armor: Vec<Model>,
    secondary_armor: Vec<Model>,
    fixed_details: Vec<Model>,
    emissive: Vec<Model>,
}

impl ModelGroup {
    fn upload(
        rl: &mut RaylibHandle,
        thread: &RaylibThread,
        buckets: &MeshBuckets,
        lit_shader: Option<&Shader>,
        default_shader: &mut Option<ffi::Shader>,
    ) -> Self {
        Self {
            primary_armor: upload_batches(rl, thread, &buckets.primary_armor, lit_shader, default_shader),
            secondary_armor: upload_batches(rl, thread, &buckets.secondary_armor, lit_shader, default_shader),
            fixed_details: upload_batches(rl, thread, &buckets.fixed_details, lit_shader, default_shader),
            // Emissive lamps, beacons, and optics use the default unlit shader so they glow cleanly.
            emissive: upload_batches(rl, thread, &buckets.emissive, None, &mut None),
        }
    }

    fn draw(
        &self,
        d3: &mut impl RaylibDraw3D,
        ground: Vector3,
        yaw: f32,
        color: Color,
        selected: bool,
    ) {
        let axis = Vector3::new(0.0, 1.0, 0.0);
        let angle_deg = yaw.to_degrees();
        let scale = Vector3::one();
        let secondary = darken_armor(color);
        let detail_tint = detail_tint_for(selected);

        for model in &self.primary_armor {
            d3.draw_model_ex(model, ground, axis, angle_deg, scale, color);
        }
        for model in &self.secondary_armor {
            d3.draw_model_ex(model, ground, axis, angle_deg, scale, secondary);
        }
        for model in &self.fixed_details {
            d3.draw_model_ex(model, ground, axis, angle_deg, scale, detail_tint);
        }
        for model in &self.emissive {
            d3.draw_model_ex(model, ground, axis, angle_deg, scale, Color::WHITE);
        }
    }

    fn draw_with_local_transform(
        &self,
        local_transform: ffi::Matrix,
        ground: Vector3,
        yaw: f32,
        color: Color,
        selected: bool,
    ) {
        let axis: ffi::Vector3 = Vector3::new(0.0, 1.0, 0.0).into();
        let pos: ffi::Vector3 = ground.into();
        let scale: ffi::Vector3 = Vector3::one().into();
        let angle_deg = yaw.to_degrees();
        let secondary = darken_armor(color);
        let detail_tint = detail_tint_for(selected);

        let draw_slice = |models: &[Model], tint: Color| {
            let tint: ffi::Color = tint.into();
            for model in models {
                // `DrawModelEx` takes `ffi::Model` by value and composes `model.transform`
                // (local pivot rotation + offset) before the world yaw/position transform.
                let mut raw = *model.as_ref();
                raw.transform = local_transform;
                unsafe {
                    ffi::DrawModelEx(raw, pos, axis, angle_deg, scale, tint);
                }
            }
        };

        draw_slice(&self.primary_armor, color);
        draw_slice(&self.secondary_armor, secondary);
        draw_slice(&self.fixed_details, detail_tint);
        draw_slice(&self.emissive, Color::WHITE);
    }

    fn restore_default_shader(&mut self, default_shader: ffi::Shader) {
        for model in self
            .primary_armor
            .iter_mut()
            .chain(&mut self.secondary_armor)
            .chain(&mut self.fixed_details)
        {
            if let Some(mat) = model.materials_mut().first_mut() {
                mat.as_mut().shader = default_shader;
            }
        }
    }
}

struct ArticulatedPart {
    parent: Option<usize>,
    base_translation: [f32; 3],
    base_rotation: [f32; 4],
    rotation_keys: Vec<(f32, [f32; 4])>,
    translation_keys: Vec<(f32, [f32; 3])>,
    models: ModelGroup,
}

struct RawTrsTrack {
    node_idx: usize,
    rot_times: Vec<f32>,
    rotations: Vec<[f32; 4]>,
    trans_times: Vec<f32>,
    translations: Vec<[f32; 3]>,
    scale_times: Vec<f32>,
    scales: Vec<[f32; 3]>,
}

fn parse_trs_tracks(
    root: &Json,
    accessors: &[Json],
    buffer_views: &[Json],
    bin: &[u8],
) -> Result<Vec<RawTrsTrack>, String> {
    let mut tracks: Vec<RawTrsTrack> = Vec::new();
    let Some(animations) = root.get("animations").and_then(Json::as_arr) else {
        return Ok(tracks);
    };
    for anim in animations {
        let Some(channels) = anim.get("channels").and_then(Json::as_arr) else {
            continue;
        };
        let Some(samplers) = anim.get("samplers").and_then(Json::as_arr) else {
            continue;
        };
        for ch in channels {
            let Some(target) = ch.get("target") else { continue };
            let Some(path) = target.get("path").and_then(Json::as_str) else { continue };
            if path != "rotation" && path != "translation" && path != "scale" {
                continue;
            }
            let Some(node_idx) = target.get("node").and_then(Json::as_usize) else {
                continue;
            };
            let Some(samp_idx) = ch.get("sampler").and_then(Json::as_usize) else {
                continue;
            };
            let Some(samp) = samplers.get(samp_idx) else {
                continue;
            };
            let Some(in_acc) = samp.get("input").and_then(Json::as_usize) else {
                continue;
            };
            let Some(out_acc) = samp.get("output").and_then(Json::as_usize) else {
                continue;
            };
            let times = read_scalar_f32_accessor(accessors, buffer_views, bin, in_acc)?;
            if times.is_empty() {
                continue;
            }
            let entry_idx = match tracks.iter().position(|t| t.node_idx == node_idx) {
                Some(idx) => idx,
                None => {
                    tracks.push(RawTrsTrack {
                        node_idx,
                        rot_times: Vec::new(),
                        rotations: Vec::new(),
                        trans_times: Vec::new(),
                        translations: Vec::new(),
                        scale_times: Vec::new(),
                        scales: Vec::new(),
                    });
                    tracks.len() - 1
                }
            };
            match path {
                "rotation" => {
                    let quats = read_vec4_accessor(accessors, buffer_views, bin, out_acc)?;
                    if times.len() == quats.len() {
                        tracks[entry_idx].rot_times = times;
                        tracks[entry_idx].rotations = quats;
                    }
                }
                "translation" => {
                    let trans = read_vec3_accessor(accessors, buffer_views, bin, out_acc)?;
                    if times.len() == trans.len() {
                        tracks[entry_idx].trans_times = times;
                        tracks[entry_idx].translations = trans;
                    }
                }
                "scale" => {
                    let scales = read_vec3_accessor(accessors, buffer_views, bin, out_acc)?;
                    if times.len() == scales.len() {
                        tracks[entry_idx].scale_times = times;
                        tracks[entry_idx].scales = scales;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(tracks)
}

fn slice_trs_clip(track: &RawTrsTrack, start_idx: usize, end_idx: usize) -> SoldierClipTracks {
    let slice_v3 = |times: &[f32], vals: &[[f32; 3]]| -> Vec<(f32, [f32; 3])> {
        if times.is_empty() || vals.is_empty() || start_idx >= times.len() {
            return Vec::new();
        }
        let end = end_idx.min(times.len() - 1).min(vals.len() - 1);
        let t0 = times[start_idx];
        let span = (times[end] - t0).max(1e-6);
        (start_idx..=end)
            .map(|i| (((times[i] - t0) / span).clamp(0.0, 1.0), vals[i]))
            .collect()
    };
    let slice_q = |times: &[f32], vals: &[[f32; 4]]| -> Vec<(f32, [f32; 4])> {
        if times.is_empty() || vals.is_empty() || start_idx >= times.len() {
            return Vec::new();
        }
        let end = end_idx.min(times.len() - 1).min(vals.len() - 1);
        let t0 = times[start_idx];
        let span = (times[end] - t0).max(1e-6);
        (start_idx..=end)
            .map(|i| (((times[i] - t0) / span).clamp(0.0, 1.0), quat_normalize(vals[i])))
            .collect()
    };
    SoldierClipTracks {
        translation_keys: slice_v3(&track.trans_times, &track.translations),
        rotation_keys: slice_q(&track.rot_times, &track.rotations),
        scale_keys: slice_v3(&track.scale_times, &track.scales),
    }
}

struct SoldierPart {
    parent: Option<usize>,
    base_translation: [f32; 3],
    base_rotation: [f32; 4],
    base_scale: [f32; 3],
    run: SoldierClipTracks,
    idle_translation: [f32; 3],
    idle_rotation: [f32; 4],
    idle_scale: [f32; 3],
    shoot: SoldierClipTracks,
    models: ModelGroup,
}

#[derive(Clone, Copy)]
struct SoldierVisualState {
    yaw: f32,
    run_phase: f32,
    last_pos: (f32, f32),
    moving: bool,
}

struct ScoutModel {
    body: ModelGroup,
    front_axle_pivot: [f32; 3],
    front_axle: ModelGroup,
    rear_axle_pivot: [f32; 3],
    rear_axle: ModelGroup,
    wheel_radius: f32,
    turret_pivot: [f32; 3],
    turret: ModelGroup,
    turret_recoil_keys: Vec<(f32, f32)>,
    gunner_base_translation: [f32; 3],
    gunner_mount_translation_keys: Vec<(f32, [f32; 3])>,
    gunner_mount_scale_keys: Vec<(f32, [f32; 3])>,
    gunner: ModelGroup,
    muzzle_flash_pivot: [f32; 3],
    muzzle_flash_scale_keys: Vec<(f32, [f32; 3])>,
    muzzle_flash: ModelGroup,
}

impl ScoutModel {
    fn restore_default_shader(&mut self, default_shader: ffi::Shader) {
        self.body.restore_default_shader(default_shader);
        self.front_axle.restore_default_shader(default_shader);
        self.rear_axle.restore_default_shader(default_shader);
        self.turret.restore_default_shader(default_shader);
        self.gunner.restore_default_shader(default_shader);
        self.muzzle_flash.restore_default_shader(default_shader);
    }
}

#[derive(Clone, Copy)]
struct ScoutVisualState {
    hull_yaw: f32,
    wheel_angle: f32,
    turret_local_yaw: f32,
    mount_progress: f32,
    last_pos: (f32, f32),
}

struct TransporterAxle {
    pivot: [f32; 3],
    models: ModelGroup,
}

struct TransporterModel {
    body: ModelGroup,
    axles: Vec<TransporterAxle>,
    wheel_radius: f32,
}

impl TransporterModel {
    fn restore_default_shader(&mut self, default_shader: ffi::Shader) {
        self.body.restore_default_shader(default_shader);
        for axle in &mut self.axles {
            axle.models.restore_default_shader(default_shader);
        }
    }
}

#[derive(Clone, Copy)]
struct TransporterVisualState {
    wheel_angle: f32,
    last_pos: (f32, f32),
}

fn darken_armor(color: Color) -> Color {
    Color::new(
        color.r / 2 + color.r / 4,
        color.g / 2 + color.g / 4,
        color.b / 2 + color.b / 4,
        color.a,
    )
}

fn detail_tint_for(selected: bool) -> Color {
    if selected {
        Color::new(185, 255, 195, 255)
    } else {
        Color::WHITE
    }
}

/// Owns GPU-uploaded 3D asset models and their shared lighting shader.
pub struct UnitModels {
    light_tank: ModelGroup,
    heavy_tank: ModelGroup,
    rocket_launcher_base: ModelGroup,
    rocket_launcher_rockets: Vec<ModelGroup>,
    artillery_base: ModelGroup,
    artillery_parts: Vec<ArticulatedPart>,
    soldier_base: ModelGroup,
    soldier_parts: Vec<SoldierPart>,
    soldier_states: HashMap<Entity, SoldierVisualState>,
    scout: ScoutModel,
    scout_states: HashMap<Entity, ScoutVisualState>,
    transporter: TransporterModel,
    transporter_states: HashMap<Entity, TransporterVisualState>,
    default_shader: Option<ffi::Shader>,
    // Declared after models so Drop can restore `default_shader` before models unload
    // and then drop `_lit_shader` cleanly once.
    _lit_shader: Option<Shader>,
}

impl UnitModels {
    pub fn new(rl: &mut RaylibHandle, thread: &RaylibThread) -> Self {
        let light_bytes = std::fs::read(LIGHT_TANK_PATH)
            .unwrap_or_else(|e| panic!("failed to read {LIGHT_TANK_PATH}: {e}"));
        let light_set = parse_light_tank_glb(&light_bytes)
            .unwrap_or_else(|e| panic!("failed to parse {LIGHT_TANK_PATH}: {e}"));

        let heavy_bytes = std::fs::read(HEAVY_TANK_PATH)
            .unwrap_or_else(|e| panic!("failed to read {HEAVY_TANK_PATH}: {e}"));
        let heavy_set = parse_heavy_tank_glb(&heavy_bytes)
            .unwrap_or_else(|e| panic!("failed to parse {HEAVY_TANK_PATH}: {e}"));

        let rocket_bytes = std::fs::read(ROCKET_LAUNCHER_PATH)
            .unwrap_or_else(|e| panic!("failed to read {ROCKET_LAUNCHER_PATH}: {e}"));
        let rocket_set = parse_rocket_launcher_glb(&rocket_bytes)
            .unwrap_or_else(|e| panic!("failed to parse {ROCKET_LAUNCHER_PATH}: {e}"));

        let art_bytes = std::fs::read(ARTILLERY_PATH)
            .unwrap_or_else(|e| panic!("failed to read {ARTILLERY_PATH}: {e}"));
        let art_set = parse_artillery_glb(&art_bytes)
            .unwrap_or_else(|e| panic!("failed to parse {ARTILLERY_PATH}: {e}"));

        let soldier_bytes = std::fs::read(SOLDIER_PATH)
            .unwrap_or_else(|e| panic!("failed to read {SOLDIER_PATH}: {e}"));
        let soldier_set = parse_soldier_glb(&soldier_bytes)
            .unwrap_or_else(|e| panic!("failed to parse {SOLDIER_PATH}: {e}"));

        let scout_bytes = std::fs::read(SCOUT_PATH)
            .unwrap_or_else(|e| panic!("failed to read {SCOUT_PATH}: {e}"));
        let scout_set = parse_scout_glb(&scout_bytes)
            .unwrap_or_else(|e| panic!("failed to parse {SCOUT_PATH}: {e}"));

        let transporter_bytes = std::fs::read(TRANSPORTER_PATH)
            .unwrap_or_else(|e| panic!("failed to read {TRANSPORTER_PATH}: {e}"));
        let transporter_set = parse_transporter_glb(&transporter_bytes)
            .unwrap_or_else(|e| panic!("failed to parse {TRANSPORTER_PATH}: {e}"));

        let lit_shader = rl
            .load_shader_from_memory(
                thread,
                Some(UNIT_MODEL_VERTEX_SHADER),
                Some(UNIT_MODEL_FRAGMENT_SHADER),
            )
            .ok()
            .filter(|s| unsafe {
                let raw = *s.as_ref();
                ffi::IsShaderValid(raw) && raw.id != ffi::rlGetShaderIdDefault()
            });

        let mut default_shader = None;
        let light_buckets = MeshBuckets {
            primary_armor: light_set.primary_armor,
            secondary_armor: light_set.secondary_armor,
            fixed_details: light_set.fixed_details,
            emissive: light_set.emissive,
        };
        let light_tank =
            ModelGroup::upload(rl, thread, &light_buckets, lit_shader.as_ref(), &mut default_shader);
        let heavy_buckets = MeshBuckets {
            primary_armor: heavy_set.primary_armor,
            secondary_armor: heavy_set.secondary_armor,
            fixed_details: heavy_set.fixed_details,
            emissive: heavy_set.emissive,
        };
        let heavy_tank =
            ModelGroup::upload(rl, thread, &heavy_buckets, lit_shader.as_ref(), &mut default_shader);
        let rocket_launcher_base = ModelGroup::upload(
            rl,
            thread,
            &rocket_set.base,
            lit_shader.as_ref(),
            &mut default_shader,
        );
        let rocket_launcher_rockets = rocket_set
            .rockets
            .iter()
            .map(|r| ModelGroup::upload(rl, thread, r, lit_shader.as_ref(), &mut default_shader))
            .collect();
        let artillery_base =
            ModelGroup::upload(rl, thread, &art_set.base, lit_shader.as_ref(), &mut default_shader);
        let artillery_parts = art_set
            .parts
            .into_iter()
            .map(|p| ArticulatedPart {
                parent: p.parent,
                base_translation: p.base_translation,
                base_rotation: p.base_rotation,
                rotation_keys: p.rotation_keys,
                translation_keys: p.translation_keys,
                models: ModelGroup::upload(
                    rl,
                    thread,
                    &p.meshes,
                    lit_shader.as_ref(),
                    &mut default_shader,
                ),
            })
            .collect();
        let soldier_base =
            ModelGroup::upload(rl, thread, &soldier_set.base, lit_shader.as_ref(), &mut default_shader);
        let soldier_parts = soldier_set
            .parts
            .into_iter()
            .map(|p| SoldierPart {
                parent: p.parent,
                base_translation: p.base_translation,
                base_rotation: p.base_rotation,
                base_scale: p.base_scale,
                run: p.run,
                idle_translation: p.idle_translation,
                idle_rotation: p.idle_rotation,
                idle_scale: p.idle_scale,
                shoot: p.shoot,
                models: ModelGroup::upload(
                    rl,
                    thread,
                    &p.meshes,
                    lit_shader.as_ref(),
                    &mut default_shader,
                ),
            })
            .collect();
        let scout = ScoutModel {
            body: ModelGroup::upload(rl, thread, &scout_set.body, lit_shader.as_ref(), &mut default_shader),
            front_axle_pivot: scout_set.front_axle_pivot,
            front_axle: ModelGroup::upload(
                rl,
                thread,
                &scout_set.front_axle,
                lit_shader.as_ref(),
                &mut default_shader,
            ),
            rear_axle_pivot: scout_set.rear_axle_pivot,
            rear_axle: ModelGroup::upload(
                rl,
                thread,
                &scout_set.rear_axle,
                lit_shader.as_ref(),
                &mut default_shader,
            ),
            wheel_radius: scout_set.wheel_radius,
            turret_pivot: scout_set.turret_pivot,
            turret: ModelGroup::upload(rl, thread, &scout_set.turret, lit_shader.as_ref(), &mut default_shader),
            turret_recoil_keys: scout_set.turret_recoil_keys,
            gunner_base_translation: scout_set.gunner_base_translation,
            gunner_mount_translation_keys: scout_set.gunner_mount_translation_keys,
            gunner_mount_scale_keys: scout_set.gunner_mount_scale_keys,
            gunner: ModelGroup::upload(rl, thread, &scout_set.gunner, lit_shader.as_ref(), &mut default_shader),
            muzzle_flash_pivot: scout_set.muzzle_flash_pivot,
            muzzle_flash_scale_keys: scout_set.muzzle_flash_scale_keys,
            muzzle_flash: ModelGroup::upload(
                rl,
                thread,
                &scout_set.muzzle_flash,
                lit_shader.as_ref(),
                &mut default_shader,
            ),
        };
        let transporter = TransporterModel {
            body: ModelGroup::upload(
                rl,
                thread,
                &transporter_set.body,
                lit_shader.as_ref(),
                &mut default_shader,
            ),
            axles: transporter_set
                .axles
                .into_iter()
                .map(|a| TransporterAxle {
                    pivot: a.pivot,
                    models: ModelGroup::upload(
                        rl,
                        thread,
                        &a.meshes,
                        lit_shader.as_ref(),
                        &mut default_shader,
                    ),
                })
                .collect(),
            wheel_radius: transporter_set.wheel_radius,
        };

        Self {
            light_tank,
            heavy_tank,
            rocket_launcher_base,
            rocket_launcher_rockets,
            artillery_base,
            artillery_parts,
            soldier_base,
            soldier_parts,
            soldier_states: HashMap::new(),
            scout,
            scout_states: HashMap::new(),
            transporter,
            transporter_states: HashMap::new(),
            default_shader,
            _lit_shader: lit_shader,
        }
    }

    /// Updates visual facing yaw and distance-driven run-cycle phase for all living Soldiers.
    /// Must be called once per frame before `draw_units`.
    pub fn update_soldier_anims(&mut self, world: &World, dt: f32) {
        self.soldier_states
            .retain(|&e, _| world.entities.is_alive(e) && world.kinds.get(e) == Some(&UnitKind::Soldier));

        for (e, &pos) in world.positions.iter() {
            if world.kinds.get(e) != Some(&UnitKind::Soldier) {
                continue;
            }
            let prev_tick = world.prev_positions.get(e).map_or(pos, |p| p.0);
            let tick_dx = pos.x - prev_tick.x;
            let tick_dz = pos.z - prev_tick.z;
            let tick_dist = (tick_dx * tick_dx + tick_dz * tick_dz).sqrt();

            let state = self.soldier_states.entry(e).or_insert_with(|| {
                let default_yaw = if tick_dist > 1e-4 {
                    tick_dx.atan2(tick_dz)
                } else {
                    match world.owners.get(e).map(|o| o.0) {
                        Some(0) => 0.0,
                        _ => std::f32::consts::PI,
                    }
                };
                SoldierVisualState {
                    yaw: default_yaw,
                    // Offset each soldier's initial stride phase so squads don't march in lockstep.
                    run_phase: ((e.index as f32) * 0.37).fract(),
                    last_pos: (pos.x, pos.z),
                    moving: false,
                }
            });

            // Advance stride smoothly using actual frame-to-frame velocity (or sim tick velocity)
            let frame_dx = pos.x - state.last_pos.0;
            let frame_dz = pos.z - state.last_pos.1;
            let frame_dist = (frame_dx * frame_dx + frame_dz * frame_dz).sqrt();
            state.last_pos = (pos.x, pos.z);

            let is_moving = tick_dist > 1e-3 || frame_dist > 1e-4;
            state.moving = is_moving;
            if is_moving {
                // ~0.78 run cycles per world unit matches Soldier's scaled stride length at 2.0 u/s.
                let step = if frame_dist > 1e-5 {
                    frame_dist * 0.78
                } else {
                    (tick_dist * crate::config::TICK_RATE * dt) * 0.78
                };
                state.run_phase = (state.run_phase + step).rem_euclid(1.0);
            }

            // Face target while engaged/firing; otherwise face direction of travel.
            let weapon = world.weapons.get(e);
            let aiming = weapon.is_some_and(|w| w.cooldown_ticks > 0 || w.engaged);
            let target_yaw = if aiming {
                weapon.and_then(|w| w.aim_yaw)
            } else if tick_dist > 1e-3 {
                Some(tick_dx.atan2(tick_dz))
            } else if frame_dist > 1e-4 {
                Some(frame_dx.atan2(frame_dz))
            } else {
                None
            };

            if let Some(ty) = target_yaw {
                let turn_rate = if aiming { 24.0 } else { 16.0 };
                let (next, _, _) = Facing(state.yaw).step_toward(Facing(ty), turn_rate * dt);
                state.yaw = next.0;
            }
        }
    }

    /// Returns `(visual_yaw, is_moving, run_phase)` for a Soldier entity.
    pub fn soldier_visual(&self, e: Entity) -> (f32, bool, f32) {
        self.soldier_states
            .get(&e)
            .map_or((0.0, false, 0.0), |s| (s.yaw, s.moving, s.run_phase))
    }

    /// Updates visual chassis yaw, wheel spin, roof gunner mounting transition, and roof MG turret
    /// aim yaw for all living Scout jeeps. Must be called once per frame before `draw_units`.
    pub fn update_scout_anims(&mut self, world: &World, dt: f32) {
        self.scout_states
            .retain(|&e, _| world.entities.is_alive(e) && world.kinds.get(e) == Some(&UnitKind::Scout));

        let wheel_radius = self.scout.wheel_radius.max(0.02);

        for (e, &pos) in world.positions.iter() {
            if world.kinds.get(e) != Some(&UnitKind::Scout) {
                continue;
            }
            let prev_tick = world.prev_positions.get(e).map_or(pos, |p| p.0);
            let tick_dx = pos.x - prev_tick.x;
            let tick_dz = pos.z - prev_tick.z;
            let tick_dist = (tick_dx * tick_dx + tick_dz * tick_dz).sqrt();

            let weapon = world.weapons.get(e);
            let want_mounted = world.is_scout_mounted(e);

            let state = self.scout_states.entry(e).or_insert_with(|| {
                let default_yaw = if tick_dist > 1e-4 {
                    tick_dx.atan2(tick_dz)
                } else {
                    match world.owners.get(e).map(|o| o.0) {
                        Some(0) => 0.0,
                        _ => std::f32::consts::PI,
                    }
                };
                ScoutVisualState {
                    hull_yaw: default_yaw,
                    wheel_angle: 0.0,
                    turret_local_yaw: 0.0,
                    mount_progress: if want_mounted { 1.0 } else { 0.0 },
                    last_pos: (pos.x, pos.z),
                }
            });

            let frame_dx = pos.x - state.last_pos.0;
            let frame_dz = pos.z - state.last_pos.1;
            let frame_dist = (frame_dx * frame_dx + frame_dz * frame_dz).sqrt();
            state.last_pos = (pos.x, pos.z);

            let is_moving = tick_dist > 1e-3 || frame_dist > 1e-4;
            if is_moving {
                let travel = if frame_dist > 1e-5 {
                    frame_dist
                } else {
                    tick_dist * crate::config::TICK_RATE * dt
                };
                state.wheel_angle = (state.wheel_angle + travel / wheel_radius)
                    .rem_euclid(std::f32::consts::TAU);

                let move_yaw = if tick_dist > 1e-3 {
                    tick_dx.atan2(tick_dz)
                } else {
                    frame_dx.atan2(frame_dz)
                };
                let (next_hull, _, _) = Facing(state.hull_yaw).step_toward(Facing(move_yaw), 10.0 * dt);
                state.hull_yaw = next_hull.0;
            }

            // Smoothly pop the roof gunner up when a Soldier mounts, or duck back into the empty
            // roof hatch immediately when dismounted.
            if want_mounted {
                state.mount_progress = (state.mount_progress + dt / 0.42).min(1.0);
            } else {
                state.mount_progress = (state.mount_progress - dt / 0.33).max(0.0);
            }

            // Track target with the roof .50-cal MG when engaged/firing; otherwise re-center forward.
            let aiming = weapon.is_some_and(|w| w.engaged || w.cooldown_ticks > 0);
            let desired_local_yaw = if aiming {
                weapon
                    .and_then(|w| w.aim_yaw)
                    .map_or(0.0, |ay| ay - state.hull_yaw)
            } else {
                0.0
            };
            let turret_turn_rate = if aiming { 14.0 } else { 5.0 };
            let (next_turret, _, _) =
                Facing(state.turret_local_yaw).step_toward(Facing(desired_local_yaw), turret_turn_rate * dt);
            state.turret_local_yaw = next_turret.0;
        }
    }

    /// Returns `(hull_yaw, wheel_angle, turret_local_yaw, mount_progress)` for a Scout entity.
    pub fn scout_visual(&self, e: Entity) -> (f32, f32, f32, f32) {
        self.scout_states
            .get(&e)
            .map_or((0.0, 0.0, 0.0, 0.0), |s| {
                (s.hull_yaw, s.wheel_angle, s.turret_local_yaw, s.mount_progress)
            })
    }

    /// Updates distance-driven 8x8 wheel spin angles for all living Transporters.
    /// Must be called once per frame before `draw_units`.
    pub fn update_transporter_anims(&mut self, world: &World, dt: f32) {
        self.transporter_states.retain(|&e, _| {
            world.entities.is_alive(e) && world.kinds.get(e) == Some(&UnitKind::Transporter)
        });

        let wheel_radius = self.transporter.wheel_radius.max(0.02);

        for (e, &pos) in world.positions.iter() {
            if world.kinds.get(e) != Some(&UnitKind::Transporter) {
                continue;
            }
            let prev_tick = world.prev_positions.get(e).map_or(pos, |p| p.0);
            let tick_dist = (pos.x - prev_tick.x).hypot(pos.z - prev_tick.z);

            let state = self.transporter_states.entry(e).or_insert(TransporterVisualState {
                wheel_angle: 0.0,
                last_pos: (pos.x, pos.z),
            });

            let frame_dist = (pos.x - state.last_pos.0).hypot(pos.z - state.last_pos.1);
            state.last_pos = (pos.x, pos.z);

            if tick_dist > 1e-3 || frame_dist > 1e-4 {
                let travel = if frame_dist > 1e-5 {
                    frame_dist
                } else {
                    tick_dist * crate::config::TICK_RATE * dt
                };
                state.wheel_angle = (state.wheel_angle + travel / wheel_radius)
                    .rem_euclid(std::f32::consts::TAU);
            }
        }
    }

    /// Returns the current wheel spin angle (radians around local `+X`) for a Transporter entity.
    pub fn transporter_wheel_angle(&self, e: Entity) -> f32 {
        self.transporter_states.get(&e).map_or(0.0, |s| s.wheel_angle)
    }

    pub fn draw_light_tank(
        &self,
        d3: &mut impl RaylibDraw3D,
        ground: Vector3,
        yaw: f32,
        color: Color,
        selected: bool,
    ) {
        self.light_tank.draw(d3, ground, yaw, color, selected);
    }

    pub fn draw_heavy_tank(
        &self,
        d3: &mut impl RaylibDraw3D,
        ground: Vector3,
        yaw: f32,
        color: Color,
        selected: bool,
    ) {
        self.heavy_tank.draw(d3, ground, yaw, color, selected);
    }

    /// Draws the 6-wheel Rocket Launcher truck plus the currently loaded rockets (`0..=12`)
    /// inside its 12 launch tubes.
    pub fn draw_rocket_launcher(
        &self,
        d3: &mut impl RaylibDraw3D,
        ground: Vector3,
        yaw: f32,
        color: Color,
        selected: bool,
        ammo: u32,
    ) {
        self.rocket_launcher_base.draw(d3, ground, yaw, color, selected);
        let loaded = (ammo as usize).min(self.rocket_launcher_rockets.len());
        for rocket in &self.rocket_launcher_rockets[..loaded] {
            rocket.draw(d3, ground, yaw, color, selected);
        }
    }

    /// Draws the Artillery model with its anchor mechanism (side jacks, rear recoil spades,
    /// front travel lock, barrel elevation, and telescoping barrel slide) posed at `deploy_progress`
    /// in `[0.0, 1.0]`.
    pub fn draw_artillery(
        &self,
        d3: &mut impl RaylibDraw3D,
        ground: Vector3,
        yaw: f32,
        color: Color,
        selected: bool,
        deploy_progress: f32,
    ) {
        let p = deploy_progress.clamp(0.0, 1.0);
        self.artillery_base.draw(d3, ground, yaw, color, selected);
        let mut world_mats: Vec<Mat4> = Vec::with_capacity(self.artillery_parts.len());
        for part in &self.artillery_parts {
            let t = if part.translation_keys.is_empty() {
                part.base_translation
            } else {
                sample_vec3_track(&part.translation_keys, p)
            };
            let q = if part.rotation_keys.is_empty() {
                part.base_rotation
            } else {
                sample_quat_track(&part.rotation_keys, p)
            };
            let local = pivot_local_matrix(t, q);
            let world = match part.parent {
                Some(pi) => mat4_mul(world_mats[pi], local),
                None => local,
            };
            world_mats.push(world);
            part.models.draw_with_local_transform(
                mat4_to_raylib_matrix(world),
                ground,
                yaw,
                color,
                selected,
            );
        }
    }

    /// Draws the articulated Soldier posed in Idle, Running, or Shooting (with muzzle flash).
    pub fn draw_soldier(
        &self,
        d3: &mut impl RaylibDraw3D,
        ground: Vector3,
        yaw: f32,
        color: Color,
        selected: bool,
        anim: SoldierAnimState,
    ) {
        self.soldier_base.draw(d3, ground, yaw, color, selected);
        let mut world_mats: Vec<Mat4> = Vec::with_capacity(self.soldier_parts.len());
        for part in &self.soldier_parts {
            let (t, q, s) = match anim {
                SoldierAnimState::Idle => (part.idle_translation, part.idle_rotation, part.idle_scale),
                SoldierAnimState::Running { phase } => {
                    let p = phase.rem_euclid(1.0);
                    (
                        if part.run.translation_keys.is_empty() {
                            part.base_translation
                        } else {
                            sample_vec3_track(&part.run.translation_keys, p)
                        },
                        if part.run.rotation_keys.is_empty() {
                            part.base_rotation
                        } else {
                            sample_quat_track(&part.run.rotation_keys, p)
                        },
                        if part.run.scale_keys.is_empty() {
                            part.base_scale
                        } else {
                            sample_vec3_track(&part.run.scale_keys, p)
                        },
                    )
                }
                SoldierAnimState::Shooting { progress } => {
                    let p = progress.clamp(0.0, 1.0);
                    (
                        if part.shoot.translation_keys.is_empty() {
                            part.idle_translation
                        } else {
                            sample_vec3_track(&part.shoot.translation_keys, p)
                        },
                        if part.shoot.rotation_keys.is_empty() {
                            part.idle_rotation
                        } else {
                            sample_quat_track(&part.shoot.rotation_keys, p)
                        },
                        if part.shoot.scale_keys.is_empty() {
                            part.idle_scale
                        } else {
                            sample_vec3_track(&part.shoot.scale_keys, p)
                        },
                    )
                }
            };
            let local = pivot_local_matrix_trs(t, q, s);
            let world = match part.parent {
                Some(pi) => mat4_mul(world_mats[pi], local),
                None => local,
            };
            world_mats.push(world);
            // Skip zero-scaled parts (e.g. muzzle flash when not firing).
            if s[0].abs() < 1e-4 && s[1].abs() < 1e-4 && s[2].abs() < 1e-4 {
                continue;
            }
            part.models.draw_with_local_transform(
                mat4_to_raylib_matrix(world),
                ground,
                yaw,
                color,
                selected,
            );
        }
    }

    /// Draws the Armored Scout Jeep with spinning axles, roof MG turret yaw/recoil,
    /// empty vs. mounted roof gunner state, and emissive muzzle flash.
    pub fn draw_scout(
        &self,
        d3: &mut impl RaylibDraw3D,
        ground: Vector3,
        yaw: f32,
        color: Color,
        selected: bool,
        anim: ScoutAnimState,
    ) {
        self.scout.body.draw(d3, ground, yaw, color, selected);
        let xforms = eval_scout_transforms(
            self.scout.front_axle_pivot,
            self.scout.rear_axle_pivot,
            self.scout.turret_pivot,
            &self.scout.turret_recoil_keys,
            self.scout.gunner_base_translation,
            &self.scout.gunner_mount_translation_keys,
            &self.scout.gunner_mount_scale_keys,
            self.scout.muzzle_flash_pivot,
            &self.scout.muzzle_flash_scale_keys,
            anim,
        );
        self.scout.front_axle.draw_with_local_transform(
            mat4_to_raylib_matrix(xforms.front_axle),
            ground,
            yaw,
            color,
            selected,
        );
        self.scout.rear_axle.draw_with_local_transform(
            mat4_to_raylib_matrix(xforms.rear_axle),
            ground,
            yaw,
            color,
            selected,
        );
        self.scout.turret.draw_with_local_transform(
            mat4_to_raylib_matrix(xforms.turret),
            ground,
            yaw,
            color,
            selected,
        );
        if let Some(gunner_mat) = xforms.gunner {
            self.scout.gunner.draw_with_local_transform(
                mat4_to_raylib_matrix(gunner_mat),
                ground,
                yaw,
                color,
                selected,
            );
        }
        if let Some(flash_mat) = xforms.muzzle_flash {
            self.scout.muzzle_flash.draw_with_local_transform(
                mat4_to_raylib_matrix(flash_mat),
                ground,
                yaw,
                color,
                selected,
            );
        }
    }

    /// Draws the 8x8 Military Transport Vehicle with all 4 wheel axles spinning by `wheel_angle`.
    pub fn draw_transporter(
        &self,
        d3: &mut impl RaylibDraw3D,
        ground: Vector3,
        yaw: f32,
        color: Color,
        selected: bool,
        wheel_angle: f32,
    ) {
        self.transporter.body.draw(d3, ground, yaw, color, selected);
        let half_w = wheel_angle * 0.5;
        let q_wheel = [half_w.sin(), 0.0, 0.0, half_w.cos()];
        for axle in &self.transporter.axles {
            let local_mat = pivot_local_matrix(axle.pivot, q_wheel);
            axle.models.draw_with_local_transform(
                mat4_to_raylib_matrix(local_mat),
                ground,
                yaw,
                color,
                selected,
            );
        }
    }
}

impl Drop for UnitModels {
    fn drop(&mut self) {
        // Restore default shader before `Model`s drop so Raylib's `UnloadModel` never
        // double-unloads the shared `lit_shader`.
        if let Some(default_shader) = self.default_shader {
            self.light_tank.restore_default_shader(default_shader);
            self.heavy_tank.restore_default_shader(default_shader);
            self.rocket_launcher_base.restore_default_shader(default_shader);
            for rocket in &mut self.rocket_launcher_rockets {
                rocket.restore_default_shader(default_shader);
            }
            self.artillery_base.restore_default_shader(default_shader);
            for part in &mut self.artillery_parts {
                part.models.restore_default_shader(default_shader);
            }
            self.soldier_base.restore_default_shader(default_shader);
            for part in &mut self.soldier_parts {
                part.models.restore_default_shader(default_shader);
            }
            self.scout.restore_default_shader(default_shader);
            self.transporter.restore_default_shader(default_shader);
        }
    }
}

fn upload_batches(
    rl: &mut RaylibHandle,
    thread: &RaylibThread,
    batches: &[MeshBatch],
    shader: Option<&Shader>,
    default_shader: &mut Option<ffi::Shader>,
) -> Vec<Model> {
    batches
        .iter()
        .filter(|b| !b.vertices.is_empty() && !b.indices.is_empty())
        .map(|b| {
            let mut model = upload_batch(rl, thread, b);
            if let Some(sh) = shader {
                if let Some(mat) = model.materials_mut().first_mut() {
                    if default_shader.is_none() {
                        *default_shader = Some(mat.as_mut().shader);
                    }
                    mat.as_mut().shader = *sh.as_ref();
                }
            }
            model
        })
        .collect()
}

fn upload_batch(rl: &mut RaylibHandle, thread: &RaylibThread, batch: &MeshBatch) -> Model {
    let mut vertices = Vec::with_capacity(batch.vertices.len() * 3);
    let mut normals = Vec::with_capacity(batch.normals.len() * 3);
    let mut colors = Vec::with_capacity(batch.colors.len() * 4);
    for ((v, n), c) in batch
        .vertices
        .iter()
        .zip(batch.normals.iter())
        .zip(batch.colors.iter())
    {
        vertices.extend_from_slice(v);
        normals.extend_from_slice(n);
        colors.extend_from_slice(c);
    }

    unsafe {
        let mut raw: ffi::Mesh = std::mem::zeroed();
        raw.vertexCount = batch.vertices.len() as i32;
        raw.triangleCount = (batch.indices.len() / 3) as i32;
        raw.vertices = mem_alloc_copy(&vertices);
        raw.normals = mem_alloc_copy(&normals);
        raw.colors = mem_alloc_copy(&colors);
        raw.indices = mem_alloc_copy(&batch.indices);

        ffi::UploadMesh(&mut raw, false);

        let weak = WeakMesh::from_raw(raw);
        rl.load_model_from_mesh(thread, weak)
            .expect("failed to create unit model from mesh")
    }
}

unsafe fn mem_alloc_copy<T: Copy>(src: &[T]) -> *mut T {
    let bytes = std::mem::size_of_val(src) as u32;
    let ptr = unsafe { ffi::MemAlloc(bytes) } as *mut T;
    assert!(!ptr.is_null(), "raylib MemAlloc failed");
    unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), ptr, src.len()) };
    ptr
}

// ---------------------------------------------------------------------------
// Minimal GLB binary accessor + matrix helpers (no external crates required)
// ---------------------------------------------------------------------------

type Mat4 = [[f32; 4]; 4];
type Mat3 = [[f32; 3]; 3];

const MAT4_IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

fn mat4_mul(a: Mat4, b: Mat4) -> Mat4 {
    let mut out = [[0.0_f32; 4]; 4];
    for r in 0..4 {
        for c in 0..4 {
            out[r][c] = a[r][0] * b[0][c]
                + a[r][1] * b[1][c]
                + a[r][2] * b[2][c]
                + a[r][3] * b[3][c];
        }
    }
    out
}

fn mat4_transform_point(m: Mat4, p: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + m[0][3],
        m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + m[1][3],
        m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + m[2][3],
    ]
}

fn normal_matrix_3x3(m: Mat4) -> Mat3 {
    // Cofactor matrix of the upper 3x3 equals det * transpose(inverse(M3)), which preserves
    // unit normal directions for any positive-determinant affine transform (including non-uniform scale).
    let a = m[0][0];
    let b = m[0][1];
    let c = m[0][2];
    let d = m[1][0];
    let e = m[1][1];
    let f = m[1][2];
    let g = m[2][0];
    let h = m[2][1];
    let i = m[2][2];
    let cof = [
        [e * i - f * h, f * g - d * i, d * h - e * g],
        [c * h - b * i, a * i - c * g, b * g - a * h],
        [b * f - c * e, c * d - a * f, a * e - b * d],
    ];
    let det = a * cof[0][0] + b * cof[0][1] + c * cof[0][2];
    if det < 0.0 {
        [
            [-cof[0][0], -cof[0][1], -cof[0][2]],
            [-cof[1][0], -cof[1][1], -cof[1][2]],
            [-cof[2][0], -cof[2][1], -cof[2][2]],
        ]
    } else {
        cof
    }
}

fn mat3_mul_vec(m: Mat3, v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-8 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 1.0, 0.0]
    }
}

fn compute_flat_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut accum = vec![[0.0_f32; 3]; positions.len()];
    for tri in indices.chunks_exact(3) {
        let (a, b, c) = (
            positions[tri[0] as usize],
            positions[tri[1] as usize],
            positions[tri[2] as usize],
        );
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        for &idx in tri {
            let acc = &mut accum[idx as usize];
            acc[0] += n[0];
            acc[1] += n[1];
            acc[2] += n[2];
        }
    }
    accum.into_iter().map(normalize3).collect()
}

fn node_transform(node: &Json, zero_rotation: bool) -> Mat4 {
    if let Some(arr) = node.get("matrix").and_then(Json::as_arr) {
        if arr.len() == 16 {
            let mut m = MAT4_IDENTITY;
            for col in 0..4 {
                for row in 0..4 {
                    m[row][col] = arr[col * 4 + row].as_f64().unwrap_or(0.0) as f32;
                }
            }
            return m;
        }
    }

    let mut m = MAT4_IDENTITY;
    if let Some(t) = node.get("translation").and_then(read_f32_array_3) {
        let tm = [
            [1.0, 0.0, 0.0, t[0]],
            [0.0, 1.0, 0.0, t[1]],
            [0.0, 0.0, 1.0, t[2]],
            [0.0, 0.0, 0.0, 1.0],
        ];
        m = mat4_mul(m, tm);
    }
    if !zero_rotation {
        if let Some([x, y, z, w]) = node.get("rotation").and_then(read_f32_array_4) {
            let rm = [
                [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), 0.0],
                [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), 0.0],
                [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ];
            m = mat4_mul(m, rm);
        }
    }
    if let Some(s) = node.get("scale").and_then(read_f32_array_3) {
        let sm = [
            [s[0], 0.0, 0.0, 0.0],
            [0.0, s[1], 0.0, 0.0],
            [0.0, 0.0, s[2], 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        m = mat4_mul(m, sm);
    }
    m
}

fn node_transform_no_scale(node: &Json) -> Mat4 {
    let mut m = MAT4_IDENTITY;
    if let Some(t) = node.get("translation").and_then(read_f32_array_3) {
        let tm = [
            [1.0, 0.0, 0.0, t[0]],
            [0.0, 1.0, 0.0, t[1]],
            [0.0, 0.0, 1.0, t[2]],
            [0.0, 0.0, 0.0, 1.0],
        ];
        m = mat4_mul(m, tm);
    }
    if let Some([x, y, z, w]) = node.get("rotation").and_then(read_f32_array_4) {
        let rm = [
            [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), 0.0],
            [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), 0.0],
            [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        m = mat4_mul(m, rm);
    }
    m
}

fn read_f32_array_3(v: &Json) -> Option<[f32; 3]> {
    let a = v.as_arr()?;
    if a.len() < 3 {
        return None;
    }
    Some([a[0].as_f64()? as f32, a[1].as_f64()? as f32, a[2].as_f64()? as f32])
}

fn read_f32_array_4(v: &Json) -> Option<[f32; 4]> {
    let a = v.as_arr()?;
    if a.len() < 4 {
        return None;
    }
    Some([
        a[0].as_f64()? as f32,
        a[1].as_f64()? as f32,
        a[2].as_f64()? as f32,
        a[3].as_f64()? as f32,
    ])
}

fn read_u32(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

fn read_f32(bytes: &[u8], off: usize) -> f32 {
    f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

fn quat_dot(a: [f32; 4], b: [f32; 4]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
}

fn quat_normalize(q: [f32; 4]) -> [f32; 4] {
    let len = quat_dot(q, q).sqrt();
    if len > 1e-8 {
        [q[0] / len, q[1] / len, q[2] / len, q[3] / len]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

fn quat_slerp(a: [f32; 4], mut b: [f32; 4], t: f32) -> [f32; 4] {
    let mut dot = quat_dot(a, b);
    if dot < 0.0 {
        b = [-b[0], -b[1], -b[2], -b[3]];
        dot = -dot;
    }
    if dot > 0.9995 {
        return quat_normalize([
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
            a[3] + (b[3] - a[3]) * t,
        ]);
    }
    let theta = dot.clamp(-1.0, 1.0).acos();
    let sin_theta = theta.sin();
    let w0 = ((1.0 - t) * theta).sin() / sin_theta;
    let w1 = (t * theta).sin() / sin_theta;
    quat_normalize([
        a[0] * w0 + b[0] * w1,
        a[1] * w0 + b[1] * w1,
        a[2] * w0 + b[2] * w1,
        a[3] * w0 + b[3] * w1,
    ])
}

fn sample_quat_track(keyframes: &[(f32, [f32; 4])], progress: f32) -> [f32; 4] {
    if keyframes.is_empty() {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let p = progress.clamp(0.0, 1.0);
    if p <= keyframes[0].0 || keyframes.len() == 1 {
        return keyframes[0].1;
    }
    let last = keyframes.len() - 1;
    if p >= keyframes[last].0 {
        return keyframes[last].1;
    }
    for w in keyframes.windows(2) {
        let (t0, q0) = w[0];
        let (t1, q1) = w[1];
        if p >= t0 && p <= t1 {
            let span = t1 - t0;
            if span <= 1e-6 {
                return q1;
            }
            return quat_slerp(q0, q1, (p - t0) / span);
        }
    }
    keyframes[last].1
}

fn sample_vec3_track(keyframes: &[(f32, [f32; 3])], progress: f32) -> [f32; 3] {
    if keyframes.is_empty() {
        return [0.0, 0.0, 0.0];
    }
    let p = progress.clamp(0.0, 1.0);
    if p <= keyframes[0].0 || keyframes.len() == 1 {
        return keyframes[0].1;
    }
    let last = keyframes.len() - 1;
    if p >= keyframes[last].0 {
        return keyframes[last].1;
    }
    for w in keyframes.windows(2) {
        let (t0, v0) = w[0];
        let (t1, v1) = w[1];
        if p >= t0 && p <= t1 {
            let span = t1 - t0;
            if span <= 1e-6 {
                return v1;
            }
            let u = (p - t0) / span;
            return [
                v0[0] + (v1[0] - v0[0]) * u,
                v0[1] + (v1[1] - v0[1]) * u,
                v0[2] + (v1[2] - v0[2]) * u,
            ];
        }
    }
    keyframes[last].1
}

fn pivot_local_matrix(pivot: [f32; 3], q: [f32; 4]) -> Mat4 {
    let [x, y, z, w] = quat_normalize(q);
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), pivot[0]],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), pivot[1]],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), pivot[2]],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn pivot_local_matrix_trs(pivot: [f32; 3], q: [f32; 4], scale: [f32; 3]) -> Mat4 {
    let [x, y, z, w] = quat_normalize(q);
    let [sx, sy, sz] = scale;
    [
        [(1.0 - 2.0 * (y * y + z * z)) * sx, (2.0 * (x * y - z * w)) * sy, (2.0 * (x * z + y * w)) * sz, pivot[0]],
        [(2.0 * (x * y + z * w)) * sx, (1.0 - 2.0 * (x * x + z * z)) * sy, (2.0 * (y * z - x * w)) * sz, pivot[1]],
        [(2.0 * (x * z - y * w)) * sx, (2.0 * (y * z + x * w)) * sy, (1.0 - 2.0 * (x * x + y * y)) * sz, pivot[2]],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn mat4_to_raylib_matrix(m: Mat4) -> ffi::Matrix {
    ffi::Matrix {
        m0: m[0][0],
        m4: m[0][1],
        m8: m[0][2],
        m12: m[0][3],
        m1: m[1][0],
        m5: m[1][1],
        m9: m[1][2],
        m13: m[1][3],
        m2: m[2][0],
        m6: m[2][1],
        m10: m[2][2],
        m14: m[2][3],
        m3: m[3][0],
        m7: m[3][1],
        m11: m[3][2],
        m15: m[3][3],
    }
}

fn read_scalar_f32_accessor(
    accessors: &[Json],
    buffer_views: &[Json],
    bin: &[u8],
    acc_idx: usize,
) -> Result<Vec<f32>, String> {
    let acc = accessors.get(acc_idx).ok_or("accessor out of bounds")?;
    let bv_idx = acc
        .get("bufferView")
        .and_then(Json::as_usize)
        .ok_or("accessor missing bufferView")?;
    let bv = buffer_views.get(bv_idx).ok_or("bufferView out of bounds")?;
    let count = acc.get("count").and_then(Json::as_usize).ok_or("accessor missing count")?;
    let comp_type = acc
        .get("componentType")
        .and_then(Json::as_usize)
        .ok_or("accessor missing componentType")?;
    if comp_type != 5126 {
        return Err(format!("expected f32 SCALAR accessor, got componentType {comp_type}"));
    }
    let base_off = bv.get("byteOffset").and_then(Json::as_usize).unwrap_or(0)
        + acc.get("byteOffset").and_then(Json::as_usize).unwrap_or(0);
    let stride = bv.get("byteStride").and_then(Json::as_usize).unwrap_or(4);

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base_off + i * stride;
        if off + 4 > bin.len() {
            return Err("SCALAR accessor reads past BIN buffer".into());
        }
        out.push(read_f32(bin, off));
    }
    Ok(out)
}

fn read_vec4_accessor(
    accessors: &[Json],
    buffer_views: &[Json],
    bin: &[u8],
    acc_idx: usize,
) -> Result<Vec<[f32; 4]>, String> {
    let acc = accessors.get(acc_idx).ok_or("accessor out of bounds")?;
    let bv_idx = acc
        .get("bufferView")
        .and_then(Json::as_usize)
        .ok_or("accessor missing bufferView")?;
    let bv = buffer_views.get(bv_idx).ok_or("bufferView out of bounds")?;
    let count = acc.get("count").and_then(Json::as_usize).ok_or("accessor missing count")?;
    let comp_type = acc
        .get("componentType")
        .and_then(Json::as_usize)
        .ok_or("accessor missing componentType")?;
    if comp_type != 5126 {
        return Err(format!("expected f32 VEC4 accessor, got componentType {comp_type}"));
    }
    let base_off = bv.get("byteOffset").and_then(Json::as_usize).unwrap_or(0)
        + acc.get("byteOffset").and_then(Json::as_usize).unwrap_or(0);
    let stride = bv.get("byteStride").and_then(Json::as_usize).unwrap_or(16);

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base_off + i * stride;
        if off + 16 > bin.len() {
            return Err("VEC4 accessor reads past BIN buffer".into());
        }
        out.push([
            read_f32(bin, off),
            read_f32(bin, off + 4),
            read_f32(bin, off + 8),
            read_f32(bin, off + 12),
        ]);
    }
    Ok(out)
}

fn read_vec3_accessor(
    accessors: &[Json],
    buffer_views: &[Json],
    bin: &[u8],
    acc_idx: usize,
) -> Result<Vec<[f32; 3]>, String> {
    let acc = accessors.get(acc_idx).ok_or("accessor out of bounds")?;
    let bv_idx = acc
        .get("bufferView")
        .and_then(Json::as_usize)
        .ok_or("accessor missing bufferView")?;
    let bv = buffer_views.get(bv_idx).ok_or("bufferView out of bounds")?;
    let count = acc.get("count").and_then(Json::as_usize).ok_or("accessor missing count")?;
    let comp_type = acc
        .get("componentType")
        .and_then(Json::as_usize)
        .ok_or("accessor missing componentType")?;
    if comp_type != 5126 {
        return Err(format!("expected f32 VEC3 accessor, got componentType {comp_type}"));
    }
    let base_off = bv.get("byteOffset").and_then(Json::as_usize).unwrap_or(0)
        + acc.get("byteOffset").and_then(Json::as_usize).unwrap_or(0);
    let stride = bv.get("byteStride").and_then(Json::as_usize).unwrap_or(12);

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base_off + i * stride;
        if off + 12 > bin.len() {
            return Err("VEC3 accessor reads past BIN buffer".into());
        }
        out.push([read_f32(bin, off), read_f32(bin, off + 4), read_f32(bin, off + 8)]);
    }
    Ok(out)
}

fn read_index_accessor(
    accessors: &[Json],
    buffer_views: &[Json],
    bin: &[u8],
    acc_idx: usize,
) -> Result<Vec<u32>, String> {
    let acc = accessors.get(acc_idx).ok_or("index accessor out of bounds")?;
    let bv_idx = acc
        .get("bufferView")
        .and_then(Json::as_usize)
        .ok_or("index accessor missing bufferView")?;
    let bv = buffer_views.get(bv_idx).ok_or("index bufferView out of bounds")?;
    let count = acc.get("count").and_then(Json::as_usize).ok_or("index accessor missing count")?;
    let comp_type = acc
        .get("componentType")
        .and_then(Json::as_usize)
        .ok_or("index accessor missing componentType")?;
    let base_off = bv.get("byteOffset").and_then(Json::as_usize).unwrap_or(0)
        + acc.get("byteOffset").and_then(Json::as_usize).unwrap_or(0);

    let mut out = Vec::with_capacity(count);
    match comp_type {
        5121 => {
            let stride = bv.get("byteStride").and_then(Json::as_usize).unwrap_or(1);
            for i in 0..count {
                let off = base_off + i * stride;
                if off >= bin.len() {
                    return Err("u8 index reads past BIN buffer".into());
                }
                out.push(bin[off] as u32);
            }
        }
        5123 => {
            let stride = bv.get("byteStride").and_then(Json::as_usize).unwrap_or(2);
            for i in 0..count {
                let off = base_off + i * stride;
                if off + 2 > bin.len() {
                    return Err("u16 index reads past BIN buffer".into());
                }
                out.push(u16::from_le_bytes([bin[off], bin[off + 1]]) as u32);
            }
        }
        5125 => {
            let stride = bv.get("byteStride").and_then(Json::as_usize).unwrap_or(4);
            for i in 0..count {
                let off = base_off + i * stride;
                if off + 4 > bin.len() {
                    return Err("u32 index reads past BIN buffer".into());
                }
                out.push(read_u32(bin, off));
            }
        }
        _ => return Err(format!("unsupported index componentType {comp_type}")),
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Minimal RFC-8259 JSON parser (scoped to glTF JSON chunks)
// ---------------------------------------------------------------------------

#[derive(Debug)]
#[allow(dead_code)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn parse(input: &str) -> Result<Self, String> {
        let mut p = JsonParser { bytes: input.as_bytes(), pos: 0 };
        let val = p.parse_value()?;
        Ok(val)
    }

    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_arr(&self) -> Option<&Vec<Json>> {
        match self {
            Json::Arr(v) => Some(v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }

    fn as_usize(&self) -> Option<usize> {
        let n = self.as_f64()?;
        if n >= 0.0 && n.fract() == 0.0 {
            Some(n as usize)
        } else {
            None
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b' ' | b'\t' | b'\r' | b'\n' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<Json, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(Json::Str),
            Some(b't') => self.expect_literal(b"true").map(|()| Json::Bool(true)),
            Some(b'f') => self.expect_literal(b"false").map(|()| Json::Bool(false)),
            Some(b'n') => self.expect_literal(b"null").map(|()| Json::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number().map(Json::Num),
            other => Err(format!("unexpected byte {other:?} at JSON offset {}", self.pos)),
        }
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(format!("expected literal at JSON offset {}", self.pos))
        }
    }

    fn parse_object(&mut self) -> Result<Json, String> {
        self.pos += 1; // '{'
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Obj(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!("expected ':' at JSON offset {}", self.pos));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            entries.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Obj(entries));
                }
                _ => return Err(format!("expected ',' or '}}' at JSON offset {}", self.pos)),
            }
        }
    }

    fn parse_array(&mut self) -> Result<Json, String> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(format!("expected ',' or ']' at JSON offset {}", self.pos)),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return Err(format!("expected '\"' at JSON offset {}", self.pos));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    if self.pos >= self.bytes.len() {
                        return Err("unterminated escape in JSON string".into());
                    }
                    let esc = self.bytes[self.pos];
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            if self.pos + 4 > self.bytes.len() {
                                return Err("truncated \\u escape".into());
                            }
                            let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
                                .map_err(|_| "invalid \\u escape")?;
                            let code = u32::from_str_radix(hex, 16)
                                .map_err(|_| "invalid \\u hex")?;
                            if let Some(ch) = char::from_u32(code) {
                                out.push(ch);
                            }
                            self.pos += 4;
                        }
                        _ => return Err(format!("unknown escape \\{}", esc as char)),
                    }
                }
                _ => {
                    // Copy raw UTF-8 slice up to next quote or backslash.
                    let start = self.pos - 1;
                    while self.pos < self.bytes.len()
                        && self.bytes[self.pos] != b'"'
                        && self.bytes[self.pos] != b'\\'
                    {
                        self.pos += 1;
                    }
                    let s = std::str::from_utf8(&self.bytes[start..self.pos])
                        .map_err(|_| "invalid UTF-8 in JSON string")?;
                    out.push_str(s);
                }
            }
        }
        Err("unterminated JSON string".into())
    }

    fn parse_number(&mut self) -> Result<f64, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid UTF-8 in JSON number")?;
        s.parse::<f64>().map_err(|e| format!("invalid JSON number '{s}': {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heavy_tank_glb_parses_without_diorama_and_aligns_forward_on_ground() {
        let bytes = std::fs::read(HEAVY_TANK_PATH)
            .expect("assets/Heavy Tank_blocky.glb should exist in workspace");
        let set = parse_heavy_tank_glb(&bytes).expect("Heavy Tank_blocky.glb should parse cleanly");

        assert!(!set.primary_armor.is_empty(), "primary armor batch should be populated");
        assert!(!set.fixed_details.is_empty(), "fixed detail batch should be populated");
        assert!(!set.emissive.is_empty(), "emissive batch should be populated");

        let total_tris: usize = set
            .primary_armor
            .iter()
            .chain(&set.secondary_armor)
            .chain(&set.fixed_details)
            .chain(&set.emissive)
            .map(|b| {
                assert_eq!(b.vertices.len(), b.normals.len());
                assert_eq!(b.vertices.len(), b.colors.len());
                assert_eq!(b.indices.len() % 3, 0);
                assert!(b.vertices.len() <= u16::MAX as usize);
                b.indices.len() / 3
            })
            .sum();
        assert_eq!(total_tris, 13_232, "all HeavyTank_Root triangles should be preserved");

        // Tracks rest flush on Y = 0 and diorama base is excluded
        assert!(set.bounds_min[1].abs() < 1e-4, "bottom should sit on y=0, got {}", set.bounds_min[1]);
        let width = set.bounds_max[0] - set.bounds_min[0];
        assert!(
            (width - 3.50 * HEAVY_TANK_SCALE).abs() < 0.05,
            "width ({width}) should match scaled blocky tank hull without diorama"
        );

        // Straightened turret aligns the gun muzzle on X ≈ 0 pointing forward along +Z
        let muzzle = set.muzzle_pos.expect("cannon muzzle tip should be detected");
        assert!(muzzle[0].abs() < 0.02, "muzzle X should be centered, got {}", muzzle[0]);
        assert!(muzzle[1] > 0.5 && muzzle[1] < 0.75, "muzzle Y unexpected: {}", muzzle[1]);
        assert!(muzzle[2] > 1.2 && muzzle[2] < 1.45, "muzzle Z should point forward (+Z): {}", muzzle[2]);
    }

    #[test]
    fn light_tank_glb_parses_without_diorama_and_aligns_forward_on_ground() {
        let bytes = std::fs::read(LIGHT_TANK_PATH)
            .expect("assets/Light Tank_blocky.glb should exist in workspace");
        let set = parse_light_tank_glb(&bytes).expect("Light Tank_blocky.glb should parse cleanly");

        assert!(!set.primary_armor.is_empty(), "primary armor batch should be populated");
        assert!(!set.fixed_details.is_empty(), "fixed detail batch should be populated");
        assert!(!set.emissive.is_empty(), "emissive batch should be populated");

        let total_tris: usize = set
            .primary_armor
            .iter()
            .chain(&set.secondary_armor)
            .chain(&set.fixed_details)
            .chain(&set.emissive)
            .map(|b| {
                assert_eq!(b.vertices.len(), b.normals.len());
                assert_eq!(b.vertices.len(), b.colors.len());
                assert_eq!(b.indices.len() % 3, 0);
                assert!(b.vertices.len() <= u16::MAX as usize);
                b.indices.len() / 3
            })
            .sum();
        assert_eq!(total_tris, 6_304, "all LightTank_Root triangles should be preserved");

        assert!(set.bounds_min[1].abs() < 1e-4, "bottom should sit on y=0, got {}", set.bounds_min[1]);
        let width = set.bounds_max[0] - set.bounds_min[0];
        assert!(
            (width - 2.38 * LIGHT_TANK_SCALE).abs() < 0.05,
            "width ({width}) should match scaled blocky light tank hull without diorama"
        );

        let muzzle = set.muzzle_pos.expect("LightTank_MainGun muzzle tip should be detected");
        assert!(muzzle[0].abs() < 0.02, "muzzle X should be centered, got {}", muzzle[0]);
        assert!(
            (muzzle[1] - 0.48).abs() < 0.04,
            "muzzle Y ({}) should match LightTank WeaponDef::muzzle_height",
            muzzle[1]
        );
        assert!(
            (muzzle[2] - 0.75).abs() < 0.04,
            "muzzle Z ({}) should match LightTank WeaponDef::muzzle_forward",
            muzzle[2]
        );
    }

    #[test]
    fn rocket_launcher_glb_parses_12_individual_rockets_without_diorama() {
        let bytes = std::fs::read(ROCKET_LAUNCHER_PATH)
            .expect("assets/Rocket Launcher_blocky.glb should exist in workspace");
        let set = parse_rocket_launcher_glb(&bytes)
            .expect("Rocket Launcher_blocky.glb should parse cleanly");

        assert!(!set.base.primary_armor.is_empty(), "truck primary armor should be populated");
        assert!(!set.base.fixed_details.is_empty(), "truck details should be populated");
        assert!(!set.base.emissive.is_empty(), "truck emissive lights should be populated");
        assert_eq!(set.rockets.len(), 12, "all 12 individual rockets should be separated for ammo display");

        let count_tris = |b: &MeshBuckets| -> usize {
            b.all_batches()
                .map(|m| {
                    assert_eq!(m.vertices.len(), m.normals.len());
                    assert_eq!(m.vertices.len(), m.colors.len());
                    assert_eq!(m.indices.len() % 3, 0);
                    assert!(m.vertices.len() <= u16::MAX as usize);
                    m.indices.len() / 3
                })
                .sum()
        };
        for (i, r) in set.rockets.iter().enumerate() {
            assert_eq!(count_tris(r), 268, "rocket {} should have 268 triangles", i + 1);
        }
        let total_tris = count_tris(&set.base)
            + set.rockets.iter().map(&count_tris).sum::<usize>();
        assert_eq!(total_tris, 15_232, "all RocketTruck_Root triangles should be preserved");

        assert!(set.bounds_min[1].abs() < 1e-4, "tires should sit on y=0, got {}", set.bounds_min[1]);
        let width = set.bounds_max[0] - set.bounds_min[0];
        assert!(
            (width - 2.94 * ROCKET_LAUNCHER_SCALE).abs() < 0.05,
            "width ({width}) should match scaled rocket truck without diorama"
        );
    }

    #[test]
    fn artillery_glb_parses_with_articulated_anchor_mechanism_and_aligned_muzzle() {
        let bytes = std::fs::read(ARTILLERY_PATH)
            .expect("assets/Artillery_blocky.glb should exist in workspace");
        let set = parse_artillery_glb(&bytes).expect("Artillery_blocky.glb should parse cleanly");

        assert!(!set.base.primary_armor.is_empty(), "base primary armor should be populated");
        assert!(!set.base.fixed_details.is_empty(), "base details should be populated");
        assert!(!set.base.emissive.is_empty(), "base emissive lights should be populated");

        // All 7 animated anchor/barrel mechanisms should be parsed as articulated parts
        assert_eq!(
            set.parts.len(),
            7,
            "expected 7 articulated parts, got {:?}",
            set.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>()
        );
        for expected in [
            "Anchor_SideJack_L_Pivot",
            "Anchor_SideJack_R_Pivot",
            "Anchor_Spade_L_Pivot",
            "Anchor_Spade_R_Pivot",
            "TravelLock_Pivot",
            "Gun_Elevation_Pivot",
        ] {
            let part = set
                .parts
                .iter()
                .find(|p| p.name == expected)
                .unwrap_or_else(|| panic!("missing articulated part {expected}"));
            assert!(part.rotation_keys.len() >= 2, "{expected} should have rotation keyframes");
            let q0 = sample_quat_track(&part.rotation_keys, 0.0);
            let q1 = sample_quat_track(&part.rotation_keys, 1.0);
            assert!(
                quat_dot(q0, q1).abs() < 0.99,
                "{expected} should rotate visibly between stowed (0.0) and deployed (1.0)"
            );
        }

        // Verify nested telescoping barrel slides outward along +Z inside Gun_Elevation_Pivot
        let elev_idx = set
            .parts
            .iter()
            .position(|p| p.name == "Gun_Elevation_Pivot")
            .expect("Gun_Elevation_Pivot present");
        let slide = set
            .parts
            .iter()
            .find(|p| p.name == "Gun_Slide_Pivot")
            .expect("Gun_Slide_Pivot present");
        assert_eq!(slide.parent, Some(elev_idx), "Gun_Slide_Pivot should be parented to Gun_Elevation_Pivot");
        assert!(slide.translation_keys.len() >= 2, "Gun_Slide_Pivot should have translation keyframes");
        let t0 = sample_vec3_track(&slide.translation_keys, 0.0);
        let t1 = sample_vec3_track(&slide.translation_keys, 1.0);
        assert!(
            t1[2] - t0[2] > 0.25,
            "telescoping barrel should extend along +Z when deploying ({} -> {})",
            t0[2],
            t1[2]
        );

        // Verify all 16,728 Artillery_Root triangles are preserved (Artillery_DioramaBase excluded)
        let count_tris = |b: &MeshBuckets| -> usize {
            b.all_batches()
                .map(|m| {
                    assert_eq!(m.vertices.len(), m.normals.len());
                    assert_eq!(m.vertices.len(), m.colors.len());
                    assert_eq!(m.indices.len() % 3, 0);
                    assert!(m.vertices.len() <= u16::MAX as usize);
                    m.indices.len() / 3
                })
                .sum()
        };
        let total_tris = count_tris(&set.base)
            + set.parts.iter().map(|p| count_tris(&p.meshes)).sum::<usize>();
        assert_eq!(total_tris, 16_728, "all Artillery_Root triangles should be preserved");

        // At progress = 1.0 (anchored), side jacks and rear spades plant cleanly onto Y ≈ 0
        let mats_stowed = eval_articulated_data_matrices(&set.parts, 0.0);
        let mats_deployed = eval_articulated_data_matrices(&set.parts, 1.0);
        for anchor_name in [
            "Anchor_SideJack_L_Pivot",
            "Anchor_SideJack_R_Pivot",
            "Anchor_Spade_L_Pivot",
            "Anchor_Spade_R_Pivot",
        ] {
            let pi = set.parts.iter().position(|p| p.name == anchor_name).unwrap();
            let part = &set.parts[pi];
            let min_y_at = |m: Mat4| {
                part.meshes
                    .all_batches()
                    .flat_map(|b| b.vertices.iter())
                    .map(|&v| mat4_transform_point(m, v)[1])
                    .fold(f32::INFINITY, f32::min)
            };
            let y_stowed = min_y_at(mats_stowed[pi]);
            let y_deployed = min_y_at(mats_deployed[pi]);
            assert!(
                y_stowed > 0.09,
                "{anchor_name} should be lifted off ground when stowed (y={y_stowed})"
            );
            assert!(
                y_deployed.abs() < 0.03,
                "{anchor_name} should plant flush on ground when anchored (y={y_deployed})"
            );
        }

        // Deployed telescoping barrel muzzle points forward along +Z, elevated high for indirect fire
        let muzzle = set
            .deployed_muzzle_pos
            .expect("deployed Artillery_TelescopingBarrel muzzle should be detected");
        assert!(muzzle[0].abs() < 0.02, "muzzle X should be centered, got {}", muzzle[0]);
        assert!(
            (muzzle[1] - 0.87).abs() < 0.05,
            "deployed muzzle Y ({}) should match Artillery WeaponDef::muzzle_height",
            muzzle[1]
        );
        assert!(
            (muzzle[2] - 1.11).abs() < 0.05,
            "deployed muzzle Z ({}) should match Artillery WeaponDef::muzzle_forward",
            muzzle[2]
        );
    }

    #[test]
    fn mat4_to_raylib_matrix_matches_raylib_transforms() {
        let angle = -0.55_f32;
        let pivot = [0.25_f32, 0.51, -0.14];
        let q = [(angle * 0.5).sin(), 0.0, 0.0, (angle * 0.5).cos()];
        let ours: Matrix = mat4_to_raylib_matrix(pivot_local_matrix(pivot, q)).into();

        // Raylib `Matrix * Matrix` multiplies `left * right` applying `left` first, then `right`.
        let expected = Matrix::rotate_x(angle) * Matrix::translate(pivot[0], pivot[1], pivot[2]);
        let pt = Vector3::new(0.1, 0.2, 0.9);
        let got = pt.transform_with(ours);
        let exp = pt.transform_with(expected);
        assert!(
            (got.x - exp.x).abs() < 1e-5
                && (got.y - exp.y).abs() < 1e-5
                && (got.z - exp.z).abs() < 1e-5,
            "got {got:?}, expected {exp:?}"
        );
    }

    #[test]
    fn soldier_glb_parses_run_idle_and_shoot_with_muzzle_flash() {
        let bytes = std::fs::read(SOLDIER_PATH)
            .expect("assets/Soldier_blocky.glb should exist in workspace");
        let set = parse_soldier_glb(&bytes).expect("Soldier_blocky.glb should parse cleanly");

        assert_eq!(
            set.parts.len(),
            8,
            "expected 8 articulated Soldier parts, got {:?}",
            set.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>()
        );

        let count_tris = |b: &MeshBuckets| -> usize {
            b.all_batches()
                .map(|m| {
                    assert_eq!(m.vertices.len(), m.normals.len());
                    assert_eq!(m.vertices.len(), m.colors.len());
                    assert_eq!(m.indices.len() % 3, 0);
                    assert!(m.vertices.len() <= u16::MAX as usize);
                    m.indices.len() / 3
                })
                .sum()
        };
        let total_tris = count_tris(&set.base)
            + set.parts.iter().map(|p| count_tris(&p.meshes)).sum::<usize>();
        assert_eq!(total_tris, 2_440, "all Soldier_Root triangles should be preserved");

        // Muzzle_Flash_Pivot must be nested under Weapon_Pivot and contain non-empty emissive flash mesh
        let weapon_idx = set.parts.iter().position(|p| p.name == "Weapon_Pivot").unwrap();
        let flash_idx = set.parts.iter().position(|p| p.name == "Muzzle_Flash_Pivot").unwrap();
        assert_eq!(set.parts[flash_idx].parent, Some(weapon_idx));
        assert!(
            !set.parts[flash_idx].meshes.emissive.is_empty(),
            "Muzzle_Flash should be classified as emissive"
        );
        // Ensure zero static scale on Muzzle_Flash mesh node did NOT collapse its vertices to zero
        let flash_extent = set.parts[flash_idx]
            .meshes
            .all_batches()
            .flat_map(|b| b.vertices.iter())
            .map(|v| v[0].abs().max(v[1].abs()).max(v[2].abs()))
            .fold(0.0_f32, f32::max);
        assert!(flash_extent > 0.05, "Muzzle_Flash geometry must remain non-degenerate ({flash_extent})");

        // Idle & Run have zero muzzle flash; Shoot peaks at progress=0.0 and decays to 0 at progress=1.0
        let idle_mats = eval_soldier_data_matrices(&set.parts, SoldierAnimState::Idle);
        let run_mats = eval_soldier_data_matrices(&set.parts, SoldierAnimState::Running { phase: 0.25 });
        let shoot_bang = eval_soldier_data_matrices(&set.parts, SoldierAnimState::Shooting { progress: 0.0 });
        let shoot_end = eval_soldier_data_matrices(&set.parts, SoldierAnimState::Shooting { progress: 1.0 });

        assert!(idle_mats[flash_idx].1[0] < 1e-3, "muzzle flash should be hidden when idle");
        assert!(run_mats[flash_idx].1[0] < 1e-3, "muzzle flash should be hidden while running");
        assert!(
            shoot_bang[flash_idx].1[0] > 1.0,
            "muzzle flash should pop at shot start (got {})",
            shoot_bang[flash_idx].1[0]
        );
        assert!(
            shoot_end[flash_idx].1[0] < 1e-3,
            "muzzle flash should fade to zero by end of burst (got {})",
            shoot_end[flash_idx].1[0]
        );

        // Aimed muzzle origin sits right around Soldier WeaponDef's muzzle_height/muzzle_forward
        let weapon_def = UnitKind::Soldier.def().weapon.expect("soldier weapon");
        let muzzle_m = idle_mats[flash_idx].0;
        let muzzle = [muzzle_m[0][3], muzzle_m[1][3], muzzle_m[2][3]];
        assert!(
            (muzzle[1] - weapon_def.muzzle_height).abs() < 0.05,
            "aimed muzzle Y ({}) should match Soldier WeaponDef::muzzle_height ({})",
            muzzle[1],
            weapon_def.muzzle_height
        );
        assert!(
            (muzzle[2] - weapon_def.muzzle_forward).abs() < 0.05,
            "aimed muzzle Z ({}) should match Soldier WeaponDef::muzzle_forward ({})",
            muzzle[2],
            weapon_def.muzzle_forward
        );

        // Run cycle loops seamlessly back to start pose
        let leg_l = set.parts.iter().find(|p| p.name == "Leg_L_Pivot").unwrap();
        let q_start = sample_quat_track(&leg_l.run.rotation_keys, 0.0);
        let q_mid = sample_quat_track(&leg_l.run.rotation_keys, 0.5);
        let q_end = sample_quat_track(&leg_l.run.rotation_keys, 1.0);
        assert!(quat_dot(q_start, q_end).abs() > 0.999, "run loop should be seamless");
        assert!(quat_dot(q_start, q_mid).abs() < 0.9, "legs should swing visibly during run cycle");
    }

    #[test]
    fn scout_glb_parses_jeep_axles_turret_gunner_and_muzzle_flash() {
        let bytes = std::fs::read(SCOUT_PATH)
            .expect("assets/Scout_blocky.glb should exist in workspace");
        let set = parse_scout_glb(&bytes).expect("Scout_blocky.glb should parse cleanly");

        let count_tris = |b: &MeshBuckets| -> usize {
            b.all_batches()
                .map(|m| {
                    assert_eq!(m.vertices.len(), m.normals.len());
                    assert_eq!(m.vertices.len(), m.colors.len());
                    assert_eq!(m.indices.len() % 3, 0);
                    assert!(m.vertices.len() <= u16::MAX as usize);
                    m.indices.len() / 3
                })
                .sum()
        };

        assert_eq!(count_tris(&set.body), 3_812, "Scout_JeepBody tris should match");
        assert_eq!(count_tris(&set.front_axle), 572, "Scout_Axle_Front tris should match");
        assert_eq!(count_tris(&set.rear_axle), 572, "Scout_Axle_Rear tris should match");
        assert_eq!(count_tris(&set.turret), 472, "Scout_RoofMG_Turret tris should match");
        assert_eq!(count_tris(&set.gunner), 1_192, "Mounted_Gunner tris should match");
        assert_eq!(count_tris(&set.muzzle_flash), 116, "MG_Muzzle_Flash tris should match");
        assert!(
            !set.muzzle_flash.emissive.is_empty(),
            "MG_Muzzle_Flash should be classified as emissive"
        );
        assert!(
            !set.body.emissive.is_empty(),
            "Scout headlights/windshield/taillights should be classified as emissive"
        );

        // Tires must sit flush on Y = 0 while chassis preserves ground clearance above axles
        let tire_min_y = set
            .front_axle
            .all_batches()
            .flat_map(|b| b.vertices.iter())
            .map(|v| set.front_axle_pivot[1] + v[1])
            .fold(f32::INFINITY, f32::min);
        assert!(
            tire_min_y.abs() < 1e-4,
            "Scout tires should rest flush at Y = 0 (got {tire_min_y})"
        );
        let body_min_y = set
            .body
            .all_batches()
            .flat_map(|b| b.vertices.iter())
            .map(|v| v[1])
            .fold(f32::INFINITY, f32::min);
        assert!(
            body_min_y > 0.05,
            "Scout chassis should retain ground clearance above axles (got {body_min_y})"
        );

        // Ensure exported 0.001 static pivot scale did NOT collapse gunner or muzzle flash geometry
        let max_extent = |b: &MeshBuckets| -> f32 {
            b.all_batches()
                .flat_map(|m| m.vertices.iter())
                .map(|v| v[0].abs().max(v[1].abs()).max(v[2].abs()))
                .fold(0.0_f32, f32::max)
        };
        assert!(max_extent(&set.gunner) > 0.15, "Mounted_Gunner geometry must remain full-size");
        assert!(max_extent(&set.muzzle_flash) > 0.04, "MG_Muzzle_Flash geometry must remain non-degenerate");

        let eval = |anim: ScoutAnimState| {
            eval_scout_transforms(
                set.front_axle_pivot,
                set.rear_axle_pivot,
                set.turret_pivot,
                &set.turret_recoil_keys,
                set.gunner_base_translation,
                &set.gunner_mount_translation_keys,
                &set.gunner_mount_scale_keys,
                set.muzzle_flash_pivot,
                &set.muzzle_flash_scale_keys,
                anim,
            )
        };

        // Empty driving state hides both gunner and muzzle flash
        let empty = eval(ScoutAnimState::EMPTY);
        assert!(empty.gunner.is_none(), "gunner should be hidden when unmounted");
        assert!(empty.muzzle_flash.is_none(), "muzzle flash should be hidden when idle");

        // Mounted firing state pops gunner up, recoils turret back, and shows glowing muzzle flash
        let firing = eval(ScoutAnimState {
            wheel_angle: 0.0,
            turret_yaw: 0.0,
            mount_progress: 1.0,
            shoot_progress: Some(0.0),
        });
        assert!(firing.gunner.is_some(), "gunner should be visible when mounted");
        let flash_m = firing.muzzle_flash.expect("muzzle flash should appear at shot start");
        assert!(
            firing.turret[2][3] < empty.turret[2][3] - 0.003,
            "turret should recoil backward on shot ({} vs {})",
            firing.turret[2][3],
            empty.turret[2][3]
        );

        // End of shot burst hides muzzle flash cleanly
        let burst_end = eval(ScoutAnimState {
            wheel_angle: 0.0,
            turret_yaw: 0.0,
            mount_progress: 1.0,
            shoot_progress: Some(1.0),
        });
        assert!(burst_end.muzzle_flash.is_none(), "muzzle flash should fade by end of burst");

        // Roof MG muzzle origin matches Scout WeaponDef muzzle_height / muzzle_forward
        let weapon_def = UnitKind::Scout.def().weapon.expect("scout weapon");
        assert!(
            (flash_m[1][3] - weapon_def.muzzle_height).abs() < 0.05,
            "Scout MG muzzle Y ({}) should match WeaponDef::muzzle_height ({})",
            flash_m[1][3],
            weapon_def.muzzle_height
        );
        assert!(
            (flash_m[2][3] - weapon_def.muzzle_forward).abs() < 0.05,
            "Scout MG muzzle Z ({}) should match WeaponDef::muzzle_forward ({})",
            flash_m[2][3],
            weapon_def.muzzle_forward
        );
    }

    #[test]
    fn transporter_glb_parses_with_4_axles_ground_alignment_and_palette() {
        let bytes = std::fs::read(TRANSPORTER_PATH)
            .unwrap_or_else(|e| panic!("failed to read {TRANSPORTER_PATH}: {e}"));
        let set = parse_transporter_glb(&bytes).expect("Transporter GLB should parse cleanly");

        assert_eq!(set.axles.len(), 4, "8x8 Transporter should expose 4 spinning axles");
        assert!(
            !set.body.primary_armor.is_empty(),
            "Transporter body should have PrimaryArmor batches for team tinting"
        );
        assert!(
            !set.body.fixed_details.is_empty(),
            "Transporter body should have FixedDetails batches"
        );
        assert!(
            !set.body.emissive.is_empty(),
            "Transporter body should have Emissive batches (headlights, visors, taillights, beacon)"
        );
        for axle in &set.axles {
            assert!(
                !axle.meshes.fixed_details.is_empty(),
                "axle {} should contain tire/rim geometry",
                axle.name
            );
            assert!(axle.pivot[1] > 0.05 && axle.pivot[1] < 0.25);
        }
        assert!(
            set.bounds_min[1].abs() < 1e-4,
            "Transporter tires should rest flush on Y=0, got min_y={}",
            set.bounds_min[1]
        );
        let width = set.bounds_max[0] - set.bounds_min[0];
        let height = set.bounds_max[1] - set.bounds_min[1];
        let length = set.bounds_max[2] - set.bounds_min[2];
        assert!(width > 0.65 && width < 1.05, "unexpected Transporter width {width}");
        assert!(height > 0.55 && height < 1.05, "unexpected Transporter height {height}");
        assert!(length > 1.10 && length < 1.65, "unexpected Transporter length {length}");
        assert!(set.wheel_radius > 0.08 && set.wheel_radius < 0.18);
    }
}
