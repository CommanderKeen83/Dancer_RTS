use sola_raylib::ffi;
use sola_raylib::prelude::*;

const HEAVY_TANK_PATH: &str = "assets/Heavy Tank_blocky.glb";

/// Uniform scale applied to `assets/Heavy Tank_blocky.glb` so its hull width (~1.05 world units)
/// matches `UnitKind::HeavyTank`'s `0.5` collision radius and stands imposingly above MediumTank.
pub const HEAVY_TANK_SCALE: f32 = 0.30;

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

/// Parsed and scaled CPU geometry for the Heavy Tank, split into four material roles
/// so team/selection tinting applies cleanly to armor while mechanical details and emissive
/// lights retain their own material palette.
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum MaterialBucket {
    PrimaryArmor,
    SecondaryArmor,
    FixedDetails,
    Emissive,
}

fn classify_material(name: &str, base_color: Option<[f32; 4]>, emissive: Option<[f32; 3]>) -> (MaterialBucket, [u8; 4]) {
    match name {
        // 4-tone pixel-art armor ramp preserves baked voxel contrast under team/selection tint
        "Pix_olive_hi" => (MaterialBucket::PrimaryArmor, [255, 255, 255, 255]),
        "Pix_olive_mid" => (MaterialBucket::PrimaryArmor, [216, 216, 216, 255]),
        "Pix_olive_dark" => (MaterialBucket::PrimaryArmor, [164, 164, 164, 255]),
        "Pix_olive_deep" => (MaterialBucket::PrimaryArmor, [116, 116, 116, 255]),
        "Pix_lamp_glow" => (MaterialBucket::Emissive, [255, 206, 82, 255]),
        "Pix_visor_cyan" => (MaterialBucket::Emissive, [64, 226, 242, 255]),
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
                            (em[0] * scale * 255.0).round().clamp(0.0, 255.0) as u8,
                            (em[1] * scale * 255.0).round().clamp(0.0, 255.0) as u8,
                            (em[2] * scale * 255.0).round().clamp(0.0, 255.0) as u8,
                            255,
                        ],
                    );
                }
            }
            if let Some(bc) = base_color {
                return (
                    MaterialBucket::FixedDetails,
                    [
                        (bc[0] * 255.0).round().clamp(0.0, 255.0) as u8,
                        (bc[1] * 255.0).round().clamp(0.0, 255.0) as u8,
                        (bc[2] * 255.0).round().clamp(0.0, 255.0) as u8,
                        (bc[3] * 255.0).round().clamp(0.0, 255.0) as u8,
                    ],
                );
            }
            let color = match name {
                "Pix_steel_hi" => [150, 158, 170, 255],
                "Pix_steel_mid" => [102, 108, 118, 255],
                "Pix_steel_dark" => [62, 66, 74, 255],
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

/// Parses `Heavy Tank.glb` into scaled, ground-aligned, turret-straightened mesh batches.
/// Automatically skips any `Diorama_*` staging nodes present in the exported Blender scene.
pub fn parse_heavy_tank_glb(bytes: &[u8]) -> Result<HeavyTankMeshSet, String> {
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
    let root = Json::parse(json_str)?;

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

    // Prefer `HeavyTank_Root` if present so diorama staging geometry is excluded cleanly;
    // otherwise walk the active scene's root nodes excluding any `Diorama_*` node.
    let root_indices: Vec<usize> = if let Some(idx) = nodes
        .iter()
        .position(|n| n.get("name").and_then(Json::as_str) == Some("HeavyTank_Root"))
    {
        vec![idx]
    } else {
        let scene_idx = root
            .get("scene")
            .and_then(Json::as_usize)
            .unwrap_or(0);
        let scene_nodes = root
            .get("scenes")
            .and_then(Json::as_arr)
            .and_then(|scenes| scenes.get(scene_idx))
            .and_then(|s| s.get("nodes"))
            .and_then(Json::as_arr)
            .ok_or("GLB missing active scene nodes")?;
        scene_nodes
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
            .collect()
    };

    let mut primary_armor = Vec::new();
    let mut secondary_armor = Vec::new();
    let mut fixed_details = Vec::new();
    let mut emissive = Vec::new();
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
        primary_armor: &mut Vec<MeshBatch>,
        secondary_armor: &mut Vec<MeshBatch>,
        fixed_details: &mut Vec<MeshBatch>,
        emissive: &mut Vec<MeshBatch>,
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
        let local = node_transform(node, zero_rotation);
        let world = mat4_mul(parent, local);
        let normal_mat = normal_matrix_3x3(world);

        if let Some(mesh_idx) = node.get("mesh").and_then(Json::as_usize) {
            let mesh = meshes.get(mesh_idx).ok_or("mesh index out of bounds")?;
            let primitives = mesh
                .get("primitives")
                .and_then(Json::as_arr)
                .ok_or("mesh missing primitives")?;

            for prim in primitives {
                let attrs = prim
                    .get("attributes")
                    .ok_or("primitive missing attributes")?;
                let pos_acc = attrs
                    .get("POSITION")
                    .and_then(Json::as_usize)
                    .ok_or("primitive missing POSITION")?;
                let raw_positions = read_vec3_accessor(accessors, buffer_views, bin, pos_acc)?;
                let positions: Vec<[f32; 3]> = raw_positions
                    .iter()
                    .map(|&p| mat4_transform_point(world, p))
                    .collect();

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

                if name == "Gun_BoreVoid" || name == "Voxel_MainCannon" {
                    cannon_points.extend_from_slice(&positions);
                }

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
                let target: &mut Vec<MeshBatch> = match bucket {
                    MaterialBucket::PrimaryArmor => &mut *primary_armor,
                    MaterialBucket::SecondaryArmor => &mut *secondary_armor,
                    MaterialBucket::FixedDetails => &mut *fixed_details,
                    MaterialBucket::Emissive => &mut *emissive,
                };
                push_primitive(target, &positions, &normals, &indices, color);
            }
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
                        primary_armor,
                        secondary_armor,
                        fixed_details,
                        emissive,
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
            &mut primary_armor,
            &mut secondary_armor,
            &mut fixed_details,
            &mut emissive,
            &mut cannon_points,
        )?;
    }

    // Compute raw vertical minimum so tracks sit flush on Y = 0, then scale uniformly.
    let mut raw_min_y = f32::INFINITY;
    for batch in primary_armor
        .iter()
        .chain(&secondary_armor)
        .chain(&fixed_details)
        .chain(&emissive)
    {
        for v in &batch.vertices {
            raw_min_y = raw_min_y.min(v[1]);
        }
    }
    if !raw_min_y.is_finite() {
        return Err("Heavy Tank GLB produced no vertices".into());
    }

    let mut bounds_min = [f32::INFINITY; 3];
    let mut bounds_max = [f32::NEG_INFINITY; 3];
    for batch in primary_armor
        .iter_mut()
        .chain(&mut secondary_armor)
        .chain(&mut fixed_details)
        .chain(&mut emissive)
    {
        for v in &mut batch.vertices {
            v[0] *= HEAVY_TANK_SCALE;
            v[1] = (v[1] - raw_min_y) * HEAVY_TANK_SCALE;
            v[2] *= HEAVY_TANK_SCALE;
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
            (sum[0] * inv) as f32 * HEAVY_TANK_SCALE,
            ((sum[1] * inv) as f32 - raw_min_y) * HEAVY_TANK_SCALE,
            (sum[2] * inv) as f32 * HEAVY_TANK_SCALE,
        ])
    } else {
        None
    };

    Ok(HeavyTankMeshSet {
        primary_armor,
        secondary_armor,
        fixed_details,
        emissive,
        bounds_min,
        bounds_max,
        muzzle_pos,
    })
}

