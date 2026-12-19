use std::cmp::Reverse;
use std::collections::VecDeque;

use super::components::{Path, Position};
use super::defs::MAX_UNIT_RADIUS;
use super::ecs::Entity;
use super::map::Map;
use super::World;

pub const FORMATION_SPACING: f32 = 1.5;
pub const DEFAULT_HEADING: (f32, f32) = (1.0, 0.0); // east, toward enemy side
const MAX_LINE_COLS: usize = 10;
const WEDGE_STEP: f32 = FORMATION_SPACING * 0.85;
pub const SLOT_ARRIVE_EPS: f32 = 0.02;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum FormationKind {
    Line,
    Wedge,
    Column,
}

impl FormationKind {
    pub fn name(self) -> &'static str {
        match self {
            FormationKind::Line => "Line",
            FormationKind::Wedge => "Wedge",
            FormationKind::Column => "Column",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct FormationId(pub u64);

#[derive(Clone)]
pub struct MemberState {
    pub entity: Entity,
    pub detour: Option<Path>,
    pub settled: bool,
}

pub struct FormationGroup {
    pub kind: FormationKind,
    pub members: Vec<MemberState>,
    pub anchor: Position,
    pub prev_anchor: Position,
    pub heading: (f32, f32),
    pub target: Option<Position>,
    pub queue: VecDeque<Position>,
    pub path: Option<Path>,
}

impl FormationGroup {
    /// Returns the desired world position for member at `slot_idx`, clamped and snapped to passable terrain.
    pub fn slot_world_pos(&self, map: &Map, slot_idx: usize, radius: f32) -> Position {
        let offsets = slot_offsets(self.kind, self.members.len());
        let offset = offsets.get(slot_idx).copied().unwrap_or((0.0, 0.0));
        offset_to_world(map, self.anchor, self.heading, offset, radius)
    }

    pub fn member_index(&self, e: Entity) -> Option<usize> {
        self.members.iter().position(|m| m.entity == e)
    }

    pub fn clear_member_detours(&mut self) {
        for m in &mut self.members {
            m.detour = None;
            m.settled = false;
        }
    }
}

/// Local `(right, forward)` offsets in world units for `count` units in `kind`, centered at `(0, 0)`.
/// `+forward` points along the formation heading; `+right` points 90° clockwise in the XZ plane.
pub fn slot_offsets(kind: FormationKind, count: usize) -> Vec<(f32, f32)> {
    if count == 0 {
        return Vec::new();
    }
    if count == 1 {
        return vec![(0.0, 0.0)];
    }

    let mut offsets = match kind {
        FormationKind::Line => {
            let cols = count.min(MAX_LINE_COLS);
            let rows = (count + cols - 1) / cols;
            let mut out = Vec::with_capacity(count);
            for r in 0..rows {
                let in_row = if r + 1 < rows { cols } else { count - r * cols };
                let forward = ((rows as f32 - 1.0) * 0.5 - r as f32) * FORMATION_SPACING;
                let mut xs: Vec<f32> = (0..in_row)
                    .map(|c| (c as f32 - (in_row as f32 - 1.0) * 0.5) * FORMATION_SPACING)
                    .collect();
                // Center-outward so strongest units claim the center of the line
                xs.sort_by(|a, b| {
                    a.abs()
                        .total_cmp(&b.abs())
                        .then_with(|| a.total_cmp(b))
                });
                for right in xs {
                    out.push((right, forward));
                }
            }
            out
        }
        FormationKind::Wedge => {
            let mut out = Vec::with_capacity(count);
            out.push((0.0, 0.0));
            for i in 1..count {
                let rank = ((i + 1) / 2) as f32;
                let side = if i % 2 == 1 { -1.0 } else { 1.0 };
                out.push((side * rank * WEDGE_STEP, -rank * WEDGE_STEP));
            }
            out
        }
        FormationKind::Column => {
            let cols = if count <= 6 { 1 } else { 2 };
            let rows = (count + cols - 1) / cols;
            let mut out = Vec::with_capacity(count);
            for r in 0..rows {
                let in_row = if r + 1 < rows { cols } else { count - r * cols };
                let forward = ((rows as f32 - 1.0) * 0.5 - r as f32) * FORMATION_SPACING;
                for c in 0..in_row {
                    let right = (c as f32 - (in_row as f32 - 1.0) * 0.5) * FORMATION_SPACING;
                    out.push((right, forward));
                }
            }
            out
        }
    };

    // Center offsets around (0, 0) so rotation pivots around the centroid
    let (mut sr, mut sf) = (0.0f32, 0.0f32);
    for &(r, f) in &offsets {
        sr += r;
        sf += f;
    }
    let inv = 1.0 / offsets.len() as f32;
    let cr = sr * inv;
    let cf = sf * inv;
    for (r, f) in &mut offsets {
        *r -= cr;
        *f -= cf;
    }
    offsets
}

/// Converts a local `(right, forward)` offset into a clamped, passable world position.
pub fn offset_to_world(
    map: &Map,
    anchor: Position,
    heading: (f32, f32),
    offset: (f32, f32),
    radius: f32,
) -> Position {
    let (hx, hz) = heading;
    let (rx, rz) = (-hz, hx);
    let raw = Position {
        x: anchor.x + rx * offset.0 + hx * offset.1,
        z: anchor.z + rz * offset.0 + hz * offset.1,
    };
    let clamped = map.clamp(raw, radius);
    map.nearest_passable(clamped).unwrap_or(anchor)
}

/// Unsnapped world position for a local offset (used for spatial slot matching).
fn raw_offset_world(anchor: Position, heading: (f32, f32), offset: (f32, f32)) -> Position {
    let (hx, hz) = heading;
    let (rx, rz) = (-hz, hx);
    Position {
        x: anchor.x + rx * offset.0 + hx * offset.1,
        z: anchor.z + rz * offset.0 + hz * offset.1,
    }
}

/// Normalizes `(dx, dz)` or returns `fallback` when near zero.
pub fn normalize_heading(dx: f32, dz: f32, fallback: (f32, f32)) -> (f32, f32) {
    let len = (dx * dx + dz * dz).sqrt();
    if len > 1e-4 {
        (dx / len, dz / len)
    } else {
        fallback
    }
}

/// Centroid of `entities`' positions, clamped and snapped to passable terrain.
pub fn compute_centroid(world: &World, entities: &[Entity]) -> Position {
    let (mut sx, mut sz, mut n) = (0.0f32, 0.0f32, 0usize);
    for &e in entities {
        if let Some(p) = world.positions.get(e) {
            sx += p.x;
            sz += p.z;
            n += 1;
        }
    }
    if n == 0 {
        return Position { x: 0.0, z: 0.0 };
    }
    let raw = Position { x: sx / n as f32, z: sz / n as f32 };
    let clamped = world.map.clamp(raw, MAX_UNIT_RADIUS);
    world.map.nearest_passable(clamped).unwrap_or(clamped)
}

/// Deterministically orders `entities` into slots of `kind`:
/// stronger units claim front/center slots, and units of equal strength are greedily
/// matched to their nearest slot to minimize crisscrossing.
pub fn order_members_for_formation(
    world: &World,
    entities: &[Entity],
    kind: FormationKind,
    anchor: Position,
    heading: (f32, f32),
) -> Vec<Entity> {
    let offsets = slot_offsets(kind, entities.len());
    let mut ranked: Vec<(i32, Entity)> = entities
        .iter()
        .copied()
        .map(|e| {
            let strength = world.kinds.get(e).map_or(0, |k| k.def().strength());
            (strength, e)
        })
        .collect();
    ranked.sort_by_key(|&(s, e)| (Reverse(s), e.index, e.generation));

    let mut ordered = Vec::with_capacity(entities.len());
    let mut i = 0;
    while i < ranked.len() {
        let tier_strength = ranked[i].0;
        let start = i;
        while i < ranked.len() && ranked[i].0 == tier_strength {
            i += 1;
        }
        let mut pool: Vec<Entity> = ranked[start..i].iter().map(|&(_, e)| e).collect();
        for slot_idx in start..i {
            let slot_pos = raw_offset_world(anchor, heading, offsets[slot_idx]);
            let best_pos = pool
                .iter()
                .enumerate()
                .min_by(|&(_, &a), &(_, &b)| {
                    let da = world.positions.get(a).map_or(f32::MAX, |p| {
                        let dx = p.x - slot_pos.x;
                        let dz = p.z - slot_pos.z;
                        dx * dx + dz * dz
                    });
                    let db = world.positions.get(b).map_or(f32::MAX, |p| {
                        let dx = p.x - slot_pos.x;
                        let dz = p.z - slot_pos.z;
                        dx * dx + dz * dz
                    });
                    da.total_cmp(&db)
                        .then_with(|| (a.index, a.generation).cmp(&(b.index, b.generation)))
                })
                .map(|(idx, _)| idx)
                .unwrap_or(0);
            ordered.push(pool.swap_remove(best_pos));
        }
    }
    ordered
}

/// Returns `Some(kind)` iff `entities.len() > 1` and every entity belongs to a formation
/// of the exact same `FormationKind` (even if they are a subset of a larger formation).
pub fn selection_formation(entities: &[Entity], world: &World) -> Option<FormationKind> {
    if entities.len() <= 1 {
        return None;
    }
    let first = world.unit_formation_kind(entities[0])?;
    if entities[1..].iter().all(|&e| world.unit_formation_kind(e) == Some(first)) {
        Some(first)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_formations_are_centered_and_well_spaced() {
        for kind in [FormationKind::Line, FormationKind::Wedge, FormationKind::Column] {
            for n in 2..=12 {
                let offsets = slot_offsets(kind, n);
                assert_eq!(offsets.len(), n);

                // Centroid near (0, 0)
                let (sr, sf) = offsets
                    .iter()
                    .fold((0.0f32, 0.0f32), |(ar, af), &(r, f)| (ar + r, af + f));
                assert!(sr.abs() < 1e-4 && sf.abs() < 1e-4, "{kind:?} n={n} not centered");

                // Pairwise spacing >= FORMATION_SPACING (well above 2 * MAX_UNIT_RADIUS)
                for i in 0..n {
                    for j in (i + 1)..n {
                        let dr = offsets[i].0 - offsets[j].0;
                        let df = offsets[i].1 - offsets[j].1;
                        let d = (dr * dr + df * df).sqrt();
                        assert!(
                            d >= FORMATION_SPACING - 1e-4,
                            "{kind:?} n={n} slots {i} & {j} too close: {d}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn formations_have_distinct_shapes_even_for_two_units() {
        let line = slot_offsets(FormationKind::Line, 2);
        let wedge = slot_offsets(FormationKind::Wedge, 2);
        let col = slot_offsets(FormationKind::Column, 2);

        // Line is purely lateral (forward == 0), Column is purely longitudinal (right == 0),
        // Wedge has both lateral and longitudinal components.
        assert!(line.iter().all(|&(_, f)| f.abs() < 1e-4));
        assert!(col.iter().all(|&(r, _)| r.abs() < 1e-4));
        assert!(wedge.iter().all(|&(r, f)| r.abs() > 0.1 && f.abs() > 0.1));
    }
}