/// Owns GPU-uploaded 3D asset models and their shared lighting shader.
pub struct UnitModels {
    heavy_primary: Vec<Model>,
    heavy_secondary: Vec<Model>,
    heavy_details: Vec<Model>,
    heavy_emissive: Vec<Model>,
    default_shader: Option<ffi::Shader>,
    // Declared after models so Drop can restore `default_shader` before models unload
    // and then drop `_lit_shader` cleanly once.
    _lit_shader: Option<Shader>,
}

impl UnitModels {
    pub fn new(rl: &mut RaylibHandle, thread: &RaylibThread) -> Self {
        let bytes = std::fs::read(HEAVY_TANK_PATH)
            .unwrap_or_else(|e| panic!("failed to read {HEAVY_TANK_PATH}: {e}"));
        let mesh_set = parse_heavy_tank_glb(&bytes)
            .unwrap_or_else(|e| panic!("failed to parse {HEAVY_TANK_PATH}: {e}"));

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
        let heavy_primary = upload_batches(
            rl,
            thread,
            &mesh_set.primary_armor,
            lit_shader.as_ref(),
            &mut default_shader,
        );
        let heavy_secondary = upload_batches(
            rl,
            thread,
            &mesh_set.secondary_armor,
            lit_shader.as_ref(),
            &mut default_shader,
        );
        let heavy_details = upload_batches(
            rl,
            thread,
            &mesh_set.fixed_details,
            lit_shader.as_ref(),
            &mut default_shader,
        );
        // Emissive headlights and optics use the default unlit shader so they glow cleanly.
        let heavy_emissive = upload_batches(rl, thread, &mesh_set.emissive, None, &mut None);

        Self {
            heavy_primary,
            heavy_secondary,
            heavy_details,
            heavy_emissive,
            default_shader,
            _lit_shader: lit_shader,
        }
    }

    pub fn draw_heavy_tank(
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
        let secondary = Color::new(
            color.r / 2 + color.r / 4,
            color.g / 2 + color.g / 4,
            color.b / 2 + color.b / 4,
            color.a,
        );
        let detail_tint = if selected {
            Color::new(185, 255, 195, 255)
        } else {
            Color::WHITE
        };

        for model in &self.heavy_primary {
            d3.draw_model_ex(model, ground, axis, angle_deg, scale, color);
        }
        for model in &self.heavy_secondary {
            d3.draw_model_ex(model, ground, axis, angle_deg, scale, secondary);
        }
        for model in &self.heavy_details {
            d3.draw_model_ex(model, ground, axis, angle_deg, scale, detail_tint);
        }
        for model in &self.heavy_emissive {
            d3.draw_model_ex(model, ground, axis, angle_deg, scale, Color::WHITE);
        }
    }
}

impl Drop for UnitModels {
    fn drop(&mut self) {
        // Restore default shader before `Model`s drop so Raylib's `UnloadModel` never
        // double-unloads the shared `lit_shader`.
        if let Some(default_shader) = self.default_shader {
            for model in self
                .heavy_primary
                .iter_mut()
                .chain(&mut self.heavy_secondary)
                .chain(&mut self.heavy_details)
            {
                if let Some(mat) = model.materials_mut().first_mut() {
                    mat.as_mut().shader = default_shader;
                }
            }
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
}
