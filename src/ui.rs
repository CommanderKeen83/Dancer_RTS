use sola_raylib::prelude::*;

use crate::config::{LOCAL_PLAYER, TICK_DURATION};
use crate::input::FrameInput;
use crate::render::units::owner_color_by_id;
use crate::selection::DRAG_THRESHOLD;
use crate::sim::{
    components::{AnchorPhase, Weapon},
    defs::{BuildingUpgrade, EntityKind, UnitKind},
    ecs::Entity,
    export_zone::{ExportContractQuote, HelicopterPhase},
    formation::{selection_formation, FormationKind},
    World,
};

pub use crate::sim::defs::BuildingKind;

const PANEL_FRACTION: f32 = 0.18; // share of window height
const REF_HEIGHT: i32 = 360;      // one UI scale step per 360 px of window height
const SLIDE_SPEED: f32 = 5.0;     // full travel per second (0.2 s)
const HIDE_DELAY: f32 = 0.15;     // seconds with nothing selected before it hides
const MIN_STATS_W: i32 = 80;      // minimum stats column width in UI-scale units
pub const MAX_PORTRAIT_TILES: usize = 16;
pub const LONG_PRESS_DURATION: f32 = 0.35;        // seconds of stationary left-hold to open build menu
pub const LONG_PRESS_INDICATOR_DELAY: f32 = 0.12; // seconds before showing the hold-progress ring

/// A distinct `(kind, owner)` bucket derived from the current selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortraitGroup {
    pub kind: EntityKind,
    pub owner: u8,
    pub count: usize,
}

/// Cached snapshot of the stats column so it stays intact while the panel slides out.
#[derive(Clone, Debug, PartialEq)]
pub struct StatsView {
    pub title: String,
    pub accent: Option<u8>,
    pub hovered: bool,
    pub health: Option<(i32, i32)>,
    pub rows: Vec<(&'static str, String)>,
    pub hint: Option<&'static str>,
}

impl StatsView {
    fn empty() -> Self {
        Self {
            title: "Nothing selected".to_string(),
            accent: None,
            hovered: false,
            health: None,
            rows: Vec::new(),
            hint: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UiAction {
    /// Narrow the selection to this group (or remove it, with `remove`).
    SelectGroup { kind: EntityKind, owner: u8, remove: bool },
    Move,
    Attack,
    CancelAttack,
    EnableAutoAttack,
    Patrol,
    Anchor,
    Detach,
    ToggleFormation(FormationKind),
    Build(BuildingKind),
    Upgrade(BuildingUpgrade),
    RallyPoint,
    ProduceUnit(UnitKind),
    Extract,
    Dismount,
}

/// Active map-targeting mode armed from the command card or build menu (local client state).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PendingOrder {
    Move,
    Attack,
    Build(BuildingKind),
    RallyPoint,
}

#[derive(Clone, Copy)]
struct ActionSlot {
    action: UiAction,
    label: &'static str,
    hotkey: &'static str,
    accent: Color,
}

#[derive(Clone, Copy)]
struct BuildSlot {
    kind: BuildingKind,
    label: &'static str,
    hotkey: &'static str,
    accent: Color,
}

const BUILD_SLOTS: [BuildSlot; 7] = [
    BuildSlot {
        kind: BuildingKind::ObservationTower,
        label: "OBS",
        hotkey: "1",
        accent: Color::new(180, 145, 245, 255),
    },
    BuildSlot {
        kind: BuildingKind::Barracks,
        label: "BRK",
        hotkey: "2",
        accent: Color::new(80, 210, 110, 255),
    },
    BuildSlot {
        kind: BuildingKind::Factory,
        label: "FAC",
        hotkey: "3",
        accent: Color::new(235, 160, 55, 255),
    },
    BuildSlot {
        kind: BuildingKind::Turret,
        label: "TUR",
        hotkey: "4",
        accent: Color::new(230, 82, 82, 255),
    },
    BuildSlot {
        kind: BuildingKind::Wall,
        label: "WAL",
        hotkey: "5",
        accent: Color::new(165, 180, 200, 255),
    },
    BuildSlot {
        kind: BuildingKind::Depot,
        label: "DEP",
        hotkey: "6",
        accent: Color::new(235, 195, 75, 255),
    },
    BuildSlot {
        kind: BuildingKind::Radar,
        label: "RAD",
        hotkey: "7",
        accent: Color::new(90, 185, 240, 255),
    },
];

pub const BUILD_MENU_COLS: usize = 3;
pub const BUILD_MENU_ROWS: usize = BUILD_SLOTS.len().div_ceil(BUILD_MENU_COLS);
pub const BUILD_MENU_SLOTS: usize = BUILD_MENU_COLS * BUILD_MENU_ROWS;

/// 4 columns x 2 rows command card:
/// - slots 0..3 (row 0, cols 0..3): Move, Attack, Patrol (or Rally + Production for buildings)
/// - slots 3..6 (row 1, cols 0..3): Anchor/Detach for Artillery, Formations for multi-unit, MG upgrade for tower
/// - slot 6 (row 0, col 3): Dollar ($) Extract action for all non-structure units
/// - slot 7 (row 1, col 3): Dismount action for mounted Scout vehicles
const BASE_ACTION_SLOTS: [Option<ActionSlot>; 8] = [
    Some(ActionSlot {
        action: UiAction::Move,
        label: "MOV",
        hotkey: "M",
        accent: Color::new(80, 210, 110, 255),
    }),
    Some(ActionSlot {
        action: UiAction::Attack,
        label: "ATK",
        hotkey: "A",
        accent: Color::new(230, 82, 82, 255),
    }),
    Some(ActionSlot {
        action: UiAction::Patrol,
        label: "PAT",
        hotkey: "P",
        accent: Color::new(90, 185, 240, 255),
    }),
    None,
    None,
    None,
    None,
    None,
];

const EXTRACT_SLOT: ActionSlot = ActionSlot {
    action: UiAction::Extract,
    label: "EXT",
    hotkey: "G",
    accent: Color::new(248, 204, 68, 255),
};

const DISMOUNT_SLOT: ActionSlot = ActionSlot {
    action: UiAction::Dismount,
    label: "DSM",
    hotkey: "F",
    accent: Color::new(95, 200, 210, 255),
};

const ANCHOR_SLOTS: [ActionSlot; 2] = [
    ActionSlot {
        action: UiAction::Anchor,
        label: "ANC",
        hotkey: "E",
        accent: Color::new(235, 160, 55, 255),
    },
    ActionSlot {
        action: UiAction::Detach,
        label: "DET",
        hotkey: "R",
        accent: Color::new(95, 200, 210, 255),
    },
];

const FORMATION_SLOTS: [ActionSlot; 3] = [
    ActionSlot {
        action: UiAction::ToggleFormation(FormationKind::Line),
        label: "LIN",
        hotkey: "Z",
        accent: Color::new(235, 190, 75, 255),
    },
    ActionSlot {
        action: UiAction::ToggleFormation(FormationKind::Wedge),
        label: "WDG",
        hotkey: "X",
        accent: Color::new(235, 190, 75, 255),
    },
    ActionSlot {
        action: UiAction::ToggleFormation(FormationKind::Column),
        label: "COL",
        hotkey: "C",
        accent: Color::new(235, 190, 75, 255),
    },
];

const UPGRADE_MG_SLOT: ActionSlot = ActionSlot {
    action: UiAction::Upgrade(BuildingUpgrade::MachineGun),
    label: "MG",
    hotkey: "U",
    accent: Color::new(235, 175, 65, 255),
};

const RALLY_SLOT: ActionSlot = ActionSlot {
    action: UiAction::RallyPoint,
    label: "RLY",
    hotkey: "Y",
    accent: Color::new(72, 225, 168, 255),
};

const BARRACKS_PRODUCTION_SLOTS: [ActionSlot; 2] = [
    ActionSlot {
        action: UiAction::ProduceUnit(UnitKind::Soldier),
        label: "SLD",
        hotkey: "1",
        accent: Color::new(98, 218, 128, 255),
    },
    ActionSlot {
        action: UiAction::ProduceUnit(UnitKind::Scout),
        label: "SCT",
        hotkey: "2",
        accent: Color::new(112, 208, 245, 255),
    },
];

const FACTORY_PRODUCTION_SLOTS: [ActionSlot; 4] = [
    ActionSlot {
        action: UiAction::ProduceUnit(UnitKind::LightTank),
        label: "LTK",
        hotkey: "1",
        accent: Color::new(238, 198, 78, 255),
    },
    ActionSlot {
        action: UiAction::ProduceUnit(UnitKind::Transporter),
        label: "TRP",
        hotkey: "2",
        accent: Color::new(112, 214, 152, 255),
    },
    ActionSlot {
        action: UiAction::ProduceUnit(UnitKind::HeavyTank),
        label: "HTK",
        hotkey: "3",
        accent: Color::new(235, 96, 84, 255),
    },
    ActionSlot {
        action: UiAction::ProduceUnit(UnitKind::RocketLauncher),
        label: "RKT",
        hotkey: "4",
        accent: Color::new(200, 138, 242, 255),
    },
];

fn production_slots_for(kind: BuildingKind) -> &'static [ActionSlot] {
    match kind {
        BuildingKind::Barracks => &BARRACKS_PRODUCTION_SLOTS,
        BuildingKind::Factory => &FACTORY_PRODUCTION_SLOTS,
        _ => &[],
    }
}

fn action_slots(
    show_formations: bool,
    show_anchor: bool,
    show_upgrade_mg: bool,
    show_rally: bool,
    producer_kind: Option<BuildingKind>,
    show_extract: bool,
    show_dismount: bool,
    can_move: bool,
    can_attack: bool,
) -> [Option<ActionSlot>; 8] {
    let mut slots = BASE_ACTION_SLOTS;
    if !can_move {
        slots[0] = None;
        slots[2] = None;
    }
    if !can_attack {
        slots[1] = None;
    }
    if show_rally {
        slots[0] = Some(RALLY_SLOT);
    }
    if let Some(pk) = producer_kind {
        for (i, &slot) in production_slots_for(pk).iter().enumerate() {
            if 1 + i < 6 {
                slots[1 + i] = Some(slot);
            }
        }
    } else if show_anchor {
        slots[3] = Some(ANCHOR_SLOTS[0]);
        slots[4] = Some(ANCHOR_SLOTS[1]);
    } else if show_formations {
        slots[3] = Some(FORMATION_SLOTS[0]);
        slots[4] = Some(FORMATION_SLOTS[1]);
        slots[5] = Some(FORMATION_SLOTS[2]);
    } else if show_upgrade_mg {
        slots[3] = Some(UPGRADE_MG_SLOT);
    }
    if show_extract {
        slots[6] = Some(EXTRACT_SLOT);
    }
    if show_dismount {
        slots[7] = Some(DISMOUNT_SLOT);
    }
    slots
}

/// Pure 4x2 command card button rects inside `zone`, shared by hit-testing and drawing.
/// Slots 0..6 preserve the original 3x2 row-major indices; slots 6..8 form the 4th column.
pub fn action_button_rects(zone: Rectangle, scale: i32) -> [Rectangle; 8] {
    let gap = (4 * scale) as f32;
    let btn = ((zone.height - gap) / 2.0).floor().max(1.0);
    std::array::from_fn(|i| {
        let (col, row) = if i < 6 {
            ((i % 3) as f32, (i / 3) as f32)
        } else {
            (3.0, (i - 6) as f32)
        };
        Rectangle::new(
            zone.x + col * (btn + gap),
            zone.y + row * (btn + gap),
            btn,
            btn,
        )
    })
}

/// Pure hit test, so it can be tested without a window.
pub fn tile_hit(tiles: &[Rectangle], p: Vector2) -> Option<usize> {
    tiles.iter().position(|r| contains(*r, p))
}

/// Groups selected entities by `(kind, owner)`, sorted weakest-to-strongest (left to right)
/// with `(kind, owner)` as a deterministic tie-breaker.
pub fn group_selection(entities: &[Entity], world: &World) -> Vec<PortraitGroup> {
    let mut groups: Vec<PortraitGroup> = Vec::new();
    for &entity in entities {
        let Some(kind) = world.entity_kind(entity) else {
            continue;
        };
        let Some(owner) = world.owners.get(entity).map(|o| o.0) else {
            continue;
        };
        if let Some(g) = groups.iter_mut().find(|g| g.kind == kind && g.owner == owner) {
            g.count += 1;
        } else {
            groups.push(PortraitGroup { kind, owner, count: 1 });
        }
    }
    groups.sort_by_key(|g| (g.kind.strength(), g.kind, g.owner));
    groups
}

/// Pure builder for the stats column. Only adds rows for components that exist on the entity.
pub fn build_stats(
    entities: &[Entity],
    world: &World,
    groups: &[PortraitGroup],
    hovered: Option<PortraitGroup>,
) -> StatsView {
    if entities.is_empty() {
        return StatsView::empty();
    }

    // Hovering a portrait tile in a multi-group selection previews that group's stats
    if groups.len() > 1 {
        if let Some(g) = hovered {
            let matching: Vec<Entity> = entities
                .iter()
                .copied()
                .filter(|&e| {
                    world.entity_kind(e) == Some(g.kind)
                        && world.owners.get(e).map(|o| o.0) == Some(g.owner)
                })
                .collect();
            if !matching.is_empty() {
                let title = if matching.len() == 1 {
                    g.kind.name().to_string()
                } else {
                    format!("{} x{}", g.kind.name(), matching.len())
                };
                return StatsView {
                    title,
                    accent: Some(g.owner),
                    hovered: true,
                    health: sum_health(&matching, world),
                    rows: unit_component_rows(matching[0], world),
                    hint: Some("Click: isolate  Shift+click: drop"),
                };
            }
        }
    }

    // Single group (1 entity, or N entities of the exact same kind & owner)
    if groups.len() == 1 {
        let g = groups[0];
        let title = if entities.len() == 1 {
            g.kind.name().to_string()
        } else {
            format!("{} x{}", g.kind.name(), entities.len())
        };
        let mut rows = unit_component_rows(entities[0], world);
        if let Some(kind) = selection_formation(entities, world) {
            rows.push(("Formation", kind.name().to_string()));
        }
        return StatsView {
            title,
            accent: Some(g.owner),
            hovered: false,
            health: sum_health(entities, world),
            rows,
            hint: None,
        };
    }

    // Mixed army (2+ groups, or entities without kind)
    let shared_owner = groups
        .first()
        .map(|g| g.owner)
        .filter(|&o| groups.iter().all(|g| g.owner == o));
    let mut rows = Vec::new();
    if !groups.is_empty() {
        rows.push(("Types", groups.len().to_string()));
    }
    if let Some(kind) = selection_formation(entities, world) {
        rows.push(("Formation", kind.name().to_string()));
    }
    let hint = (groups.len() > 1).then_some("Hover portrait to inspect");

    StatsView {
        title: format!("{} units", entities.len()),
        accent: shared_owner,
        hovered: false,
        health: sum_health(entities, world),
        rows,
        hint,
    }
}

fn sum_health(entities: &[Entity], world: &World) -> Option<(i32, i32)> {
    let mut any = false;
    let mut cur = 0;
    let mut max = 0;
    for &e in entities {
        if let Some(h) = world.healths.get(e) {
            any = true;
            cur += h.current.max(0);
            max += h.max;
        }
    }
    any.then_some((cur, max))
}

/// Component-driven stat rows for a single representative unit or building.
fn unit_component_rows(e: Entity, world: &World) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    if let Some(speed) = world.speeds.get(e) {
        rows.push(("Speed", format!("{:.1}", speed.0)));
    }
    if world.construction.get(e).is_none() {
        if let Some(wpn) = world.weapons.get(e) {
            if let (Some(cur), Some(max)) = (wpn.ammo, wpn.def.max_ammo) {
                let ammo_text = if wpn.resupplying {
                    format!("{cur} / {max} (Refill)")
                } else if cur == 0 {
                    format!("0 / {max} (Empty)")
                } else {
                    format!("{cur} / {max}")
                };
                rows.push(("Rockets", ammo_text));
                rows.push(("Damage", wpn.def.damage.to_string()));
            } else {
                rows.push(("Damage", wpn.def.damage.to_string()));
                let reload = if wpn.def.cooldown < 1.0 {
                    format!("{:.2}s", wpn.def.cooldown)
                } else {
                    format!("{:.0}s", wpn.def.cooldown)
                };
                rows.push(("Reload", reload));
            }
        }
    }
    if world.mounted_gunners.get(e).is_some() {
        rows.push(("Gunner", "Mounted".to_string()));
    }
    if world.kinds.get(e) == Some(&UnitKind::Transporter) {
        let count = world.transport_passenger_count(e);
        rows.push((
            "Cargo",
            format!("{count} / {}", UnitKind::Transporter.transport_capacity()),
        ));
    }
    if let Some(anchor) = world.anchors.get(e) {
        let mode = match anchor.phase {
            AnchorPhase::Mobile => "Mobile".to_string(),
            AnchorPhase::Anchoring { ticks_remaining, .. } => {
                format!("Anchor {:.1}s", ticks_remaining as f32 * TICK_DURATION)
            }
            AnchorPhase::Anchored => "Anchored".to_string(),
            AnchorPhase::Detaching { ticks_remaining, .. } => {
                format!("Detach {:.1}s", ticks_remaining as f32 * TICK_DURATION)
            }
        };
        rows.push(("Mode", mode));
    }
    if let Some(b) = world.buildings.get(e) {
        let def = b.kind.def();
        if let Some(c) = world.construction.get(e) {
            let pct = (c.progress() * 100.0).floor() as i32;
            let rem = c.remaining_secs().ceil() as i32;
            rows.push(("Build", format!("{pct}% ({rem}s)")));
        } else {
            if let Some(up) = world.upgrades.get(e) {
                let pct = (up.progress() * 100.0).floor() as i32;
                let rem = up.remaining_secs().ceil() as i32;
                rows.push(("Upgrade", format!("{} {pct}% ({rem}s)", up.upgrade.def().short_name)));
            } else if b.has_upgrade(BuildingUpgrade::MachineGun) {
                rows.push(("Upgrade", BuildingUpgrade::MachineGun.def().name.to_string()));
            } else if let Some(pq) = world.production.get(e).filter(|pq| !pq.is_empty()) {
                let front = pq.front().unwrap();
                let pct = (front.progress() * 100.0).floor() as i32;
                let rem = front.remaining_secs().ceil() as i32;
                let extra = pq.len().saturating_sub(1);
                let val = if extra > 0 {
                    format!("{} {pct}% (+{extra})", front.kind.def().name)
                } else {
                    format!("{} {pct}% ({rem}s)", front.kind.def().name)
                };
                rows.push(("Train", val));
            } else {
                rows.push(("Status", "Active".to_string()));
            }
            if def.radar_range > 0.0 {
                rows.push(("Radar", "Active".to_string()));
            }
            if def.resupply_range > 0.0 {
                rows.push(("Resupply", format!("Range {:.1}", def.resupply_range)));
            }
            rows.push(("Vision", format!("{:.0}", def.vision_range)));
        }
        if b.kind.supports_rally_point() {
            let val = match world.rally_points.get(e) {
                Some(rp) => format!("{:.0}, {:.0}", rp.0.x, rp.0.z),
                None => "None".to_string(),
            };
            rows.push(("Rally", val));
        }
    }
    rows
}

/// Color for a health bar based on current/max ratio.
pub fn hp_color(current: i32, max: i32) -> Color {
    let ratio = if max > 0 {
        (current as f32 / max as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    if ratio > 0.5 {
        Color::new(64, 210, 96, 255)
    } else if ratio >= 0.25 {
        Color::new(235, 195, 52, 255)
    } else {
        Color::new(225, 68, 68, 255)
    }
}

/// How wide the portrait zone is for `n` groups, and how many tiles fit at most.
pub fn portrait_extent(side: f32, n: usize, max_w: f32) -> (f32, usize) {
    let tile = (side / 2.0).floor().max(1.0);
    let max_cols = ((max_w / tile).floor() as usize).max(2);
    let capacity = max_cols * 2;
    let shown = n.min(capacity);
    let w = if shown <= 4 { side } else { ((shown + 1) / 2) as f32 * tile };
    (w, capacity)
}

/// Splits the portrait zone into `n` sub-rectangles (callers clamp `n` to layout capacity):
/// - 0: empty
/// - 1: full portrait zone
/// - 2: two horizontal halves (left, right)
/// - 3+: 2-row column-major grid (`col = i / 2`, `row = i % 2`) with constant tile size
pub fn portrait_tiles(zone: Rectangle, n: usize) -> Vec<Rectangle> {
    match n {
        0 => Vec::new(),
        1 => vec![zone],
        2 => {
            let gap = (zone.width.min(zone.height) / 50.0).floor().max(1.0) * 2.0;
            let w = ((zone.width - gap) / 2.0).floor().max(1.0);
            vec![
                Rectangle::new(zone.x, zone.y, w, zone.height),
                Rectangle::new(zone.x + zone.width - w, zone.y, w, zone.height),
            ]
        }
        _ => {
            let tile = (zone.height / 2.0).floor().max(1.0);
            (0..n)
                .map(|i| {
                    Rectangle::new(
                        zone.x + (i / 2) as f32 * tile,
                        zone.y + (i % 2) as f32 * tile,
                        tile,
                        tile,
                    )
                })
                .collect()
        }
    }
}

/// Shared integer scale, panel height, padding, gap, and command button size derived from `win_h`.
fn command_metrics(win_h: f32) -> (i32, f32, f32, f32, f32) {
    let scale = (win_h as i32 / REF_HEIGHT).max(1);
    let h = (((win_h * PANEL_FRACTION) as i32 / scale).max(1) * scale) as f32;
    let pad = (6 * scale) as f32;
    let gap = (4 * scale) as f32;
    let side = (h - 2.0 * pad).max(1.0);
    let btn = ((side - gap) / 2.0).floor().max(1.0);
    (scale, h, pad, gap, btn)
}

/// All panel rectangles in window pixels, computed from the window size and group count alone.
#[derive(Clone, Copy)]
pub struct Layout {
    pub scale: i32,
    pub panel: Rectangle,
    pub portrait: Rectangle,
    pub stats: Rectangle,
    pub actions: Rectangle,
    pub capacity: usize,
}

impl Layout {
    /// `slide`: 0.0 = fully hidden below the window, 1.0 = fully shown.
    pub fn new(win_w: f32, win_h: f32, slide: f32, groups: usize) -> Self {
        let (scale, h, pad, gap, btn) = command_metrics(win_h);

        let panel = Rectangle::new(0.0, win_h - h, win_w, h);
        let side = (h - 2.0 * pad).max(1.0);
        let top = panel.y + pad;

        // 4 columns x 2 rows of square buttons
        let actions_w = 4.0 * btn + 3.0 * gap;
        let actions = Rectangle::new(win_w - pad - actions_w, top, actions_w, side);

        let portrait_x = pad;
        let max_w = (actions.x - pad - portrait_x - (MIN_STATS_W * scale) as f32 - pad).max(side);
        let tile = (side / 2.0).floor().max(1.0);
        let capped_max_w = max_w.min((MAX_PORTRAIT_TILES / 2) as f32 * tile);
        let (portrait_w, capacity) = portrait_extent(side, groups, capped_max_w);

        let portrait = Rectangle::new(portrait_x, top, portrait_w, side);
        let stats_x = portrait.x + portrait.width + pad;
        let stats_w = (actions.x - pad - stats_x).max(0.0);
        let stats = Rectangle::new(stats_x, top, stats_w, side);

        let dy = (h * (1.0 - slide)).round();
        let shift = |r: Rectangle| Rectangle::new(r.x, r.y + dy, r.width, r.height);

        Self {
            scale,
            panel: shift(panel),
            portrait: shift(portrait),
            stats: shift(stats),
            actions: shift(actions),
            capacity,
        }
    }
}

/// Pure geometry of the floating map build context menu in window pixels.
/// Uses the exact same button size and 3-column grid spacing as the Context Window's Action Buttons.
#[derive(Clone, Copy)]
pub struct BuildMenuLayout {
    pub scale: i32,
    pub frame: Rectangle,
    pub header: Rectangle,
    #[allow(dead_code)]
    pub grid: Rectangle,
    pub buttons: [Rectangle; BUILD_MENU_SLOTS],
}

impl BuildMenuLayout {
    pub fn new(anchor: Vector2, win: Vector2, panel_top: Option<f32>) -> Self {
        let (scale, _h, _pad, gap, btn) = command_metrics(win.y);
        let frame_pad = (5 * scale) as f32;
        let header_h = (10 * scale) as f32;
        let grid_w = BUILD_MENU_COLS as f32 * btn + (BUILD_MENU_COLS - 1) as f32 * gap;
        let grid_h = BUILD_MENU_ROWS as f32 * btn + (BUILD_MENU_ROWS - 1) as f32 * gap;
        let menu_w = grid_w + 2.0 * frame_pad;
        let menu_h = frame_pad + header_h + gap + grid_h + frame_pad;

        let offset = (6 * scale) as f32;
        let margin = (6 * scale) as f32;
        let max_bottom = panel_top
            .map_or(win.y - margin, |pt| (pt - margin).min(win.y - margin));

        let mut x = anchor.x + offset;
        if x + menu_w > win.x - margin {
            x = anchor.x - offset - menu_w;
        }
        x = x.clamp(margin, (win.x - margin - menu_w).max(margin)).round();

        let mut y = anchor.y + offset;
        if y + menu_h > max_bottom {
            y = anchor.y - offset - menu_h;
        }
        y = y.clamp(margin, (max_bottom - menu_h).max(margin)).round();

        let frame = Rectangle::new(x, y, menu_w, menu_h);
        let header = Rectangle::new(x + frame_pad, y + frame_pad, grid_w, header_h);
        let grid = Rectangle::new(x + frame_pad, y + frame_pad + header_h + gap, grid_w, grid_h);
        let buttons = std::array::from_fn(|i| {
            let col = (i % BUILD_MENU_COLS) as f32;
            let row = (i / BUILD_MENU_COLS) as f32;
            Rectangle::new(
                grid.x + col * (btn + gap),
                grid.y + row * (btn + gap),
                btn,
                btn,
            )
        });

        Self { scale, frame, header, grid, buttons }
    }
}

pub fn contains(r: Rectangle, p: Vector2) -> bool {
    p.x >= r.x && p.x < r.x + r.width && p.y >= r.y && p.y < r.y + r.height
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AnchorActive {
    Anchored, // anchored or anchoring (highlights ANC slot)
    Mobile,   // detached / mobile (highlights DET slot)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum UpgradeButtonState {
    Locked,     // tower still under initial construction (visible but dimmed/non-clickable)
    Available,  // completed tower eligible to install Machine Gun
    Installing, // upgrade currently being installed
    Installed,  // upgrade already equipped
}

#[derive(Clone, Copy, Debug)]
struct MapHold {
    origin: Vector2,
    world_pos: Vector3,
    elapsed: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AttackHoldSource {
    Mouse,
    Hotkey,
}

#[derive(Clone, Copy, Debug)]
struct AttackHold {
    source: AttackHoldSource,
    elapsed: f32,
}

#[derive(Clone, Copy, Debug)]
struct BuildMenuState {
    anchor: Vector2,
    world_pos: Option<Vector3>,
    awaiting_open_release: bool,
    hover: Option<usize>,
    pressed: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CargoHudStatus {
    Countdown(u32),
    Inbound(u32),
    Pickup,
}

pub struct Ui {
    slide: f32,                 // 0..1 linear progress
    hide_timer: f32,
    groups: Vec<PortraitGroup>, // last non-empty portrait groups, kept while sliding out
    stats: StatsView,           // last non-empty stats snapshot, kept while sliding out
    show_formations: bool,      // true when >1 mobile unit is selected (cached while sliding out)
    active_formation: Option<FormationKind>, // active formation shared by selected units
    show_anchor: bool,          // true when all selected units have Anchor capability (Artillery)
    anchor_active: Option<AnchorActive>,
    upgrade_mg: Option<UpgradeButtonState>, // Machine Gun upgrade state for selected Observation Tower(s)
    show_rally: bool,           // true when all selected entities are Barracks / Factory
    rally_active: bool,         // true when any selected Barracks / Factory has a collection point set
    producer_kind: Option<BuildingKind>, // Some(Barracks) or Some(Factory) when all selected share that producer kind
    producer_ready: bool,       // true when at least one selected Barracks/Factory has finished construction
    producer_credits: u32,      // available credits of the selected producer's owner
    queued_counts: Vec<(UnitKind, usize)>, // total queued count per UnitKind across selected producers
    show_extract: bool,         // true when at least one non-structure unit is selected
    show_dismount: bool,        // true when at least one selected Scout has a mounted Soldier
    has_export_zone: bool,      // true when the map has at least one Extraction Point
    can_move: bool,             // false when all selected entities are buildings or anchored
    can_attack: bool,           // false when all selected entities are unarmed or unanchored Artillery
    auto_attack_active: bool,   // true when any selected armed entity has auto-attack enabled
    attack_active: bool,        // true when any selected entity has auto-attack enabled or an active AttackTarget
    has_selection: bool,        // true when 1+ entities are currently selected
    interactive: bool,          // false while sliding out so stale cached groups aren't clickable
    pending_order: Option<PendingOrder>,
    build_preview_valid: Option<bool>,
    shift_queuing: bool,
    hover_tile: Option<usize>,
    hover_action: Option<usize>,
    pressed_action: Option<usize>,
    map_hold: Option<MapHold>,
    attack_hold: Option<AttackHold>,
    build_menu: Option<BuildMenuState>,
    local_credits: u32,
    recent_payout: Option<u32>,
    cargo_status: Option<CargoHudStatus>,
    contracts_open: bool,
    hover_economy_hud: bool,
    export_quotes: Vec<ExportContractQuote>,
}

impl Ui {
    pub fn new() -> Self {
        Ui {
            slide: 0.0,
            hide_timer: HIDE_DELAY,
            groups: Vec::new(),
            stats: StatsView::empty(),
            show_formations: false,
            active_formation: None,
            show_anchor: false,
            anchor_active: None,
            upgrade_mg: None,
            show_rally: false,
            rally_active: false,
            producer_kind: None,
            producer_ready: false,
            producer_credits: 0,
            queued_counts: Vec::new(),
            show_extract: false,
            show_dismount: false,
            has_export_zone: false,
            can_move: true,
            can_attack: true,
            auto_attack_active: false,
            attack_active: false,
            has_selection: false,
            interactive: false,
            pending_order: None,
            build_preview_valid: None,
            shift_queuing: false,
            hover_tile: None,
            hover_action: None,
            pressed_action: None,
            map_hold: None,
            attack_hold: None,
            build_menu: None,
            local_credits: 0,
            recent_payout: None,
            cargo_status: None,
            contracts_open: false,
            hover_economy_hud: false,
            export_quotes: Vec::new(),
        }
    }

    /// Returns `0..=1` hold progress once the player has held the inactive Attack button/hotkey
    /// long enough to display the auto-attack re-enable charge indicator.
    pub fn attack_hold_progress(&self) -> Option<f32> {
        let hold = self.attack_hold?;
        if hold.elapsed < LONG_PRESS_INDICATOR_DELAY {
            return None;
        }
        let span = (LONG_PRESS_DURATION - LONG_PRESS_INDICATOR_DELAY).max(1e-4);
        Some(((hold.elapsed - LONG_PRESS_INDICATOR_DELAY) / span).clamp(0.0, 1.0))
    }

    pub fn set_build_preview_valid(&mut self, valid: Option<bool>) {
        self.build_preview_valid = valid;
    }

    fn eased(&self) -> f32 {
        let s = self.slide;
        s * s * (3.0 - 2.0 * s) // smoothstep
    }

    fn layout(&self, win: Vector2) -> Layout {
        Layout::new(win.x, win.y, self.eased(), self.groups.len())
    }

    fn build_menu_layout_for(&self, anchor: Vector2, win: Vector2) -> BuildMenuLayout {
        let panel_top = (self.slide > 0.0).then(|| self.layout(win).panel.y);
        BuildMenuLayout::new(anchor, win, panel_top)
    }

    #[allow(dead_code)]
    pub fn is_build_menu_open(&self) -> bool {
        self.build_menu.is_some()
    }

    #[allow(dead_code)]
    pub fn build_menu_world_pos(&self) -> Option<Vector3> {
        self.build_menu.and_then(|m| m.world_pos)
    }

    #[allow(dead_code)]
    pub fn build_menu_layout(&self, win: Vector2) -> Option<BuildMenuLayout> {
        self.build_menu.map(|m| self.build_menu_layout_for(m.anchor, win))
    }

    #[allow(dead_code)]
    pub fn close_build_menu(&mut self) {
        self.build_menu = None;
    }

    /// Returns `(origin, 0..=1 progress)` once the player has held left-click long enough
    /// to show the charging ring (before the build context menu pops open).
    pub fn map_hold_progress(&self) -> Option<(Vector2, f32)> {
        let hold = self.map_hold?;
        if hold.elapsed < LONG_PRESS_INDICATOR_DELAY {
            return None;
        }
        let span = (LONG_PRESS_DURATION - LONG_PRESS_INDICATOR_DELAY).max(1e-4);
        let progress = ((hold.elapsed - LONG_PRESS_INDICATOR_DELAY) / span).clamp(0.0, 1.0);
        Some((hold.origin, progress))
    }

    /// Tracks a stationary left-click hold onto the map.
    /// Returns `true` on the frame the hold threshold completes and the build context menu opens.
    pub fn update_map_hold(
        &mut self,
        dt: f32,
        input: &FrameInput,
        ground_at_cursor: Option<Vector3>,
        suppressed: bool,
    ) -> bool {
        if suppressed || self.pending_order.is_some() || self.build_menu.is_some() {
            self.map_hold = None;
            return false;
        }

        if !input.left_down || input.left_released {
            self.map_hold = None;
            return false;
        }

        if input.left_pressed {
            self.map_hold = ground_at_cursor.map(|world_pos| MapHold {
                origin: input.mouse_pos,
                world_pos,
                elapsed: 0.0,
            });
            return false;
        }

        let Some(hold) = self.map_hold.as_mut() else {
            return false;
        };

        let dx = (input.mouse_pos.x - hold.origin.x).abs();
        let dy = (input.mouse_pos.y - hold.origin.y).abs();
        if dx >= DRAG_THRESHOLD || dy >= DRAG_THRESHOLD {
            self.map_hold = None;
            return false;
        }

        hold.elapsed += dt;
        if hold.elapsed >= LONG_PRESS_DURATION {
            let origin = hold.origin;
            let world_pos = hold.world_pos;
            self.map_hold = None;
            self.build_menu = Some(BuildMenuState {
                anchor: origin,
                world_pos: Some(world_pos),
                awaiting_open_release: true,
                hover: None,
                pressed: None,
            });
            return true;
        }

        false
    }

    /// Number of groups rendered as 3D portraits (when overflowing capacity, the last tile is `+N`).
    fn rendered_group_count(&self, capacity: usize) -> usize {
        if self.groups.len() > capacity {
            capacity.saturating_sub(1)
        } else {
            self.groups.len()
        }
    }

    /// Call once per frame with real frame time. `pinned` is for things that keep
    /// the panel open without a selection (the build menu, later).
    /// When `pending_order` is `Some`, the panel hides immediately so the full map is clickable.
    pub fn update(
        &mut self,
        dt: f32,
        selected: &[Entity],
        world: &World,
        pinned: bool,
        pending_order: Option<PendingOrder>,
    ) {
        let suppressed = pending_order.is_some();
        self.pending_order = pending_order;
        self.local_credits = world.credits(LOCAL_PLAYER);
        self.recent_payout = world.cargo_helicopter.last_local_payout.map(|(amt, _)| amt);
        self.export_quotes = world.export_market.quotes_by_demand();
        self.has_export_zone = !world.export_zones.is_empty();
        self.cargo_status = self.has_export_zone.then(|| {
            let secs = world.cargo_helicopter.secs_until_pickup().ceil() as u32;
            match world.cargo_helicopter.active.map(|h| h.phase) {
                Some(HelicopterPhase::Inbound { .. }) => CargoHudStatus::Inbound(secs),
                Some(HelicopterPhase::Hovering { .. }) => CargoHudStatus::Pickup,
                Some(HelicopterPhase::Outbound { .. }) | None => CargoHudStatus::Countdown(secs),
            }
        });
        if suppressed {
            self.map_hold = None;
            self.attack_hold = None;
            self.build_menu = None;
        }
        self.has_selection = !selected.is_empty();
        self.interactive = self.has_selection && !suppressed;
        if !selected.is_empty() {
            let groups = group_selection(selected, world);
            let hovered = self.hover_tile.and_then(|i| groups.get(i).copied());
            self.stats = build_stats(selected, world, &groups, hovered);
            self.show_extract = selected.iter().any(|&e| world.kinds.get(e).is_some());
            self.show_dismount = selected.iter().any(|&e| world.has_boarded_soldiers(e));
            self.can_move = selected.iter().any(|&e| world.can_move(e));
            self.can_attack = selected.iter().any(|&e| {
                world.construction.get(e).is_none()
                    && world.weapons.get(e).is_some_and(Weapon::has_ammo)
                    && world.anchors.get(e).is_none_or(|a| a.phase == AnchorPhase::Anchored)
                    && !world.is_entity_in_armistice_zone(e)
            });
            self.auto_attack_active = selected
                .iter()
                .any(|&e| {
                    world.construction.get(e).is_none()
                        && world.weapons.get(e).is_some_and(|w| w.auto_attack)
                });
            self.attack_active = self.auto_attack_active
                || selected
                    .iter()
                    .any(|&e| world.attack_targets.get(e).is_some());
            if !self.can_attack || self.attack_active {
                self.attack_hold = None;
            }
            self.show_anchor = selected.iter().all(|&e| world.anchors.get(e).is_some());
            self.anchor_active = if self.show_anchor {
                let all_detached = selected.iter().all(|&e| {
                    world.anchors.get(e).is_some_and(|a| {
                        matches!(a.phase, AnchorPhase::Mobile | AnchorPhase::Detaching { .. })
                    })
                });
                let all_anchored = selected.iter().all(|&e| {
                    world.anchors.get(e).is_some_and(|a| {
                        matches!(a.phase, AnchorPhase::Anchored | AnchorPhase::Anchoring { .. })
                    })
                });
                if all_detached {
                    Some(AnchorActive::Mobile)
                } else if all_anchored {
                    Some(AnchorActive::Anchored)
                } else {
                    None
                }
            } else {
                None
            };
            self.show_formations = selected.len() > 1
                && !self.show_anchor
                && selected.iter().all(|&e| world.buildings.get(e).is_none());
            self.active_formation = selection_formation(selected, world);

            let all_obs_towers = selected.iter().all(|&e| {
                world
                    .buildings
                    .get(e)
                    .is_some_and(|b| b.kind == BuildingKind::ObservationTower)
            });
            self.upgrade_mg = if all_obs_towers {
                if selected
                    .iter()
                    .any(|&e| world.can_start_upgrade(e, BuildingUpgrade::MachineGun))
                {
                    Some(UpgradeButtonState::Available)
                } else if selected.iter().any(|&e| {
                    world
                        .upgrades
                        .get(e)
                        .is_some_and(|u| u.upgrade == BuildingUpgrade::MachineGun)
                }) {
                    Some(UpgradeButtonState::Installing)
                } else if selected.iter().all(|&e| {
                    world
                        .buildings
                        .get(e)
                        .is_some_and(|b| b.has_upgrade(BuildingUpgrade::MachineGun))
                }) {
                    Some(UpgradeButtonState::Installed)
                } else {
                    Some(UpgradeButtonState::Locked)
                }
            } else {
                None
            };
            let all_rally_capable = selected.iter().all(|&e| {
                world
                    .buildings
                    .get(e)
                    .is_some_and(|b| b.kind.supports_rally_point())
            });
            self.show_rally = all_rally_capable;
            self.rally_active = all_rally_capable
                && selected.iter().any(|&e| world.rally_points.get(e).is_some());

            let shared_producer = selected
                .first()
                .and_then(|&e| world.buildings.get(e).map(|b| b.kind))
                .filter(|&k| !k.producible_units().is_empty())
                .filter(|&k| {
                    selected
                        .iter()
                        .all(|&e| world.buildings.get(e).is_some_and(|b| b.kind == k))
                });
            self.producer_kind = shared_producer;
            self.producer_ready = shared_producer.is_some()
                && selected
                    .iter()
                    .any(|&e| world.entities.is_alive(e) && world.construction.get(e).is_none());
            self.producer_credits = selected
                .first()
                .and_then(|&e| world.owners.get(e).map(|o| world.credits(o.0)))
                .unwrap_or(self.local_credits);
            self.queued_counts.clear();
            if let Some(pk) = shared_producer {
                for &unit_kind in pk.producible_units() {
                    let count: usize = selected
                        .iter()
                        .filter_map(|&e| world.production.get(e))
                        .map(|pq| pq.count_of(unit_kind))
                        .sum();
                    if count > 0 {
                        self.queued_counts.push((unit_kind, count));
                    }
                }
            }

            if self.stats.hint.is_none() {
                let any_refilling = selected
                    .iter()
                    .any(|&e| world.weapons.get(e).is_some_and(|w| w.resupplying));
                let all_empty = selected
                    .iter()
                    .all(|&e| world.weapons.get(e).is_some_and(Weapon::is_empty));
                let all_unmounted_scouts = selected.iter().all(|&e| {
                    world.kinds.get(e) == Some(&UnitKind::Scout) && !world.is_scout_mounted(e)
                });
                let all_empty_transporters = selected.iter().all(|&e| {
                    world.kinds.get(e) == Some(&UnitKind::Transporter)
                        && !world.has_transport_passengers(e)
                });
                let any_loaded_transporter = selected
                    .iter()
                    .any(|&e| world.has_transport_passengers(e));
                let hovered_extract_hint = (self.hover_action == Some(6) && self.show_extract)
                    .then_some("G: Drive to nearest Extraction Point");
                let hovered_dismount_hint = (self.hover_action == Some(7) && self.show_dismount)
                    .then_some(if any_loaded_transporter {
                        "F: Unload Soldiers"
                    } else {
                        "F: Dismount Soldier"
                    });
                let hovered_attack_hint = (self.hover_action == Some(1)
                    && self.can_attack
                    && self.producer_kind.is_none())
                .then(|| {
                    if self.auto_attack_active {
                        "A: Auto-attack ON (click to disable)"
                    } else if self.attack_active {
                        "A: Attacking (click to cancel)"
                    } else {
                        "A: Click target  |  Hold: Auto-attack"
                    }
                });
                let hovered_prod_hint = self.hover_action.and_then(|idx| {
                    let pk = self.producer_kind?;
                    let slot = production_slots_for(pk).get(idx.checked_sub(1)?)?;
                    match slot.action {
                        UiAction::ProduceUnit(UnitKind::Soldier) => Some("Soldier: $50 (10s)"),
                        UiAction::ProduceUnit(UnitKind::Scout) => Some("Scout: $65 (6s)"),
                        UiAction::ProduceUnit(UnitKind::LightTank) => Some("Light Tank: $120 (12s)"),
                        UiAction::ProduceUnit(UnitKind::Transporter) => Some("Transporter: $180 (20s)"),
                        UiAction::ProduceUnit(UnitKind::HeavyTank) => Some("Heavy Tank: $350 (36s)"),
                        UiAction::ProduceUnit(UnitKind::RocketLauncher) => {
                            Some("Rocket Launcher: $150 (8s)")
                        }
                        _ => None,
                    }
                });
                self.stats.hint = hovered_extract_hint
                    .or(hovered_dismount_hint)
                    .or(hovered_attack_hint)
                    .or(hovered_prod_hint)
                    .or_else(|| match self.upgrade_mg {
                        Some(UpgradeButtonState::Locked) => Some("Finish tower to upgrade"),
                        Some(UpgradeButtonState::Available) => Some("U: Upgrade Machine Gun"),
                        Some(UpgradeButtonState::Installing) => Some("Installing Machine Gun..."),
                        _ if self.producer_kind.is_some() && !self.producer_ready => {
                            Some("Finish building to produce")
                        }
                        _ if self.show_rally => Some("Y: Set collection point"),
                        _ if any_refilling => Some("Refilling at Depot..."),
                        _ if all_empty => Some("Empty - Refill at Depot"),
                        _ if all_unmounted_scouts => Some("Right-click with Soldier to mount"),
                        _ if all_empty_transporters => Some("Right-click with Soldiers to board"),
                        _ => None,
                    });
            }
            if !groups.is_empty() {
                self.groups = groups;
            }
        } else {
            self.attack_hold = None;
        }
        let wanted = !suppressed && (!selected.is_empty() || pinned);
        if suppressed {
            self.hide_timer = HIDE_DELAY; // skip beat delay when targeting on the map
        } else if wanted {
            self.hide_timer = 0.0;
        } else {
            self.hide_timer += dt;
        }
        let open = wanted || (self.slide > 0.0 && self.hide_timer < HIDE_DELAY);
        let dir = if open { 1.0 } else { -1.0 };
        self.slide = (self.slide + dir * SLIDE_SPEED * dt).clamp(0.0, 1.0);
    }

    pub fn is_visible(&self) -> bool {
        self.slide > 0.0
    }

    pub fn pending_order(&self) -> Option<PendingOrder> {
        self.pending_order
    }

    /// The `(kind, owner)` of the portrait tile currently under the cursor, if interactive.
    pub fn hovered_group(&self) -> Option<(EntityKind, u8)> {
        if !self.interactive {
            return None;
        }
        self.hover_tile
            .and_then(|i| self.groups.get(i))
            .map(|g| (g.kind, g.owner))
    }

    /// Groups to render into 3D portrait textures this frame (empty when hidden).
    pub fn rendered_portrait_groups(&self, win: Vector2) -> &[PortraitGroup] {
        if !self.is_visible() {
            return &[];
        }
        let cap = self.layout(win).capacity;
        &self.groups[..self.rendered_group_count(cap)]
    }

    /// Sub-rectangles corresponding 1-to-1 with `rendered_portrait_groups(win)`.
    pub fn rendered_portrait_tiles(&self, win: Vector2) -> Vec<Rectangle> {
        if !self.is_visible() {
            return Vec::new();
        }
        let l = self.layout(win);
        let shown = self.groups.len().min(l.capacity);
        let mut tiles = portrait_tiles(l.portrait, shown);
        if self.groups.len() > l.capacity {
            tiles.pop(); // last tile is reserved for the +N overflow indicator
        }
        tiles
    }

    pub fn wants_mouse(&self, mouse: Vector2, win: Vector2) -> bool {
        if let Some(menu) = self.build_menu {
            if contains(self.build_menu_layout_for(menu.anchor, win).frame, mouse) {
                return true;
            }
        }
        let has_cargo = self.cargo_status.is_some();
        if self.pending_order.is_none() {
            if contains(economy_hud_rect(win, has_cargo), mouse) {
                return true;
            }
            if self.contracts_open
                && contains(export_contracts_rect(win, has_cargo, self.export_quotes.len()), mouse)
            {
                return true;
            }
        }
        self.pending_order.is_none()
            && self.slide > 0.0
            && contains(self.layout(win).panel, mouse)
    }

    /// Convenience wrapper for tests / zero-dt single-frame input handling.
    #[allow(dead_code)]
    pub fn handle_input(&mut self, input: &mut FrameInput) -> Option<UiAction> {
        self.handle_input_timed(0.0, input)
    }

    /// Call once per frame, first. Returns a UI action if a widget was clicked/held or an action
    /// hotkey (M / A / P, plus E / R for Artillery, or 1..7 for the build menu) was pressed,
    /// and swallows mouse presses that land on UI widgets. Releases pass through (see rule 2).
    pub fn handle_input_timed(&mut self, dt: f32, input: &mut FrameInput) -> Option<UiAction> {
        let win = input.window_size;
        self.shift_queuing = input.shift_down;
        self.hover_tile = None;
        self.hover_action = None;
        self.pressed_action = None;
        self.hover_economy_hud = false;

        // Floating map build context menu takes priority while open
        if let Some(menu_state) = self.build_menu.as_mut() {
            self.attack_hold = None;
            if !input.left_down {
                menu_state.awaiting_open_release = false;
            }
            let awaiting_release = menu_state.awaiting_open_release;
            let anchor = menu_state.anchor;
            let layout = self.build_menu_layout_for(anchor, win);

            let mut hover = None;
            let mut pressed = None;
            let mut action = None;
            let mut close_menu = false;

            if let Some(idx) = input.build_hotkey_down.filter(|&i| i < BUILD_SLOTS.len()) {
                pressed = Some(idx);
            }
            if let Some(idx) = input.build_hotkey_pressed.filter(|&i| i < BUILD_SLOTS.len()) {
                action = Some(UiAction::Build(BUILD_SLOTS[idx].kind));
                close_menu = true;
            }

            if let Some(i) = tile_hit(&layout.buttons, input.mouse_pos) {
                if let Some(slot) = BUILD_SLOTS.get(i) {
                    hover = Some(i);
                    if input.left_down && !awaiting_release {
                        pressed = Some(i);
                    }
                    if input.left_pressed {
                        action = Some(UiAction::Build(slot.kind));
                        close_menu = true;
                    }
                }
            }

            let inside_menu = contains(layout.frame, input.mouse_pos);
            if input.right_pressed || input.escape_pressed || (input.left_pressed && !inside_menu) {
                close_menu = true;
            }

            // Swallow mouse presses while the context menu is open so dismissing or clicking
            // a build option never disturbs selection or issues map orders.
            if input.left_pressed || input.right_pressed || inside_menu {
                input.left_pressed = false;
                input.right_pressed = false;
            }
            if input.escape_pressed {
                input.escape_pressed = false;
            }
            if inside_menu {
                input.scroll = 0.0;
            }

            if close_menu {
                self.build_menu = None;
            } else if let Some(state) = self.build_menu.as_mut() {
                state.hover = hover;
                state.pressed = pressed;
            }

            return action;
        }

        // Top-right credits HUD & optional Export Contracts dropdown (only when no map order is armed)
        if self.pending_order.is_none() && win.x > 0.0 && win.y > 0.0 {
            let has_cargo = self.cargo_status.is_some();
            let hud_rect = economy_hud_rect(win, has_cargo);
            if contains(hud_rect, input.mouse_pos) {
                self.hover_economy_hud = true;
                if input.left_pressed {
                    self.contracts_open = !self.contracts_open;
                }
                input.left_pressed = false;
                input.right_pressed = false;
                input.scroll = 0.0;
                return None;
            }
            if self.contracts_open {
                if input.escape_pressed {
                    self.contracts_open = false;
                    input.escape_pressed = false;
                }
                let drop_rect = export_contracts_rect(win, has_cargo, self.export_quotes.len());
                if contains(drop_rect, input.mouse_pos) {
                    if input.right_pressed {
                        self.contracts_open = false;
                    }
                    input.left_pressed = false;
                    input.right_pressed = false;
                    input.scroll = 0.0;
                    return None;
                }
            }
        }

        let mut action = None;
        let can_click_upgrade_mg = self.upgrade_mg == Some(UpgradeButtonState::Available);
        let can_extract = self.show_extract && self.can_move && self.has_export_zone;
        let can_produce_kind = |kind: UnitKind| -> bool {
            self.producer_ready && self.producer_credits >= kind.def().cost
        };

        // Check whether an in-progress Attack hold (for short-click target vs long-press auto-attack)
        // completes or releases this frame.
        if !self.has_selection
            || !self.can_attack
            || self.attack_active
            || self.pending_order.is_some()
            || self.producer_kind.is_some()
        {
            self.attack_hold = None;
        }
        if let Some(mut hold) = self.attack_hold {
            let over_atk = self.interactive
                && self.wants_mouse(input.mouse_pos, win)
                && {
                    let l = self.layout(win);
                    let buttons = action_button_rects(l.actions, l.scale);
                    tile_hit(&buttons, input.mouse_pos) == Some(1)
                };
            match hold.source {
                AttackHoldSource::Mouse => {
                    if input.left_down && !input.left_released {
                        if over_atk {
                            hold.elapsed += dt;
                            self.pressed_action = Some(1);
                            if hold.elapsed >= LONG_PRESS_DURATION {
                                self.attack_hold = None;
                                action = Some(UiAction::EnableAutoAttack);
                            } else {
                                self.attack_hold = Some(hold);
                            }
                        } else {
                            self.attack_hold = None;
                        }
                    } else {
                        self.attack_hold = None;
                        if over_atk {
                            action = Some(UiAction::Attack);
                        }
                    }
                }
                AttackHoldSource::Hotkey => {
                    if input.action_attack_down {
                        hold.elapsed += dt;
                        self.pressed_action = Some(1);
                        if hold.elapsed >= LONG_PRESS_DURATION {
                            self.attack_hold = None;
                            action = Some(UiAction::EnableAutoAttack);
                        } else {
                            self.attack_hold = Some(hold);
                        }
                    } else {
                        self.attack_hold = None;
                        action = Some(UiAction::Attack);
                    }
                }
            }
        }

        if self.has_selection {
            if self.can_move && input.action_move_down {
                self.pressed_action = Some(0);
            } else if self.show_rally && input.action_rally_down {
                self.pressed_action = Some(0);
            } else if self.can_attack && input.action_attack_down {
                self.pressed_action = Some(1);
            } else if self.can_move && input.action_patrol_down {
                self.pressed_action = Some(2);
            } else if self.show_anchor && input.action_anchor_down {
                self.pressed_action = Some(3);
            } else if self.show_anchor && input.action_detach_down {
                self.pressed_action = Some(4);
            } else if can_click_upgrade_mg && input.action_upgrade_down {
                self.pressed_action = Some(3);
            } else if can_extract && input.action_extract_down {
                self.pressed_action = Some(6);
            } else if self.show_dismount && input.action_dismount_down {
                self.pressed_action = Some(7);
            } else if let (Some(pk), Some(idx)) = (self.producer_kind, input.build_hotkey_down) {
                if let Some(slot) = production_slots_for(pk).get(idx) {
                    if let UiAction::ProduceUnit(kind) = slot.action {
                        if can_produce_kind(kind) {
                            self.pressed_action = Some(1 + idx);
                        }
                    }
                }
            }

            if self.can_move && input.action_move_pressed {
                action = Some(UiAction::Move);
            } else if self.show_rally && input.action_rally_pressed {
                action = Some(UiAction::RallyPoint);
            } else if self.can_attack
                && input.action_attack_pressed
                && self.attack_hold.is_none()
                && action.is_none()
            {
                if self.attack_active {
                    action = Some(UiAction::CancelAttack);
                } else if !input.action_attack_down {
                    action = Some(UiAction::Attack);
                } else {
                    self.attack_hold = Some(AttackHold {
                        source: AttackHoldSource::Hotkey,
                        elapsed: 0.0,
                    });
                }
            } else if self.can_move && input.action_patrol_pressed {
                action = Some(UiAction::Patrol);
            } else if self.show_anchor && input.action_anchor_pressed {
                action = Some(UiAction::Anchor);
            } else if self.show_anchor && input.action_detach_pressed {
                action = Some(UiAction::Detach);
            } else if can_click_upgrade_mg && input.action_upgrade_pressed {
                action = Some(UiAction::Upgrade(BuildingUpgrade::MachineGun));
            } else if can_extract && input.action_extract_pressed {
                action = Some(UiAction::Extract);
            } else if self.show_dismount && input.action_dismount_pressed {
                action = Some(UiAction::Dismount);
            } else if let (Some(pk), Some(idx)) = (self.producer_kind, input.build_hotkey_pressed) {
                if let Some(slot) = production_slots_for(pk).get(idx) {
                    if let UiAction::ProduceUnit(kind) = slot.action {
                        if can_produce_kind(kind) {
                            action = Some(UiAction::ProduceUnit(kind));
                        }
                    }
                }
            }
        }

        if !self.wants_mouse(input.mouse_pos, win) {
            return action;
        }

        if self.interactive {
            // 1. Portrait tiles (excludes any +N overflow tile)
            let tiles = self.rendered_portrait_tiles(win);
            self.hover_tile = tile_hit(&tiles, input.mouse_pos);
            if let (Some(i), true) = (self.hover_tile, input.left_pressed) {
                if let Some(g) = self.groups.get(i) {
                    action = Some(UiAction::SelectGroup {
                        kind: g.kind,
                        owner: g.owner,
                        remove: input.shift_down,
                    });
                }
            }

            // 2. Action buttons (4x2 command card)
            let l = self.layout(win);
            let buttons = action_button_rects(l.actions, l.scale);
            let slots = action_slots(
                self.show_formations,
                self.show_anchor,
                self.upgrade_mg.is_some(),
                self.show_rally,
                self.producer_kind,
                self.show_extract,
                self.show_dismount,
                self.can_move,
                self.can_attack,
            );
            if let Some(i) = tile_hit(&buttons, input.mouse_pos) {
                if let Some(slot) = slots[i] {
                    let enabled = match slot.action {
                        UiAction::Upgrade(BuildingUpgrade::MachineGun) => can_click_upgrade_mg,
                        UiAction::ProduceUnit(kind) => can_produce_kind(kind),
                        UiAction::Extract => can_extract,
                        _ => true,
                    };
                    if enabled {
                        self.hover_action = Some(i);
                        if input.left_down {
                            self.pressed_action = Some(i);
                        }
                        if input.left_pressed {
                            match slot.action {
                                UiAction::Attack if self.attack_active => {
                                    action = Some(UiAction::CancelAttack);
                                }
                                UiAction::Attack => {
                                    if !input.left_down || input.left_released {
                                        action = Some(UiAction::Attack);
                                    } else if self.attack_hold.is_none() && action.is_none() {
                                        self.attack_hold = Some(AttackHold {
                                            source: AttackHoldSource::Mouse,
                                            elapsed: 0.0,
                                        });
                                    }
                                }
                                other => {
                                    action = Some(other);
                                }
                            }
                        }
                    }
                }
            }
        }

        // Swallow presses after reading them
        input.left_pressed = false;
        input.right_pressed = false;
        input.scroll = 0.0; // later: scrolling inside lists
        action
    }

    pub fn draw(&self, d: &mut RaylibDrawHandle, win: Vector2, mouse: Vector2) {
        let hud_scale = hud_scale_for(win);
        draw_economy_hud(
            d,
            win,
            hud_scale,
            self.local_credits,
            self.recent_payout,
            self.cargo_status,
            self.hover_economy_hud,
            self.contracts_open,
        );
        if self.contracts_open && self.pending_order.is_none() {
            draw_export_contracts_dropdown(
                d,
                win,
                hud_scale,
                self.cargo_status.is_some(),
                &self.export_quotes,
            );
        }

        if let Some(order) = self.pending_order {
            draw_order_cursor(d, mouse, hud_scale, order, self.shift_queuing, self.build_preview_valid);
        }

        if self.slide <= 0.0 {
            return;
        }
        let l = self.layout(win);

        d.draw_rectangle_rec(l.panel, Color::new(24, 28, 36, 255));
        d.draw_rectangle(
            l.panel.x as i32,
            l.panel.y as i32,
            l.panel.width as i32,
            l.scale,
            Color::new(70, 80, 96, 255),
        );

        for r in [l.portrait, l.stats] {
            d.draw_rectangle_lines(
                r.x as i32,
                r.y as i32,
                r.width as i32,
                r.height as i32,
                Color::new(50, 58, 72, 255),
            );
        }

        draw_stats(d, l.stats, l.scale, &self.stats);
        draw_actions(
            d,
            l.actions,
            l.scale,
            self.hover_action,
            self.pressed_action,
            self.show_formations,
            self.active_formation,
            self.show_anchor,
            self.anchor_active,
            self.upgrade_mg,
            self.show_rally,
            self.rally_active,
            self.producer_kind,
            self.producer_ready,
            self.producer_credits,
            &self.queued_counts,
            self.show_extract,
            self.show_dismount,
            self.has_export_zone,
            self.can_move,
            self.can_attack,
            self.attack_active,
            self.attack_hold_progress(),
        );
    }

    /// Drawn after the portrait textures are blitted: per-tile frames, hover highlight,
    /// count badges, and the `+N` tile when groups exceed layout capacity.
    pub fn draw_portrait_overlays(&self, d: &mut RaylibDrawHandle, win: Vector2) {
        if !self.is_visible() {
            return;
        }
        let l = self.layout(win);
        let shown = self.groups.len().min(l.capacity);
        let tiles = portrait_tiles(l.portrait, shown);
        let rendered = self.rendered_group_count(l.capacity);
        let fs = 5 * l.scale;
        let pad = 2 * l.scale;

        for (i, (tile, group)) in tiles[..rendered].iter().zip(self.groups.iter()).enumerate() {
            if self.hover_tile == Some(i) {
                d.draw_rectangle_lines(
                    tile.x as i32,
                    tile.y as i32,
                    tile.width as i32,
                    tile.height as i32,
                    Color::YELLOW,
                );
            } else if tiles.len() > 1 {
                d.draw_rectangle_lines(
                    tile.x as i32,
                    tile.y as i32,
                    tile.width as i32,
                    tile.height as i32,
                    Color::new(60, 70, 88, 255),
                );
            }
            if group.count > 1 {
                let label = format!("x{}", group.count);
                let tw = d.measure_text(&label, fs);
                let bx = (tile.x + tile.width) as i32 - tw - pad * 2;
                let by = (tile.y + tile.height) as i32 - fs - pad;
                d.draw_rectangle(
                    bx - pad,
                    by - l.scale,
                    tw + pad * 2,
                    fs + l.scale * 2,
                    Color::new(14, 18, 24, 200),
                );
                d.draw_text(&label, bx, by, fs, Color::RAYWHITE);
            }
        }

        // Overflow +N indicator on the final tile when groups.len() > capacity
        if self.groups.len() > l.capacity {
            if let Some(tile) = tiles.last() {
                let hidden = self.groups.len() - l.capacity + 1;
                let label = format!("+{hidden}");
                let overflow_fs = 7 * l.scale;
                let tw = d.measure_text(&label, overflow_fs);
                d.draw_rectangle_rec(*tile, Color::new(30, 36, 48, 255));
                d.draw_rectangle_lines(
                    tile.x as i32,
                    tile.y as i32,
                    tile.width as i32,
                    tile.height as i32,
                    Color::new(60, 70, 88, 255),
                );
                d.draw_text(
                    &label,
                    (tile.x + (tile.width - tw as f32) * 0.5).round() as i32,
                    (tile.y + (tile.height - overflow_fs as f32) * 0.5).round() as i32,
                    overflow_fs,
                    Color::LIGHTGRAY,
                );
            }
        }
    }

    /// Drawn last in Pass 3 so the long-press hold ring and floating build context menu
    /// always render cleanly on top of the scene and bottom Context Window.
    pub fn draw_map_context_menu(&self, d: &mut RaylibDrawHandle, win: Vector2) {
        if let Some((origin, progress)) = self.map_hold_progress() {
            let scale = (win.y as i32 / REF_HEIGHT).max(1);
            draw_hold_progress(d, origin, scale, progress);
        }

        if let Some(menu) = self.build_menu {
            let layout = self.build_menu_layout_for(menu.anchor, win);
            draw_build_menu(d, menu.anchor, &layout, menu.hover, menu.pressed);
        }
    }
}

fn draw_stats(d: &mut RaylibDrawHandle, zone: Rectangle, scale: i32, stats: &StatsView) {
    let pad = 4 * scale;
    let x = zone.x as i32 + pad;
    let max_w = (zone.width as i32 - 2 * pad).max(0);
    let bottom = (zone.y + zone.height) as i32 - pad;
    if max_w <= 0 {
        return;
    }

    let mut y = zone.y as i32 + pad;

    // 1. Title row (with optional owner-colored pip)
    let title_fs = 8 * scale;
    let mut title_x = x;
    if let Some(owner) = stats.accent {
        let pip = 5 * scale;
        let pip_y = y + (title_fs - pip) / 2;
        d.draw_rectangle(x, pip_y, pip, pip, owner_color_by_id(owner));
        title_x += pip + 3 * scale;
    }
    let title_color = if stats.hovered { Color::YELLOW } else { Color::RAYWHITE };
    d.draw_text(&stats.title, title_x, y, title_fs, title_color);
    y += title_fs + 3 * scale;

    // 2. Health bar (only when Health component is present)
    if let Some((cur, max)) = stats.health {
        let bar_h = 8 * scale;
        if y + bar_h <= bottom {
            let bar_w = max_w.min(110 * scale);
            let fill_w = if max > 0 {
                ((cur.clamp(0, max) as f32 / max as f32) * bar_w as f32).round() as i32
            } else {
                0
            };
            d.draw_rectangle(x, y, bar_w, bar_h, Color::new(14, 18, 24, 255));
            if fill_w > 0 {
                d.draw_rectangle(x, y, fill_w, bar_h, hp_color(cur, max));
            }
            d.draw_rectangle_lines(x, y, bar_w, bar_h, Color::new(60, 70, 88, 255));

            let hp_fs = 5 * scale;
            let label = format!("{cur} / {max}");
            let tw = d.measure_text(&label, hp_fs);
            let tx = x + (bar_w - tw) / 2;
            let ty = y + (bar_h - hp_fs) / 2;
            // Subtle drop shadow keeps white text readable over bright green/yellow bars
            d.draw_text(&label, tx + scale, ty + scale, hp_fs, Color::new(10, 12, 16, 200));
            d.draw_text(&label, tx, ty, hp_fs, Color::RAYWHITE);

            y += bar_h + 4 * scale;
        }
    }

    // 3. Component stat rows
    let row_fs = 6 * scale;
    let row_step = 8 * scale;
    for (label, value) in &stats.rows {
        if y + row_fs > bottom {
            break;
        }
        let line = format!("{label}: {value}");
        d.draw_text(&line, x, y, row_fs, Color::new(190, 200, 214, 255));
        y += row_step;
    }

    // 4. Optional footer hint (only drawn if it fits inside the stats box)
    if let Some(hint) = stats.hint {
        let hint_fs = 5 * scale;
        if y + hint_fs <= bottom && d.measure_text(hint, hint_fs) <= max_w {
            d.draw_text(hint, x, bottom - hint_fs, hint_fs, Color::new(125, 138, 158, 255));
        }
    }
}

fn tint_active_bg(accent: Color, strength: f32) -> Color {
    let blend = |base: u8, a: u8| -> u8 {
        ((base as f32) * (1.0 - strength) + (a as f32) * strength).round().clamp(0.0, 255.0) as u8
    };
    Color::new(blend(24, accent.r), blend(28, accent.g), blend(36, accent.b), 255)
}

fn draw_command_button(
    d: &mut RaylibDrawHandle,
    rect: Rectangle,
    scale: i32,
    hotkey: &str,
    label: &str,
    accent: Color,
    is_hovered: bool,
    is_pressed: bool,
    is_active: bool,
    draw_icon: impl FnOnce(&mut RaylibDrawHandle, i32, i32, i32, Color),
) {
    let (x, y, w, h) = (rect.x as i32, rect.y as i32, rect.width as i32, rect.height as i32);
    let label_fs = 4 * scale;
    let key_fs = 4 * scale;
    let pad = 2 * scale;

    let bg = if is_pressed {
        if is_active { tint_active_bg(accent, 0.16) } else { Color::new(22, 28, 38, 255) }
    } else if is_active && is_hovered {
        tint_active_bg(accent, 0.34)
    } else if is_active {
        tint_active_bg(accent, 0.24)
    } else if is_hovered {
        Color::new(46, 56, 74, 255)
    } else {
        Color::new(34, 40, 52, 255)
    };
    let border = if is_hovered || is_pressed {
        Color::YELLOW
    } else if is_active {
        accent
    } else {
        Color::new(66, 78, 98, 255)
    };

    d.draw_rectangle(x, y, w, h, bg);
    d.draw_rectangle_lines(x, y, w, h, border);
    if is_active {
        // Top accent bar makes active toggle state unmistakable at a glance
        d.draw_rectangle(x + scale, y + scale, (w - 2 * scale).max(1), scale, accent);
    }

    let off = if is_pressed { scale } else { 0 };
    // Corner hotkey badge
    let key_color = if is_active {
        accent
    } else {
        Color::new(140, 152, 172, 255)
    };
    d.draw_text(hotkey, x + pad, y + pad + off, key_fs, key_color);

    // Centered geometric icon
    let cx = x + w / 2;
    let cy = y + (h * 45) / 100 + off;
    draw_icon(d, cx, cy, scale, accent);

    // Bottom-centered short label
    let tw = d.measure_text(label, label_fs);
    d.draw_text(
        label,
        x + (w - tw) / 2,
        y + h - label_fs - pad + off,
        label_fs,
        if is_active { Color::YELLOW } else { Color::RAYWHITE },
    );
}

fn draw_actions(
    d: &mut RaylibDrawHandle,
    zone: Rectangle,
    scale: i32,
    hover: Option<usize>,
    pressed: Option<usize>,
    show_formations: bool,
    active_formation: Option<FormationKind>,
    show_anchor: bool,
    anchor_active: Option<AnchorActive>,
    upgrade_mg: Option<UpgradeButtonState>,
    show_rally: bool,
    rally_active: bool,
    producer_kind: Option<BuildingKind>,
    producer_ready: bool,
    producer_credits: u32,
    queued_counts: &[(UnitKind, usize)],
    show_extract: bool,
    show_dismount: bool,
    has_export_zone: bool,
    can_move: bool,
    can_attack: bool,
    attack_active: bool,
    attack_hold_progress: Option<f32>,
) {
    let buttons = action_button_rects(zone, scale);
    let slots = action_slots(
        show_formations,
        show_anchor,
        upgrade_mg.is_some(),
        show_rally,
        producer_kind,
        show_extract,
        show_dismount,
        can_move,
        can_attack,
    );

    for (i, (&rect, slot)) in buttons.iter().zip(slots.iter()).enumerate() {
        let Some(slot) = slot else {
            // Recessed empty command slot
            let (x, y, w, h) = (rect.x as i32, rect.y as i32, rect.width as i32, rect.height as i32);
            d.draw_rectangle(x, y, w, h, Color::new(20, 24, 32, 255));
            d.draw_rectangle_lines(x, y, w, h, Color::new(40, 46, 58, 255));
            continue;
        };

        let is_locked = match slot.action {
            UiAction::Upgrade(BuildingUpgrade::MachineGun) => {
                upgrade_mg == Some(UpgradeButtonState::Locked)
            }
            UiAction::ProduceUnit(kind) => !producer_ready || producer_credits < kind.def().cost,
            UiAction::Extract => !can_move || !has_export_zone,
            _ => false,
        };
        let queued = match slot.action {
            UiAction::ProduceUnit(kind) => queued_counts
                .iter()
                .find_map(|&(k, c)| (k == kind).then_some(c))
                .unwrap_or(0),
            _ => 0,
        };
        let is_active = match slot.action {
            UiAction::Attack => attack_active,
            UiAction::ToggleFormation(k) => active_formation == Some(k),
            UiAction::Anchor => anchor_active == Some(AnchorActive::Anchored),
            UiAction::Detach => anchor_active == Some(AnchorActive::Mobile),
            UiAction::Upgrade(BuildingUpgrade::MachineGun) => {
                matches!(upgrade_mg, Some(UpgradeButtonState::Installing | UpgradeButtonState::Installed))
            }
            UiAction::RallyPoint => rally_active,
            UiAction::ProduceUnit(_) => queued > 0,
            _ => false,
        };
        let accent = if is_locked {
            Color::new(92, 98, 110, 255)
        } else {
            slot.accent
        };
        draw_command_button(
            d,
            rect,
            scale,
            slot.hotkey,
            slot.label,
            accent,
            !is_locked && hover == Some(i),
            !is_locked && pressed == Some(i),
            is_active,
            |d, cx, cy, s, color| draw_action_icon(d, slot.action, cx, cy, s, color),
        );

        // Long-press charge bar on inactive ATK button while holding to re-enable auto-attack
        if slot.action == UiAction::Attack {
            if let Some(progress) = attack_hold_progress {
                let (x, y, w) = (rect.x as i32, rect.y as i32, rect.width as i32);
                let inner_w = (w - 2 * scale).max(1);
                let fill_w = ((inner_w as f32) * progress.clamp(0.0, 1.0)).round() as i32;
                let bar_h = (2 * scale).max(2);
                d.draw_rectangle(x + scale, y + scale, inner_w, bar_h, Color::new(16, 20, 28, 220));
                if fill_w > 0 {
                    d.draw_rectangle(x + scale, y + scale, fill_w, bar_h, slot.accent);
                }
            }
        }

        // Top-right cost badge (and bottom-right queue count when > 0) for unit production buttons
        if let UiAction::ProduceUnit(kind) = slot.action {
            let (x, y, w, h) =
                (rect.x as i32, rect.y as i32, rect.width as i32, rect.height as i32);
            let pad = 2 * scale;
            let fs = 4 * scale;
            let cost = kind.def().cost;
            let cost_text = format!("${cost}");
            let cw = d.measure_text(&cost_text, fs);
            let cost_color = if !producer_ready {
                Color::new(118, 124, 136, 255)
            } else if producer_credits >= cost {
                Color::new(248, 204, 68, 255)
            } else {
                Color::new(230, 92, 92, 255)
            };
            d.draw_text(&cost_text, x + w - cw - pad, y + pad, fs, cost_color);

            if queued > 0 {
                let q_text = format!("x{queued}");
                let qw = d.measure_text(&q_text, fs);
                let qx = x + w - qw - pad;
                let qy = y + h - fs - pad;
                d.draw_rectangle(qx - scale, qy - scale, qw + 2 * scale, fs + scale, Color::new(16, 20, 28, 220));
                d.draw_text(&q_text, qx, qy, fs, Color::YELLOW);
            }
        }
    }
}

fn draw_action_icon(
    d: &mut RaylibDrawHandle,
    action: UiAction,
    cx: i32,
    cy: i32,
    scale: i32,
    color: Color,
) {
    let r = 4 * scale;
    let t = scale.max(1);
    match action {
        UiAction::Move => {
            // Right-pointing arrow
            d.draw_rectangle(cx - r, cy - t / 2, r * 2, t, color);
            d.draw_line(cx + r, cy, cx + r / 2, cy - r / 2 - t, color);
            d.draw_line(cx + r, cy, cx + r / 2, cy + r / 2 + t, color);
        }
        UiAction::Attack | UiAction::CancelAttack | UiAction::EnableAutoAttack => {
            // Crosshair reticle
            d.draw_circle_lines(cx, cy, r as f32, color);
            d.draw_line(cx - r - t, cy, cx - r / 2, cy, color);
            d.draw_line(cx + r / 2, cy, cx + r + t, cy, color);
            d.draw_line(cx, cy - r - t, cx, cy - r / 2, color);
            d.draw_line(cx, cy + r / 2, cx, cy + r + t, color);
        }
        UiAction::Patrol => {
            // Opposing back-and-forth arrows
            let dy = 2 * scale;
            d.draw_rectangle(cx - r, cy - dy, r * 2, t, color);
            d.draw_line(cx + r, cy - dy, cx + r / 2, cy - dy - 2 * scale, color);
            d.draw_rectangle(cx - r, cy + dy, r * 2, t, color);
            d.draw_line(cx - r, cy + dy, cx - r / 2, cy + dy + 2 * scale, color);
        }
        UiAction::Anchor => {
            // Downward anchor: vertical shaft, crossbar, and planted bottom flukes
            d.draw_rectangle(cx - t / 2, cy - r, t, r * 2, color);
            d.draw_rectangle(cx - r / 2, cy - r / 2, r, t, color);
            d.draw_line(cx, cy + r, cx - r, cy + r / 3, color);
            d.draw_line(cx, cy + r, cx + r, cy + r / 3, color);
        }
        UiAction::Detach => {
            // Upward release arrow lifting off a ground bar
            d.draw_rectangle(cx - r, cy + r - t, r * 2, t, color);
            d.draw_rectangle(cx - t / 2, cy - r, t, (r * 3) / 2, color);
            d.draw_line(cx, cy - r, cx - r / 2, cy - r / 3, color);
            d.draw_line(cx, cy - r, cx + r / 2, cy - r / 3, color);
        }
        UiAction::ToggleFormation(kind) => {
            let dot = (2 * scale).max(2);
            let half = dot / 2;
            let draw_dot = |d: &mut RaylibDrawHandle, x: i32, y: i32| {
                d.draw_rectangle(x - half, y - half, dot, dot, color);
            };
            match kind {
                FormationKind::Line => {
                    // Horizontal row of 3 unit markers
                    draw_dot(d, cx - r, cy);
                    draw_dot(d, cx, cy);
                    draw_dot(d, cx + r, cy);
                }
                FormationKind::Wedge => {
                    // Forward-pointing V / chevron of 3 unit markers
                    let dy = (r * 3) / 4;
                    d.draw_line(cx, cy - dy, cx - r, cy + dy, color);
                    d.draw_line(cx, cy - dy, cx + r, cy + dy, color);
                    draw_dot(d, cx, cy - dy);
                    draw_dot(d, cx - r, cy + dy);
                    draw_dot(d, cx + r, cy + dy);
                }
                FormationKind::Column => {
                    // Vertical column of 3 unit markers
                    draw_dot(d, cx, cy - r);
                    draw_dot(d, cx, cy);
                    draw_dot(d, cx, cy + r);
                }
            }
        }
        UiAction::Build(kind) => draw_building_icon(d, kind, cx, cy, scale, color),
        UiAction::Upgrade(BuildingUpgrade::MachineGun) => {
            // Mounted heavy machine gun silhouette: receiver, long barrel, ammo box, tripod, muzzle bursts
            d.draw_rectangle(cx - r + t, cy - 2 * t, r, 3 * t, color);
            d.draw_rectangle(cx + t, cy - t, r, t, color);
            d.draw_rectangle(cx - r / 2, cy + t, 2 * t, 2 * t, color);
            // Tripod legs
            d.draw_line(cx - t, cy + t, cx - r + t, cy + r, color);
            d.draw_line(cx + t, cy + t, cx + r / 2, cy + r, color);
            // Muzzle burst dashes
            d.draw_rectangle(cx + r + t, cy - t, t, t, color);
            d.draw_line(cx + r, cy - 2 * t, cx + r + t, cy - 3 * t, color);
            d.draw_line(cx + r, cy + t, cx + r + t, cy + 2 * t, color);
        }
        UiAction::RallyPoint => {
            // Planted rally flag: ground base, vertical flagpole, and pennant waving right
            let pole_x = cx - r / 2;
            d.draw_rectangle(pole_x, cy - r, t, r * 2, color);
            d.draw_rectangle(pole_x - t, cy + r - t, 3 * t, t, color);
            d.draw_rectangle(pole_x + t, cy - r, r + t, r - t, color);
            d.draw_line(pole_x + t + r + t, cy - r, pole_x + t + r - t, cy - r / 2, color);
            d.draw_line(pole_x + t + r - t, cy - r / 2, pole_x + t + r + t, cy - t, color);
        }
        UiAction::ProduceUnit(kind) => match kind {
            UnitKind::Soldier => {
                // Infantry silhouette: helmet head, torso, and held rifle
                d.draw_circle(cx - t, cy - r + 2 * t, (t + t / 2) as f32, color);
                d.draw_rectangle(cx - 2 * t, cy - t, 3 * t, r, color);
                d.draw_line(cx - t, cy + r - t, cx - 2 * t, cy + r + t, color);
                d.draw_line(cx, cy + r - t, cx + t, cy + r + t, color);
                d.draw_line(cx, cy, cx + r, cy - 2 * t, color);
            }
            UnitKind::Scout => {
                // Fast forward double-chevron + recon eye dot
                d.draw_line(cx - r, cy - r / 2, cx - t, cy, color);
                d.draw_line(cx - r, cy + r / 2, cx - t, cy, color);
                d.draw_line(cx, cy - r / 2, cx + r - t, cy, color);
                d.draw_line(cx, cy + r / 2, cx + r - t, cy, color);
                d.draw_circle_lines(cx + t, cy - r / 2 - t, (t + 1) as f32, color);
            }
            UnitKind::LightTank => {
                // Compact tank hull + slim turret & barrel
                d.draw_rectangle(cx - r + t, cy + t, 2 * (r - t), 2 * t, color);
                d.draw_rectangle(cx - 2 * t, cy - t, 3 * t, 2 * t, color);
                d.draw_rectangle(cx + t, cy - t, r - t, t, color);
            }
            UnitKind::Transporter => {
                // Chunky 8x8 armored troop transporter: cab + long troop bay + 4 wheels
                d.draw_rectangle(cx - r, cy - 2 * t, 2 * r - t, 4 * t, color);
                d.draw_rectangle(cx + r - t, cy - t, 2 * t, 3 * t, color);
                for wx in [cx - r + t, cx - 2 * t, cx + t, cx + r - t] {
                    d.draw_circle(wx, cy + 3 * t, (t + 1) as f32, color);
                }
            }
            UnitKind::HeavyTank => {
                // Heavy wide armored hull + bulky turret + thick gun barrel
                d.draw_rectangle(cx - r - t, cy + t, 2 * r + 2 * t, 3 * t, color);
                d.draw_rectangle(cx - 3 * t, cy - 2 * t, 5 * t, 3 * t, color);
                d.draw_rectangle(cx + 2 * t, cy - 2 * t, r, 2 * t, color);
            }
            UnitKind::RocketLauncher => {
                // Chassis + angled multi-tube rocket pod + exhaust trails
                d.draw_rectangle(cx - r, cy + 2 * t, 2 * r, 2 * t, color);
                d.draw_line(cx - 2 * t, cy + t, cx + r - t, cy - r + t, color);
                d.draw_line(cx - 3 * t, cy, cx + r - 2 * t, cy - r, color);
                d.draw_line(cx - t, cy + 2 * t, cx + r, cy - r + 2 * t, color);
                d.draw_rectangle(cx + r - t, cy - r, t, t, color);
            }
            UnitKind::Artillery => {
                d.draw_rectangle(cx - r, cy + t, 2 * r, 2 * t, color);
                d.draw_line(cx - t, cy + t, cx + r, cy - r, color);
            }
        },
        UiAction::Extract => {
            // Bold geometric Dollar ($) emblem: centered vertical spine + symmetric S-bars
            let sx = cx - t / 2;
            let sy = cy - t / 2;
            let sw = 3 * t;
            let x_left = sx - sw;
            let w_bar = 2 * sw + t;
            let y_top = sy - 3 * t;
            let y_bot = sy + 3 * t;
            // Vertical center spine extending slightly past top and bottom bars
            d.draw_rectangle(sx, y_top - t, t, 9 * t, color);
            // Horizontal top, middle, and bottom bars of the S
            d.draw_rectangle(x_left, y_top, w_bar, t, color);
            d.draw_rectangle(x_left, sy, w_bar, t, color);
            d.draw_rectangle(x_left, y_bot, w_bar, t, color);
            // Upper-left and lower-right vertical connectors
            d.draw_rectangle(x_left, y_top, t, 4 * t, color);
            d.draw_rectangle(sx + sw, sy, t, 4 * t, color);
        }
        UiAction::Dismount => {
            // Vehicle bracket on the left + downward/outward exit arrow on the right
            d.draw_rectangle(cx - r, cy - r / 2, t, r + t, color);
            d.draw_rectangle(cx - r, cy - r / 2, r, t, color);
            d.draw_rectangle(cx - r, cy + r / 2, r, t, color);
            d.draw_rectangle(cx - t, cy - t / 2, r + t, t, color);
            d.draw_line(cx + r, cy, cx + r / 2, cy - r / 2, color);
            d.draw_line(cx + r, cy, cx + r / 2, cy + r / 2, color);
        }
        UiAction::SelectGroup { .. } => {}
    }
}

fn draw_building_icon(
    d: &mut RaylibDrawHandle,
    kind: BuildingKind,
    cx: i32,
    cy: i32,
    scale: i32,
    color: Color,
) {
    let r = 4 * scale;
    let t = scale.max(1);
    match kind {
        BuildingKind::Barracks => {
            // Pitched-roof barracks hall with centered doorway
            let eave_y = cy - r / 4;
            d.draw_line(cx, cy - r, cx - r, eave_y, color);
            d.draw_line(cx, cy - r, cx + r, eave_y, color);
            d.draw_rectangle_lines(cx - r + t, eave_y, 2 * (r - t), r + r / 4, color);
            d.draw_rectangle(cx - t, cy + r / 4, 2 * t, r - r / 4, color);
        }
        BuildingKind::Factory => {
            // Industrial hall with tall smokestack and sawtooth roofline
            let body_top = cy - t;
            d.draw_rectangle_lines(cx - r, body_top, 2 * r, r + t, color);
            d.draw_rectangle(cx + r / 2 - t / 2, cy - r, 2 * t, r, color);
            d.draw_line(cx - r, body_top, cx - r / 4, cy - r / 2, color);
            d.draw_line(cx - r / 4, cy - r / 2, cx - r / 4, body_top, color);
            d.draw_rectangle(cx - r / 2, cy + r / 4, r / 2, r - r / 4, color);
        }
        BuildingKind::Turret => {
            // Circular gun mount with angled cannon barrel pointing upper-right
            d.draw_circle_lines(cx - t, cy + t, (r - t) as f32, color);
            d.draw_rectangle(cx - 2 * t, cy, 2 * t, 2 * t, color);
            d.draw_line(cx - t, cy + t, cx + r, cy - r, color);
            d.draw_line(cx, cy + t, cx + r, cy - r + t, color);
        }
        BuildingKind::Wall => {
            // Crenellated fortification wall with 3 merlons and masonry course
            let wall_top = cy - r / 4;
            d.draw_rectangle_lines(cx - r, wall_top, 2 * r, r + r / 4, color);
            d.draw_rectangle(cx - r, cy + r / 4, 2 * r, t, color);
            let merlon_h = (r / 2).max(t);
            let merlon_y = wall_top - merlon_h;
            d.draw_rectangle(cx - r, merlon_y, 2 * t, merlon_h, color);
            d.draw_rectangle(cx - t, merlon_y, 2 * t, merlon_h, color);
            d.draw_rectangle(cx + r - 2 * t, merlon_y, 2 * t, merlon_h, color);
        }
        BuildingKind::Depot => {
            // Supply crate / storage bay with lid and center latch
            d.draw_rectangle(cx - r, cy - r + t, 2 * r, 2 * t, color);
            d.draw_rectangle_lines(cx - r + t, cy - r + 3 * t, 2 * (r - t), 2 * r - 4 * t, color);
            d.draw_rectangle(cx - t, cy - t, 2 * t, 2 * t, color);
        }
        BuildingKind::Radar => {
            // Grounded radar dish tilted upper-right with signal pings
            d.draw_rectangle(cx - r / 2, cy + r - t, r, t, color);
            d.draw_rectangle(cx - t, cy + r / 4, t, r - r / 4, color);
            d.draw_line(cx - r + t, cy - r / 2, cx + r / 4, cy + r / 2, color);
            d.draw_line(cx - r / 4, cy, cx + r / 4, cy - r / 2, color);
            d.draw_rectangle(cx + r / 2, cy - r + t, t, t, color);
            d.draw_rectangle(cx + r - t, cy - r / 2, t, t, color);
        }
        BuildingKind::ObservationTower => {
            // Elevated watch cabin with overhanging roof on a braced lattice tower
            let cab_w = (r * 3) / 2;
            let cab_h = (r * 3) / 4;
            let cab_top = cy - r + t;
            let cab_bot = cab_top + cab_h;
            d.draw_rectangle(cx - r, cy - r, 2 * r, t, color);
            d.draw_rectangle_lines(cx - cab_w / 2, cab_top, cab_w, cab_h, color);
            d.draw_rectangle(cx - r / 4, cab_top + t, (r / 2).max(t), t, color);
            d.draw_line(cx - r / 2, cab_bot, cx - (r * 3) / 4, cy + r, color);
            d.draw_line(cx + r / 2, cab_bot, cx + (r * 3) / 4, cy + r, color);
            d.draw_line(cx - r / 2, cab_bot, cx + (r * 3) / 4, cy + r - t, color);
            d.draw_line(cx + r / 2, cab_bot, cx - (r * 3) / 4, cy + r - t, color);
            d.draw_rectangle(cx - r, cy + r - t, 2 * r, t, color);
        }
    }
}

fn draw_hold_progress(d: &mut RaylibDrawHandle, origin: Vector2, scale: i32, progress: f32) {
    let cx = origin.x.round() as i32;
    let cy = origin.y.round() as i32;
    let r = (8 * scale) as f32;
    let segments = 24usize;
    let filled = ((progress.clamp(0.0, 1.0) * segments as f32).ceil() as usize).min(segments);

    d.draw_circle_lines(cx, cy, r, Color::new(70, 80, 96, 180));
    d.draw_rectangle(cx - scale / 2, cy - scale / 2, scale.max(1), scale.max(1), Color::YELLOW);

    for step in 0..filled {
        let a0 = -std::f32::consts::FRAC_PI_2
            + (step as f32 / segments as f32) * std::f32::consts::TAU;
        let a1 = -std::f32::consts::FRAC_PI_2
            + ((step + 1) as f32 / segments as f32) * std::f32::consts::TAU;
        for dr in 0..scale.max(1) {
            let rad = (r - dr as f32).max(1.0);
            let x0 = (origin.x + rad * a0.cos()).round() as i32;
            let y0 = (origin.y + rad * a0.sin()).round() as i32;
            let x1 = (origin.x + rad * a1.cos()).round() as i32;
            let y1 = (origin.y + rad * a1.sin()).round() as i32;
            d.draw_line(x0, y0, x1, y1, Color::YELLOW);
        }
    }
}

fn draw_build_menu(
    d: &mut RaylibDrawHandle,
    anchor: Vector2,
    layout: &BuildMenuLayout,
    hover: Option<usize>,
    pressed: Option<usize>,
) {
    let s = layout.scale;

    // Anchor marker at the clicked map point
    let ax = anchor.x.round() as i32;
    let ay = anchor.y.round() as i32;
    let tick = 3 * s;
    d.draw_circle_lines(ax, ay, (3 * s) as f32, Color::YELLOW);
    d.draw_line(ax - tick, ay, ax + tick, ay, Color::YELLOW);
    d.draw_line(ax, ay - tick, ax, ay + tick, Color::YELLOW);

    // Subtle drop shadow + dark panel matching the Context Window palette
    let (fx, fy, fw, fh) = (
        layout.frame.x as i32,
        layout.frame.y as i32,
        layout.frame.width as i32,
        layout.frame.height as i32,
    );
    d.draw_rectangle(fx + 2 * s, fy + 2 * s, fw, fh, Color::new(8, 10, 14, 150));
    d.draw_rectangle(fx, fy, fw, fh, Color::new(24, 28, 36, 250));
    d.draw_rectangle_lines(fx, fy, fw, fh, Color::new(70, 80, 96, 255));
    d.draw_rectangle(fx, fy, fw, s, Color::new(70, 80, 96, 255));

    // Header strip: shows "BUILD", or the hovered building's full name in yellow
    let (title, title_color) = match hover.and_then(|i| BUILD_SLOTS.get(i)) {
        Some(slot) => (slot.kind.name(), Color::YELLOW),
        None => ("BUILD", Color::RAYWHITE),
    };
    let header_w = layout.header.width as i32;
    let mut title_fs = 6 * s;
    if d.measure_text(title, title_fs) > header_w {
        title_fs = 5 * s;
    }
    if d.measure_text(title, title_fs) > header_w {
        title_fs = 4 * s;
    }
    let hx = layout.header.x as i32;
    let hy = layout.header.y as i32 + ((layout.header.height as i32 - title_fs) / 2).max(0);
    d.draw_text(title, hx, hy, title_fs, title_color);

    // Subtle divider line beneath the header
    let div_y = (layout.header.y + layout.header.height) as i32 + s;
    d.draw_rectangle(hx, div_y, header_w, s, Color::new(50, 58, 72, 255));

    // 3-column grid of Rectangle Buttons styled identically to Context Window Action Buttons
    for (i, &rect) in layout.buttons.iter().enumerate() {
        let Some(slot) = BUILD_SLOTS.get(i) else {
            // Recessed empty build slot matching empty Context Window command slots
            let (x, y, w, h) = (rect.x as i32, rect.y as i32, rect.width as i32, rect.height as i32);
            d.draw_rectangle(x, y, w, h, Color::new(20, 24, 32, 255));
            d.draw_rectangle_lines(x, y, w, h, Color::new(40, 46, 58, 255));
            continue;
        };
        draw_command_button(
            d,
            rect,
            s,
            slot.hotkey,
            slot.label,
            slot.accent,
            hover == Some(i),
            pressed == Some(i),
            false,
            |d, cx, cy, sc, color| draw_building_icon(d, slot.kind, cx, cy, sc, color),
        );
    }
}

fn draw_order_cursor(
    d: &mut RaylibDrawHandle,
    mouse: Vector2,
    scale: i32,
    order: PendingOrder,
    queuing: bool,
    build_valid: Option<bool>,
) {
    let (color, label): (Color, String) = match (order, queuing) {
        (PendingOrder::Move, false) => (Color::new(80, 210, 110, 255), "MOVE".to_string()),
        (PendingOrder::Move, true) => (Color::new(80, 210, 110, 255), "MOVE +QUEUE".to_string()),
        (PendingOrder::Attack, _) => (Color::new(230, 82, 82, 255), "ATTACK".to_string()),
        (PendingOrder::Build(kind), multi) => {
            let ok = build_valid.unwrap_or(false);
            let col = if ok {
                Color::new(80, 225, 110, 255)
            } else {
                Color::new(235, 78, 78, 255)
            };
            let name = kind.name().to_uppercase();
            let text = if !ok {
                format!("BLOCKED: {name}")
            } else if multi {
                format!("BUILD: {name} +MULTI")
            } else {
                format!("BUILD: {name}")
            };
            (col, text)
        }
        (PendingOrder::RallyPoint, _) => {
            (Color::new(72, 225, 168, 255), "COLLECTION POINT".to_string())
        }
    };
    let cx = mouse.x.round() as i32;
    let cy = mouse.y.round() as i32;
    let r = 6 * scale;
    let tick = 3 * scale;
    d.draw_circle_lines(cx, cy, r as f32, color);
    d.draw_line(cx - r - tick, cy, cx - r + tick / 2, cy, color);
    d.draw_line(cx + r - tick / 2, cy, cx + r + tick, cy, color);
    d.draw_line(cx, cy - r - tick, cx, cy - r + tick / 2, color);
    d.draw_line(cx, cy + r - tick / 2, cx, cy + r + tick, color);

    let fs = 5 * scale;
    let lx = cx + r + 3 * scale;
    let ly = cy - fs / 2;
    d.draw_text(&label, lx + scale, ly + scale, fs, Color::new(10, 12, 16, 200));
    d.draw_text(&label, lx, ly, fs, color);
}

fn hud_scale_for(win: Vector2) -> i32 {
    (win.y as i32 / REF_HEIGHT).max(1)
}

/// Top-right credits + cargo timer HUD rectangle (shared between hit-testing and drawing).
pub fn economy_hud_rect(win: Vector2, has_cargo: bool) -> Rectangle {
    let scale = hud_scale_for(win);
    let margin = 6 * scale;
    let pad_y = 4 * scale;
    let fs_main = 8 * scale;
    let fs_sub = 6 * scale;
    let row_gap = 3 * scale;
    let box_w = 96 * scale;
    let box_h = if has_cargo {
        pad_y * 2 + fs_main + row_gap + fs_sub
    } else {
        pad_y * 2 + fs_main
    };
    let x = (win.x as i32 - margin - box_w).max(margin);
    let y = margin;
    Rectangle::new(x as f32, y as f32, box_w as f32, box_h as f32)
}

/// Dropdown panel rendered directly beneath the top-right `$` HUD when clicked open.
pub fn export_contracts_rect(win: Vector2, has_cargo: bool, quote_count: usize) -> Rectangle {
    let scale = hud_scale_for(win);
    let hud = economy_hud_rect(win, has_cargo);
    let margin = 6 * scale;
    let pad_y = 5 * scale;
    let header_h = 6 * scale + 4 * scale;
    let row_h = 9 * scale;
    let footer_h = 6 * scale + 2 * scale;
    let box_w = 138 * scale;
    let box_h = pad_y * 2 + header_h + (quote_count as i32) * row_h + footer_h;
    let x = (win.x as i32 - margin - box_w).max(margin);
    let y = hud.y as i32 + hud.height as i32 + 2 * scale;
    Rectangle::new(x as f32, y as f32, box_w as f32, box_h as f32)
}

fn format_mm_ss(total_secs: u32) -> String {
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}

fn draw_economy_hud(
    d: &mut RaylibDrawHandle,
    win: Vector2,
    scale: i32,
    credits: u32,
    recent_payout: Option<u32>,
    cargo_status: Option<CargoHudStatus>,
    hovered: bool,
    open: bool,
) {
    let rect = economy_hud_rect(win, cargo_status.is_some());
    let (x, y, box_w, box_h) = (
        rect.x as i32,
        rect.y as i32,
        rect.width as i32,
        rect.height as i32,
    );
    let pad_x = 6 * scale;
    let pad_y = 4 * scale;
    let fs_main = 8 * scale;
    let fs_sub = 6 * scale;
    let row_gap = 3 * scale;

    let credits_text = format!("$ {credits}");
    let payout_text = recent_payout.map(|amt| format!("+{amt}"));
    let (cargo_text, cargo_color) = match cargo_status {
        Some(CargoHudStatus::Countdown(secs)) => (
            Some(format!("CARGO {}", format_mm_ss(secs))),
            Color::new(190, 202, 218, 255),
        ),
        Some(CargoHudStatus::Inbound(secs)) => (
            Some(format!("CARGO INBOUND {}", format_mm_ss(secs))),
            Color::new(248, 198, 52, 255),
        ),
        Some(CargoHudStatus::Pickup) => (
            Some("CARGO PICKUP".to_string()),
            Color::new(255, 232, 110, 255),
        ),
        None => (None, Color::WHITE),
    };

    let bg = if hovered || open {
        Color::new(32, 38, 50, 242)
    } else {
        Color::new(24, 28, 36, 232)
    };
    let border = if hovered || open {
        Color::new(248, 204, 68, 255)
    } else {
        Color::new(70, 80, 96, 255)
    };

    d.draw_rectangle(x, y, box_w, box_h, bg);
    d.draw_rectangle(x, y, box_w, scale, Color::new(245, 190, 44, 235));
    d.draw_rectangle_lines(x, y, box_w, box_h, border);

    let tx = x + pad_x;
    let ty = y + pad_y;
    let credits_w = d.measure_text(&credits_text, fs_main);
    d.draw_text(&credits_text, tx, ty, fs_main, Color::new(248, 204, 68, 255));
    if let Some(ref pt) = payout_text {
        d.draw_text(
            pt,
            tx + credits_w + 4 * scale,
            ty + (fs_main - fs_sub) / 2,
            fs_sub,
            Color::new(118, 240, 145, 255),
        );
    }

    // Subtle fold caret in the top-right corner of the credits row
    let cx = x + box_w - pad_x - 2 * scale;
    let cy = ty + fs_main / 2;
    let caret_col = if hovered || open {
        Color::new(248, 204, 68, 255)
    } else {
        Color::new(130, 144, 166, 220)
    };
    if open {
        d.draw_line(cx - 2 * scale, cy + scale, cx, cy - scale, caret_col);
        d.draw_line(cx, cy - scale, cx + 2 * scale, cy + scale, caret_col);
    } else {
        d.draw_line(cx - 2 * scale, cy - scale, cx, cy + scale, caret_col);
        d.draw_line(cx, cy + scale, cx + 2 * scale, cy - scale, caret_col);
    }

    if let Some(ref ct) = cargo_text {
        d.draw_text(ct, tx, ty + fs_main + row_gap, fs_sub, cargo_color);
    }
}

fn draw_export_contracts_dropdown(
    d: &mut RaylibDrawHandle,
    win: Vector2,
    scale: i32,
    has_cargo: bool,
    quotes: &[ExportContractQuote],
) {
    let rect = export_contracts_rect(win, has_cargo, quotes.len());
    let (x, y, w, h) = (
        rect.x as i32,
        rect.y as i32,
        rect.width as i32,
        rect.height as i32,
    );
    let pad_x = 6 * scale;
    let pad_y = 5 * scale;
    let fs_head = 6 * scale;
    let fs_row = 5 * scale;
    let row_h = 9 * scale;

    d.draw_rectangle(x + 2 * scale, y + 2 * scale, w, h, Color::new(8, 10, 14, 140));
    d.draw_rectangle(x, y, w, h, Color::new(24, 28, 36, 246));
    d.draw_rectangle(x, y, w, scale, Color::new(245, 190, 44, 235));
    d.draw_rectangle_lines(x, y, w, h, Color::new(70, 80, 96, 255));

    let tx = x + pad_x;
    let right_x = x + w - pad_x;
    let mut cy = y + pad_y;

    d.draw_text("EXPORT DEMAND", tx, cy, fs_head, Color::new(248, 204, 68, 255));
    let sub = "PRICE";
    let sw = d.measure_text(sub, fs_row);
    d.draw_text(
        sub,
        right_x - sw,
        cy + (fs_head - fs_row) / 2,
        fs_row,
        Color::new(140, 152, 172, 255),
    );
    cy += fs_head + 2 * scale;
    d.draw_rectangle(tx, cy, w - pad_x * 2, scale, Color::new(50, 58, 72, 255));
    cy += 2 * scale;

    for (idx, q) in quotes.iter().enumerate() {
        let desired = q.delta_pct >= 10;
        if desired {
            d.draw_rectangle(
                x + 2 * scale,
                cy,
                w - 4 * scale,
                row_h - scale,
                Color::new(42, 56, 46, 170),
            );
        } else if idx % 2 == 1 {
            d.draw_rectangle(
                x + 2 * scale,
                cy,
                w - 4 * scale,
                row_h - scale,
                Color::new(28, 33, 44, 140),
            );
        }

        let text_y = cy + (row_h - fs_row) / 2;
        let name_col = if desired {
            Color::new(255, 234, 130, 255)
        } else {
            Color::new(210, 218, 230, 255)
        };
        d.draw_text(q.kind.def().name, tx, text_y, fs_row, name_col);

        let (delta_text, delta_col) = if q.delta_pct > 0 {
            (format!("+{}%", q.delta_pct), Color::new(112, 236, 142, 255))
        } else if q.delta_pct < 0 {
            (format!("{}%", q.delta_pct), Color::new(235, 112, 102, 255))
        } else {
            ("0%".to_string(), Color::new(150, 162, 180, 255))
        };
        let dw = d.measure_text(&delta_text, fs_row);
        d.draw_text(&delta_text, right_x - dw, text_y, fs_row, delta_col);

        let price_text = format!("${}", q.price);
        let pw = d.measure_text(&price_text, fs_row);
        let price_col = if q.delta_pct >= 10 {
            Color::new(248, 204, 68, 255)
        } else if q.delta_pct <= -10 {
            Color::new(220, 138, 128, 255)
        } else {
            Color::RAYWHITE
        };
        let price_right = right_x - 24 * scale;
        d.draw_text(&price_text, price_right - pw, text_y, fs_row, price_col);

        cy += row_h;
    }

    cy += scale;
    d.draw_text(
        "Prices shift after each cargo pickup",
        tx,
        cy,
        4 * scale,
        Color::new(130, 142, 162, 255),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::portrait::{PORTRAIT_RES_MULTI, PORTRAIT_RES_SINGLE};
    use crate::sim::components::Position;
    use crate::sim::defs::UnitKind;

    #[test]
    fn stats_single_unit_shows_name_health_and_speed() {
        let mut w = World::new();
        let e = w.spawn_unit(UnitKind::HeavyTank, Position { x: -10.5, z: -8.5 }, 0);
        w.healths.get_mut(e).unwrap().current = 120;

        let groups = group_selection(&[e], &w);
        let stats = build_stats(&[e], &w, &groups, None);

        assert_eq!(stats.title, "Heavy Tank");
        assert_eq!(stats.accent, Some(0));
        assert!(!stats.hovered);
        assert_eq!(stats.health, Some((120, 360)));
        assert_eq!(
            stats.rows,
            vec![
                ("Speed", "1.6".to_string()),
                ("Damage", "120".to_string()),
                ("Reload", "6s".to_string()),
            ]
        );
        assert_eq!(stats.hint, None);
    }

    #[test]
    fn stats_omits_rows_for_missing_components() {
        let mut w = World::new();
        let e = w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0);
        w.healths.remove(e);
        w.speeds.remove(e);
        w.weapons.remove(e);

        let groups = group_selection(&[e], &w);
        let stats = build_stats(&[e], &w, &groups, None);

        assert_eq!(stats.title, "Scout");
        assert_eq!(stats.health, None);
        assert!(stats.rows.is_empty());
    }

    #[test]
    fn stats_multi_group_sums_hp_and_previews_hovered_group() {
        let mut w = World::new();
        let p = Position { x: -10.5, z: -8.5 };
        let s1 = w.spawn_unit(UnitKind::Scout, p, 0);
        let s2 = w.spawn_unit(UnitKind::Scout, p, 0);
        let h1 = w.spawn_unit(UnitKind::HeavyTank, p, 0);
        w.healths.get_mut(s1).unwrap().current = 40;

        let sel = [s1, s2, h1];
        let groups = group_selection(&sel, &w);

        // Unhovered: aggregate army stats
        let overview = build_stats(&sel, &w, &groups, None);
        assert_eq!(overview.title, "3 units");
        assert!(!overview.hovered);
        assert_eq!(overview.health, Some((40 + 60 + 360, 60 + 60 + 360)));
        assert_eq!(overview.rows, vec![("Types", "2".to_string())]);
        assert!(overview.hint.is_some());

        // Hovering the Scout portrait previews just the Scout group (unmounted Scouts have no weapon yet)
        let scout_preview = build_stats(&sel, &w, &groups, Some(groups[0]));
        assert_eq!(scout_preview.title, "Scout x2");
        assert!(scout_preview.hovered);
        assert_eq!(scout_preview.health, Some((40 + 60, 60 + 60)));
        assert_eq!(scout_preview.rows, vec![("Speed", "5.0".to_string())]);
    }

    #[test]
    fn hp_color_transitions_green_yellow_red() {
        let green = hp_color(100, 100);
        let yellow = hp_color(50, 100);
        let red = hp_color(20, 100);
        assert!(green.g > green.r, "high HP should be green");
        assert!(yellow.r > 200 && yellow.g > 150, "mid HP should be yellow");
        assert!(red.r > red.g, "low HP should be red");
        assert_eq!(hp_color(-10, 100), red);
    }

    #[test]
    fn zone_grows_after_four_groups_and_never_shrinks_tiles() {
        let side = 104.0;
        let (w4, _) = portrait_extent(side, 4, 1000.0);
        let (w5, _) = portrait_extent(side, 5, 1000.0);
        let (w8, _) = portrait_extent(side, 8, 1000.0);
        assert_eq!(w4, side); // continuous at the boundary
        assert!(w5 > w4 && w8 > w5);
        let t = portrait_tiles(Rectangle::new(0.0, 0.0, w8, side), 8);
        assert!(t.iter().all(|r| r.width == 52.0 && r.height == 52.0));
    }

    #[test]
    fn width_is_capped_and_reports_capacity() {
        let (w, cap) = portrait_extent(104.0, 40, 208.0); // room for 4 columns
        assert_eq!(cap, 8);
        assert!(w <= 208.0);
    }

    #[test]
    fn tiles_keep_their_slot_when_a_group_is_added() {
        let zone = Rectangle::new(0.0, 0.0, 104.0, 104.0);
        let four = portrait_tiles(zone, 4);
        let five = portrait_tiles(Rectangle::new(0.0, 0.0, 156.0, 104.0), 5);
        for i in 0..4 {
            assert_eq!((four[i].x, four[i].y), (five[i].x, five[i].y));
        }
    }

    #[test]
    fn overflow_tile_is_not_clickable_and_reduces_rendered_groups() {
        let win = Vector2::new(640.0, 360.0);
        let mut w = World::new();
        let p = Position { x: -10.5, z: -8.5 };
        // Spawn 20 distinct (kind, owner) groups (exceeds MAX_PORTRAIT_TILES = 16)
        let entities: Vec<Entity> = (0..20u8)
            .map(|owner| w.spawn_unit(UnitKind::Scout, p, owner))
            .collect();

        let mut ui = Ui::new();
        for _ in 0..60 {
            ui.update(1.0 / 60.0, &entities, &w, false, None);
        }

        let l = ui.layout(win);
        assert!(l.capacity <= MAX_PORTRAIT_TILES);
        assert_eq!(ui.rendered_portrait_groups(win).len(), l.capacity - 1);
        assert_eq!(ui.rendered_portrait_tiles(win).len(), l.capacity - 1);

        // Click on the last (+N) tile must do nothing
        let all_tiles = portrait_tiles(l.portrait, l.capacity);
        let overflow_tile = all_tiles.last().unwrap();
        let mut click = FrameInput {
            mouse_pos: Vector2::new(
                overflow_tile.x + overflow_tile.width * 0.5,
                overflow_tile.y + overflow_tile.height * 0.5,
            ),
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click), None);
        assert!(!click.left_pressed);
    }

    #[test]
    fn action_buttons_fit_inside_zone_without_overlap() {
        for (w, h) in [(640.0, 360.0), (1280.0, 720.0), (1920.0, 1080.0), (2560.0, 1440.0)] {
            let l = Layout::new(w, h, 1.0, 1);
            let btns = action_button_rects(l.actions, l.scale);
            for (i, a) in btns.iter().enumerate() {
                assert!(
                    a.x >= l.actions.x
                        && a.y >= l.actions.y
                        && a.x + a.width <= l.actions.x + l.actions.width
                        && a.y + a.height <= l.actions.y + l.actions.height,
                    "{w}x{h} button {i} outside actions zone"
                );
                assert_eq!(a.width, a.height, "{w}x{h} button {i} must be square");
                for (j, b) in btns.iter().enumerate().skip(i + 1) {
                    let separated = a.x + a.width <= b.x
                        || b.x + b.width <= a.x
                        || a.y + a.height <= b.y
                        || b.y + b.height <= a.y;
                    assert!(separated, "{w}x{h} buttons {i} and {j} overlap");
                }
            }
        }
    }

    #[test]
    fn handle_input_clicks_action_buttons_and_ignores_empty_slots_and_slide_out() {
        let win = Vector2::new(1280.0, 720.0);
        let mut w = World::new();
        let u = w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0);
        let gunner = w.spawn_unit(UnitKind::Soldier, Position { x: -10.5, z: -8.5 }, 0);
        w.weapons.get_mut(gunner).unwrap().auto_attack = false;
        assert!(w.mount_soldier_into_scout(gunner, u));

        let mut ui = Ui::new();
        for _ in 0..60 {
            ui.update(1.0 / 60.0, &[u], &w, false, None);
        }

        let l = ui.layout(win);
        let btns = action_button_rects(l.actions, l.scale);
        let center = |r: Rectangle| Vector2::new(r.x + r.width * 0.5, r.y + r.height * 0.5);

        let make_click = |pos: Vector2| FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        let make_release = |pos: Vector2| FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_released: true,
            ..FrameInput::default()
        };

        for (slot_idx, expected) in [
            (0, Some(UiAction::Move)),
            (2, Some(UiAction::Patrol)),
            (3, None), // empty slot
        ] {
            let mut input = make_click(center(btns[slot_idx]));
            assert_eq!(ui.handle_input(&mut input), expected, "slot {slot_idx}");
            assert!(!input.left_pressed, "panel must swallow press on slot {slot_idx}");
            assert_eq!(ui.hover_action, expected.map(|_| slot_idx));
            assert_eq!(ui.pressed_action, expected.map(|_| slot_idx));
        }

        // Inactive Attack button (mounted Scout on hold fire): press starts hold, short release triggers manual Attack
        let mut atk_press = make_click(center(btns[1]));
        assert_eq!(ui.handle_input(&mut atk_press), None, "slot 1 press starts hold");
        assert!(!atk_press.left_pressed, "panel must swallow press on slot 1");
        assert_eq!(ui.hover_action, Some(1));
        assert_eq!(ui.pressed_action, Some(1));
        let mut atk_release = make_release(center(btns[1]));
        assert_eq!(ui.handle_input(&mut atk_release), Some(UiAction::Attack), "slot 1 short release");

        // Sliding out: clicking Move must do nothing
        ui.update(1.0 / 60.0, &[], &w, false, None);
        let mut input = make_click(center(btns[0]));
        assert_eq!(ui.handle_input(&mut input), None);
        assert_eq!(ui.hover_action, None);
        assert!(!input.left_pressed);
    }

    #[test]
    fn action_hotkeys_trigger_only_when_units_are_selected() {
        let win = Vector2::new(1280.0, 720.0);
        let map_pos = Vector2::new(640.0, 200.0); // over the map, outside the panel
        let mut w = World::new();
        let u1 = w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0);
        let gunner = w.spawn_unit(UnitKind::Soldier, Position { x: -10.5, z: -8.5 }, 0);
        w.weapons.get_mut(gunner).unwrap().auto_attack = false;
        assert!(w.mount_soldier_into_scout(gunner, u1));
        let u2 = w.spawn_unit(UnitKind::LightTank, Position { x: -9.5, z: -8.5 }, 0);

        let key_input = |m: bool, a: bool, p: bool| FrameInput {
            mouse_pos: map_pos,
            window_size: win,
            action_move_pressed: m,
            action_move_down: m,
            action_attack_pressed: a,
            action_attack_down: a,
            action_patrol_pressed: p,
            action_patrol_down: p,
            ..FrameInput::default()
        };

        let mut ui = Ui::new();

        // Nothing selected: M, A, P do nothing
        for (m, a, p) in [(true, false, false), (false, true, false), (false, false, true)] {
            let mut input = key_input(m, a, p);
            assert_eq!(ui.handle_input(&mut input), None);
            assert_eq!(ui.pressed_action, None);
        }

        // Mounted Scout on hold-fire: M -> Move, P -> Patrol, short A tap -> Attack
        ui.update(1.0 / 60.0, &[u1], &w, false, None);
        for (m, a, p, expected, slot) in [
            (true, false, false, UiAction::Move, 0),
            (false, false, true, UiAction::Patrol, 2),
        ] {
            let mut input = key_input(m, a, p);
            assert_eq!(ui.handle_input(&mut input), Some(expected));
            assert_eq!(ui.pressed_action, Some(slot));
        }
        let mut a_down = key_input(false, true, false);
        assert_eq!(ui.handle_input(&mut a_down), None);
        assert_eq!(ui.pressed_action, Some(1));
        let mut a_up = key_input(false, false, false);
        assert_eq!(ui.handle_input(&mut a_up), Some(UiAction::Attack));

        // Group including MediumTank (auto-attack ON by default): A immediately disables via CancelAttack
        ui.update(1.0 / 60.0, &[u1, u2], &w, false, None);
        let mut input = key_input(false, true, false);
        assert_eq!(ui.handle_input(&mut input), Some(UiAction::CancelAttack));
        assert_eq!(ui.pressed_action, Some(1));

        // Selection emptied (panel sliding out): M, A, P immediately stop firing
        ui.update(1.0 / 60.0, &[], &w, false, None);
        for (m, a, p) in [(true, false, false), (false, true, false), (false, false, true)] {
            let mut input = key_input(m, a, p);
            assert_eq!(ui.handle_input(&mut input), None);
            assert_eq!(ui.pressed_action, None);
        }
    }

    #[test]
    fn tile_hit_finds_the_right_tile() {
        let tiles = [
            Rectangle::new(0.0, 0.0, 10.0, 20.0),
            Rectangle::new(10.0, 0.0, 10.0, 20.0),
        ];
        assert_eq!(tile_hit(&tiles, Vector2::new(5.0, 5.0)), Some(0));
        assert_eq!(tile_hit(&tiles, Vector2::new(10.0, 5.0)), Some(1)); // shared edge belongs to the right tile
        assert_eq!(tile_hit(&tiles, Vector2::new(25.0, 5.0)), None);
    }

    #[test]
    fn handle_input_clicks_tile_and_ignores_stale_slide_out() {
        let win = Vector2::new(1280.0, 720.0);
        let mut w = World::new();
        let p = Position { x: -10.5, z: -8.5 };
        let sel = [
            w.spawn_unit(UnitKind::Scout, p, 0),
            w.spawn_unit(UnitKind::Scout, p, 0),
            w.spawn_unit(UnitKind::Transporter, p, 0),
        ];

        let mut ui = Ui::new();
        for _ in 0..60 {
            ui.update(1.0 / 60.0, &sel, &w, false, None);
        }

        let tiles = ui.rendered_portrait_tiles(win);
        let tank_center = Vector2::new(
            tiles[1].x + tiles[1].width * 0.5,
            tiles[1].y + tiles[1].height * 0.5,
        );
        let mut click = FrameInput {
            mouse_pos: tank_center,
            window_size: win,
            scroll: 1.0,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(
            ui.handle_input(&mut click),
            Some(UiAction::SelectGroup {
                kind: EntityKind::Unit(UnitKind::Transporter),
                owner: 0,
                remove: false,
            })
        );
        assert_eq!(ui.hovered_group(), Some((EntityKind::Unit(UnitKind::Transporter), 0)));
        assert!(!click.left_pressed, "panel must swallow press");
        assert_eq!(click.scroll, 0.0);

        // Shift-click removes the group
        click.left_pressed = true;
        click.shift_down = true;
        assert_eq!(
            ui.handle_input(&mut click),
            Some(UiAction::SelectGroup {
                kind: EntityKind::Unit(UnitKind::Transporter),
                owner: 0,
                remove: true,
            })
        );

        // Once selection empties (sliding out), clicks on stale tiles must do nothing
        ui.update(1.0 / 60.0, &[], &w, false, None);
        click.left_pressed = true;
        click.shift_down = false;
        assert_eq!(ui.handle_input(&mut click), None);
        assert_eq!(ui.hovered_group(), None);
        assert!(!click.left_pressed, "visible sliding panel still swallows presses");
    }

    #[test]
    fn zones_fit_inside_the_panel_and_do_not_overlap() {
        for (w, h) in [(640.0, 360.0), (1280.0, 720.0), (1920.0, 1080.0), (2560.0, 1440.0)] {
            for groups in [0, 1, 2, 4, 5, 8, 20] {
                let l = Layout::new(w, h, 1.0, groups);
                let inside = |r: Rectangle| {
                    r.x >= l.panel.x
                        && r.y >= l.panel.y
                        && r.x + r.width <= l.panel.x + l.panel.width
                        && r.y + r.height <= l.panel.y + l.panel.height
                };
                assert!(inside(l.portrait) && inside(l.stats) && inside(l.actions), "{w}x{h} g={groups}");
                assert!(l.portrait.x + l.portrait.width <= l.stats.x, "{w}x{h} g={groups}");
                assert!(l.stats.x + l.stats.width <= l.actions.x, "{w}x{h} g={groups}");
                assert!(l.stats.width >= (MIN_STATS_W * l.scale) as f32, "{w}x{h} g={groups}");
                assert_eq!(l.panel.y + l.panel.height, h);
            }
        }
    }

    #[test]
    fn portrait_tiles_fit_without_overlap_and_preserve_integer_scale() {
        for (w, h) in [(640.0, 360.0), (1280.0, 720.0), (1920.0, 1080.0), (2560.0, 1440.0)] {
            for count in [1usize, 2, 3, 4, 5, 7, 8] {
                let l = Layout::new(w, h, 1.0, count);
                let zone = l.portrait;
                let shown = count.min(l.capacity);
                let tiles = portrait_tiles(zone, shown);
                assert_eq!(tiles.len(), shown, "{w}x{h} count={count}");

                let expected_res = if shown == 1 { PORTRAIT_RES_SINGLE } else { PORTRAIT_RES_MULTI };
                let expected_px = (expected_res * l.scale) as f32;

                for (i, a) in tiles.iter().enumerate() {
                    assert!(
                        a.x >= zone.x
                            && a.y >= zone.y
                            && a.x + a.width <= zone.x + zone.width
                            && a.y + a.height <= zone.y + zone.height,
                        "{w}x{h} count={count} tile {i} outside zone"
                    );
                    assert!(
                        a.width >= expected_px && a.height >= expected_px,
                        "{w}x{h} count={count} tile {i} ({}x{}) too small for {}x{} scale",
                        a.width,
                        a.height,
                        expected_res,
                        l.scale
                    );
                    for (j, b) in tiles.iter().enumerate().skip(i + 1) {
                        let separated = a.x + a.width <= b.x
                            || b.x + b.width <= a.x
                            || a.y + a.height <= b.y
                            || b.y + b.height <= a.y;
                        assert!(separated, "{w}x{h} count={count} tiles {i} and {j} overlap");
                    }
                }
            }
        }
    }

    #[test]
    fn group_selection_merges_and_sorts_deterministically() {
        let mut w = World::new();
        let p = Position { x: -10.5, z: -8.5 };
        let mut selected = Vec::new();
        // Add in mixed order: 3 Tanks (owner 0), 7 Scouts (owner 0), 1 Scout (owner 1)
        for _ in 0..3 {
            selected.push(w.spawn_unit(UnitKind::Transporter, p, 0));
        }
        selected.push(w.spawn_unit(UnitKind::Scout, p, 1));
        for _ in 0..7 {
            selected.push(w.spawn_unit(UnitKind::Scout, p, 0));
        }

        let groups = group_selection(&selected, &w);
        assert_eq!(
            groups,
            vec![
                PortraitGroup { kind: EntityKind::Unit(UnitKind::Scout), owner: 0, count: 7 },
                PortraitGroup { kind: EntityKind::Unit(UnitKind::Scout), owner: 1, count: 1 },
                PortraitGroup { kind: EntityKind::Unit(UnitKind::Transporter), owner: 0, count: 3 },
            ]
        );
    }

    #[test]
    fn group_selection_sorts_weakest_left_to_strongest_right() {
        let mut w = World::new();
        let p = Position { x: -10.5, z: -8.5 };
        // Deliberately scrambled spawn/selection order
        let sel = [
            w.spawn_unit(UnitKind::HeavyTank, p, 0),
            w.spawn_unit(UnitKind::LightTank, p, 0),
            w.spawn_unit(UnitKind::Scout, p, 0),
            w.spawn_unit(UnitKind::Transporter, p, 0),
            w.spawn_unit(UnitKind::Soldier, p, 0),
        ];

        let groups = group_selection(&sel, &w);
        let strengths: Vec<i32> = groups.iter().map(|g| g.kind.strength()).collect();
        assert!(strengths.windows(2).all(|pair| pair[0] <= pair[1]));

        let l = Layout::new(1280.0, 720.0, 1.0, groups.len());
        let tiles = portrait_tiles(l.portrait, groups.len());
        // Weakest (Scout) is in the leftmost column; strongest (HeavyTank) is in the rightmost column
        assert!(tiles.first().unwrap().x < tiles.last().unwrap().x);
        assert_eq!(groups.first().unwrap().kind, EntityKind::Unit(UnitKind::Scout));
        assert_eq!(groups.last().unwrap().kind, EntityKind::Unit(UnitKind::HeavyTank));
    }

    #[test]
    fn panel_hides_and_shows_with_selection() {
        let win = Vector2::new(1280.0, 720.0);
        let low = Vector2::new(640.0, 710.0); // inside the panel area when shown
        let mut w = World::new();
        let sel = [
            w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0),
            w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -6.5 }, 0),
        ];

        let mut ui = Ui::new();
        assert!(!ui.wants_mouse(low, win), "hidden panel must not block");

        // Stays completely hidden at startup with nothing selected
        for _ in 0..30 {
            ui.update(1.0 / 60.0, &[], &w, false, None);
            assert!(!ui.wants_mouse(low, win), "panel must not peek on startup");
        }

        for _ in 0..60 {
            ui.update(1.0 / 60.0, &sel, &w, false, None);
        }
        assert!(ui.wants_mouse(low, win));

        for _ in 0..120 {
            ui.update(1.0 / 60.0, &[], &w, false, None);
        }
        assert!(!ui.wants_mouse(low, win));
    }

    #[test]
    fn groups_and_stats_are_remembered_while_sliding_out() {
        let win = Vector2::new(1280.0, 720.0);
        let mut w = World::new();
        let p = Position { x: -10.5, z: -8.5 };
        let sel = [
            w.spawn_unit(UnitKind::Scout, p, 0),
            w.spawn_unit(UnitKind::Scout, p, 0),
            w.spawn_unit(UnitKind::Transporter, p, 0),
        ];

        let mut ui = Ui::new();
        assert!(ui.rendered_portrait_tiles(win).is_empty());

        for _ in 0..60 {
            ui.update(1.0 / 60.0, &sel, &w, false, None);
        }
        assert_eq!(ui.rendered_portrait_tiles(win).len(), 2);
        let before = ui.stats.clone();

        ui.update(1.0 / 60.0, &[], &w, false, None); // selection just emptied
        assert_eq!(ui.rendered_portrait_tiles(win).len(), 2);
        assert_eq!(ui.stats, before, "stats snapshot should stay frozen while sliding out");
    }

    #[test]
    fn pending_order_hides_panel_immediately_and_unblocks_mouse() {
        let win = Vector2::new(1280.0, 720.0);
        let low = Vector2::new(640.0, 710.0);
        let mut w = World::new();
        let u = w.spawn_unit(UnitKind::Scout, Position { x: -10.5, z: -8.5 }, 0);

        let mut ui = Ui::new();
        for _ in 0..60 {
            ui.update(1.0 / 60.0, &[u], &w, false, None);
        }
        assert!(ui.wants_mouse(low, win));

        // Arming Move immediately stops blocking clicks and starts sliding out on frame 1
        ui.update(1.0 / 60.0, &[u], &w, false, Some(PendingOrder::Move));
        assert!(!ui.wants_mouse(low, win), "bottom of screen must be clickable while targeting");
        assert!(ui.slide < 1.0, "panel should begin hiding immediately without HIDE_DELAY");

        for _ in 0..30 {
            ui.update(1.0 / 60.0, &[u], &w, false, Some(PendingOrder::Move));
        }
        assert!(!ui.is_visible());

        // Clearing pending order brings the panel back while unit stays selected
        for _ in 0..30 {
            ui.update(1.0 / 60.0, &[u], &w, false, None);
        }
        assert!(ui.is_visible());
        assert!(ui.wants_mouse(low, win));
    }

    #[test]
    fn formation_slots_appear_only_for_multi_unit_selection_and_track_active_state() {
        use crate::sim::{commands::Command, Sim};

        let win = Vector2::new(1280.0, 720.0);
        let mut sim = Sim::new();
        let units: Vec<Entity> = sim
            .world
            .owners
            .iter()
            .filter(|(_, o)| o.0 == 0)
            .map(|(e, _)| e)
            .take(4)
            .collect();
        let (a, b, c, d) = (units[0], units[1], units[2], units[3]);

        let mut ui = Ui::new();
        for _ in 0..60 {
            ui.update(1.0 / 60.0, &[a], &sim.world, false, None);
        }
        assert!(!ui.show_formations);
        assert_eq!(ui.active_formation, None);

        let l = ui.layout(win);
        let btns = action_button_rects(l.actions, l.scale);
        let center = |r: Rectangle| Vector2::new(r.x + r.width * 0.5, r.y + r.height * 0.5);
        let make_click = |pos: Vector2| FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };

        // Single unit: bottom 3 slots stay empty and unclickable
        for idx in 3..6 {
            let mut click = make_click(center(btns[idx]));
            assert_eq!(ui.handle_input(&mut click), None);
        }

        // Multiple units: bottom 3 slots show Line, Wedge, Column
        ui.update(1.0 / 60.0, &[a, b, c], &sim.world, false, None);
        assert!(ui.show_formations);
        assert_eq!(ui.active_formation, None);
        for (idx, expected) in [
            (3, Some(UiAction::ToggleFormation(FormationKind::Line))),
            (4, Some(UiAction::ToggleFormation(FormationKind::Wedge))),
            (5, Some(UiAction::ToggleFormation(FormationKind::Column))),
        ] {
            let mut click = make_click(center(btns[idx]));
            assert_eq!(ui.handle_input(&mut click), expected, "formation slot {idx}");
        }

        // Activating Wedge updates active_formation for full group AND any multi-unit subset
        sim.push_command(Command::SetFormation {
            units: vec![a, b, c],
            kind: FormationKind::Wedge,
        });
        sim.tick();

        ui.update(1.0 / 60.0, &[a, b, c], &sim.world, false, None);
        assert_eq!(ui.active_formation, Some(FormationKind::Wedge));
        assert!(ui.stats.rows.contains(&("Formation", "Wedge".to_string())));

        // Subset [a, b] still shows Wedge active
        ui.update(1.0 / 60.0, &[a, b], &sim.world, false, None);
        assert_eq!(ui.active_formation, Some(FormationKind::Wedge));

        // Mixed selection [a, d] where d has no formation shows no active formation
        ui.update(1.0 / 60.0, &[a, d], &sim.world, false, None);
        assert_eq!(ui.active_formation, None);

        // Deactivating Wedge on [a, b] clears active_formation for [a, b]
        sim.push_command(Command::ClearFormation { units: vec![a, b] });
        sim.tick();
        ui.update(1.0 / 60.0, &[a, b], &sim.world, false, None);
        assert_eq!(ui.active_formation, None);
    }

    #[test]
    fn artillery_shows_anchor_and_detach_action_slots_and_hotkeys() {
        use crate::sim::{commands::Command, Sim};

        let win = Vector2::new(1280.0, 720.0);
        let mut sim = Sim::new();
        let art = sim.world.spawn_unit(UnitKind::Artillery, Position { x: -12.5, z: -7.5 }, 0);
        let tank = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -8.5, z: -7.5 }, 0);

        let mut ui = Ui::new();
        for _ in 0..60 {
            ui.update(1.0 / 60.0, &[art], &sim.world, false, None);
        }
        assert!(ui.show_anchor);
        assert_eq!(ui.anchor_active, Some(AnchorActive::Mobile));
        assert!(ui.stats.rows.contains(&("Mode", "Mobile".to_string())));

        let l = ui.layout(win);
        let btns = action_button_rects(l.actions, l.scale);
        let center = |r: Rectangle| Vector2::new(r.x + r.width * 0.5, r.y + r.height * 0.5);
        let make_click = |pos: Vector2| FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };

        // Detached (Mobile): Movement Mode -> Move/Patrol available, Attack unavailable
        assert!(ui.can_move && !ui.can_attack);
        assert_eq!(ui.handle_input(&mut make_click(center(btns[0]))), Some(UiAction::Move));
        assert_eq!(ui.handle_input(&mut make_click(center(btns[1]))), None);
        assert_eq!(ui.handle_input(&mut make_click(center(btns[2]))), Some(UiAction::Patrol));
        // Slot 3 = Anchor, Slot 4 = Detach, Slot 5 = Empty
        assert_eq!(ui.handle_input(&mut make_click(center(btns[3]))), Some(UiAction::Anchor));
        assert_eq!(ui.handle_input(&mut make_click(center(btns[4]))), Some(UiAction::Detach));
        assert_eq!(ui.handle_input(&mut make_click(center(btns[5]))), None);

        // Hotkeys while detached: M works, A is ignored, E/R work
        let mut m_press = FrameInput { window_size: win, action_move_pressed: true, ..FrameInput::default() };
        let mut a_press = FrameInput { window_size: win, action_attack_pressed: true, ..FrameInput::default() };
        let mut e_press = FrameInput { window_size: win, action_anchor_pressed: true, ..FrameInput::default() };
        let mut r_press = FrameInput { window_size: win, action_detach_pressed: true, ..FrameInput::default() };
        assert_eq!(ui.handle_input(&mut m_press), Some(UiAction::Move));
        assert_eq!(ui.handle_input(&mut a_press), None);
        assert_eq!(ui.handle_input(&mut e_press), Some(UiAction::Anchor));
        assert_eq!(ui.handle_input(&mut r_press), Some(UiAction::Detach));

        // Anchoring (during 5s deploy): neither Move nor Attack is available; Detach still cancels
        sim.push_command(Command::Anchor { units: vec![art] });
        sim.tick();
        ui.update(1.0 / 60.0, &[art], &sim.world, false, None);
        assert_eq!(ui.anchor_active, Some(AnchorActive::Anchored));
        assert!(!ui.can_move && !ui.can_attack);
        assert_eq!(ui.handle_input(&mut make_click(center(btns[0]))), None);
        assert_eq!(ui.handle_input(&mut make_click(center(btns[1]))), None);
        assert_eq!(ui.handle_input(&mut m_press), None);
        assert_eq!(ui.handle_input(&mut a_press), None);
        assert_eq!(ui.handle_input(&mut make_click(center(btns[4]))), Some(UiAction::Detach));

        // Complete 5s anchor deploy -> Attacking Mode: Attack available (auto-attack OFF by default), Move/Patrol unavailable
        for _ in 0..99 {
            sim.tick();
        }
        ui.update(1.0 / 60.0, &[art], &sim.world, false, None);
        assert!(!ui.can_move && ui.can_attack && !ui.attack_active);
        assert_eq!(ui.handle_input(&mut make_click(center(btns[0]))), None);
        assert_eq!(ui.handle_input(&mut make_click(center(btns[1]))), None);
        let mut atk_release = FrameInput {
            mouse_pos: center(btns[1]),
            window_size: win,
            left_released: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut atk_release), Some(UiAction::Attack));
        assert_eq!(ui.handle_input(&mut make_click(center(btns[2]))), None);
        assert_eq!(ui.handle_input(&mut m_press), None);
        assert_eq!(ui.handle_input(&mut a_press), Some(UiAction::Attack));

        // Detaching (during 5s retract): neither Move nor Attack is available; DET is highlighted, ANC still works
        sim.push_command(Command::Detach { units: vec![art] });
        sim.tick();
        ui.update(1.0 / 60.0, &[art], &sim.world, false, None);
        assert_eq!(ui.anchor_active, Some(AnchorActive::Mobile));
        assert!(!ui.can_move && !ui.can_attack);
        assert!(ui.stats.rows.iter().any(|(k, v)| *k == "Mode" && v.starts_with("Detach ")));
        assert_eq!(ui.handle_input(&mut make_click(center(btns[0]))), None);
        assert_eq!(ui.handle_input(&mut make_click(center(btns[1]))), None);
        assert_eq!(ui.handle_input(&mut make_click(center(btns[3]))), Some(UiAction::Anchor));

        // Complete 5s detach -> back to Movement Mode
        for _ in 0..99 {
            sim.tick();
        }
        ui.update(1.0 / 60.0, &[art], &sim.world, false, None);
        assert!(ui.can_move && !ui.can_attack);
        assert!(ui.stats.rows.contains(&("Mode", "Mobile".to_string())));

        // Selecting a HeavyTank restores both Move & Attack and hides Anchor/Detach slots
        ui.update(1.0 / 60.0, &[tank], &sim.world, false, None);
        assert!(!ui.show_anchor && ui.can_move && ui.can_attack);
        assert_eq!(ui.handle_input(&mut e_press), None);
        assert_eq!(ui.handle_input(&mut make_click(center(btns[3]))), None);
    }

    #[test]
    fn attack_button_defaults_to_auto_attack_except_scout_and_artillery_and_supports_short_click_and_long_press() {
        use crate::sim::commands::Command;
        let win = Vector2::new(1280.0, 720.0);
        let mut sim = crate::sim::Sim::new();
        let tank = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -10.5, z: -8.5 }, 0);
        let scout = sim.world.spawn_unit(UnitKind::Scout, Position { x: -9.5, z: -6.5 }, 0);

        let mut ui = Ui::new();
        for _ in 0..60 {
            ui.update(1.0 / 60.0, &[tank], &sim.world, false, None);
        }

        let l = ui.layout(win);
        let btns = action_button_rects(l.actions, l.scale);
        let atk_center = Vector2::new(btns[1].x + btns[1].width * 0.5, btns[1].y + btns[1].height * 0.5);
        let make_press = |pos: Vector2| FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        let make_hold = |pos: Vector2| FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_down: true,
            ..FrameInput::default()
        };
        let make_release = |pos: Vector2| FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_released: true,
            ..FrameInput::default()
        };
        let mut a_tap = FrameInput {
            window_size: win,
            action_attack_pressed: true,
            ..FrameInput::default()
        };

        // 1. HeavyTank starts with auto-attack ENABLED: Attack button is active; clicking or pressing A disables it
        assert!(ui.attack_active && ui.auto_attack_active);
        assert_eq!(ui.handle_input_timed(0.016, &mut make_press(atk_center)), Some(UiAction::CancelAttack));
        assert_eq!(ui.handle_input_timed(0.016, &mut a_tap), Some(UiAction::CancelAttack));

        // 2. Apply disable -> button turns inactive
        sim.push_command(Command::CancelAttack { units: vec![tank] });
        sim.push_command(Command::SetAutoAttack { units: vec![tank], enabled: false });
        sim.tick();
        ui.update(1.0 / 60.0, &[tank], &sim.world, false, None);
        assert!(!ui.attack_active && !ui.auto_attack_active);

        // 3. Short click on inactive Attack button (release before LONG_PRESS_DURATION) -> manual Attack target mode
        assert_eq!(ui.handle_input_timed(0.016, &mut make_press(atk_center)), None);
        assert_eq!(ui.handle_input_timed(0.08, &mut make_hold(atk_center)), None);
        assert_eq!(ui.handle_input_timed(0.016, &mut make_release(atk_center)), Some(UiAction::Attack));

        // 4. Issuing manual AttackGround highlights button active; clicking cancels it back to inactive
        sim.push_command(Command::AttackGround {
            units: vec![tank],
            target: Position { x: -5.5, z: -8.5 },
        });
        sim.tick();
        ui.update(1.0 / 60.0, &[tank], &sim.world, false, None);
        assert!(ui.attack_active && !ui.auto_attack_active);
        assert_eq!(ui.handle_input_timed(0.016, &mut make_press(atk_center)), Some(UiAction::CancelAttack));
        sim.push_command(Command::CancelAttack { units: vec![tank] });
        sim.tick();
        ui.update(1.0 / 60.0, &[tank], &sim.world, false, None);
        assert!(!ui.attack_active);

        // 5. Long-pressing inactive Attack button shows charge indicator and re-enables auto-attack
        assert_eq!(ui.handle_input_timed(0.016, &mut make_press(atk_center)), None);
        assert!(ui.attack_hold_progress().is_none());
        assert_eq!(
            ui.handle_input_timed(LONG_PRESS_INDICATOR_DELAY + 0.05, &mut make_hold(atk_center)),
            None
        );
        let prog = ui.attack_hold_progress().expect("hold progress should be visible");
        assert!(prog > 0.0 && prog < 1.0);
        assert_eq!(
            ui.handle_input_timed(LONG_PRESS_DURATION, &mut make_hold(atk_center)),
            Some(UiAction::EnableAutoAttack)
        );
        assert!(ui.attack_hold_progress().is_none());
        // Releasing after long-press already fired does not trigger Attack
        assert_eq!(ui.handle_input_timed(0.016, &mut make_release(atk_center)), None);

        sim.push_command(Command::SetAutoAttack { units: vec![tank], enabled: true });
        sim.tick();
        ui.update(1.0 / 60.0, &[tank], &sim.world, false, None);
        assert!(ui.attack_active && ui.auto_attack_active);

        // 6. Unmounted Scout has no weapon (Attack hidden); once mounted on hold-fire, holding A re-enables auto-attack
        ui.update(1.0 / 60.0, &[scout], &sim.world, false, None);
        assert!(!ui.can_attack && !ui.attack_active && !ui.auto_attack_active);
        let gunner = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -9.5, z: -8.5 }, 0);
        sim.world.weapons.get_mut(gunner).unwrap().auto_attack = false;
        assert!(sim.world.mount_soldier_into_scout(gunner, scout));
        ui.update(1.0 / 60.0, &[scout], &sim.world, false, None);
        assert!(ui.can_attack && !ui.attack_active && !ui.auto_attack_active);
        let mut a_down_press = FrameInput {
            window_size: win,
            action_attack_pressed: true,
            action_attack_down: true,
            ..FrameInput::default()
        };
        let mut a_down_hold = FrameInput {
            window_size: win,
            action_attack_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input_timed(0.016, &mut a_down_press), None);
        assert_eq!(
            ui.handle_input_timed(LONG_PRESS_DURATION + 0.05, &mut a_down_hold),
            Some(UiAction::EnableAutoAttack)
        );
    }

    #[test]
    fn mounted_scout_shows_dismount_and_attack_buttons_and_unmounted_hides_them() {
        use crate::sim::{commands::Command, Sim};
        let win = Vector2::new(1280.0, 720.0);
        let mut sim = Sim::new();
        let all: Vec<Entity> = sim.world.positions.iter().map(|(e, _)| e).collect();
        for e in all {
            sim.world.despawn(e);
        }
        let scout = sim.world.spawn_unit(UnitKind::Scout, Position { x: -8.0, z: -8.0 }, 0);
        let soldier = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -8.0, z: -8.0 }, 0);

        let mut ui = Ui::new();
        for _ in 0..60 {
            ui.update(1.0 / 60.0, &[scout], &sim.world, false, None);
        }
        let l = ui.layout(win);
        let btns = action_button_rects(l.actions, l.scale);
        let center = |r: Rectangle| Vector2::new(r.x + r.width * 0.5, r.y + r.height * 0.5);
        let make_click = |pos: Vector2| FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };

        // 1. Unmounted Scout: no Attack (slot 1) and no Dismount (slot 7)
        assert!(!ui.can_attack);
        assert!(!ui.show_dismount);
        assert_eq!(ui.handle_input(&mut make_click(center(btns[7]))), None);
        let mut f_key = FrameInput {
            window_size: win,
            action_dismount_pressed: true,
            action_dismount_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut f_key), None);

        // 2. Mount Soldier -> Attack (slot 1) and Dismount (slot 7) both appear and respond to click & F
        assert!(sim.world.mount_soldier_into_scout(soldier, scout));
        ui.update(1.0 / 60.0, &[scout], &sim.world, false, None);
        assert!(ui.can_attack);
        assert!(ui.show_dismount);
        assert!(ui.stats.rows.iter().any(|(k, v)| *k == "Gunner" && v == "Mounted"));
        assert_eq!(ui.handle_input(&mut make_click(center(btns[7]))), Some(UiAction::Dismount));
        let mut f_key2 = FrameInput {
            window_size: win,
            action_dismount_pressed: true,
            action_dismount_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut f_key2), Some(UiAction::Dismount));
        assert_eq!(ui.pressed_action, Some(7));

        // 3. Apply DismountScout -> Dismount and Attack disappear cleanly again
        sim.push_command(Command::DismountScout { units: vec![scout] });
        sim.tick();
        ui.update(1.0 / 60.0, &[scout], &sim.world, false, None);
        assert!(!ui.can_attack);
        assert!(!ui.show_dismount);
    }

    #[test]
    fn build_menu_layout_matches_action_button_size_and_stays_in_bounds() {
        for (w, h) in [(640.0, 360.0), (1280.0, 720.0), (1920.0, 1080.0), (2560.0, 1440.0)] {
            let win = Vector2::new(w, h);
            let panel_layout = Layout::new(w, h, 1.0, 1);
            let action_btns = action_button_rects(panel_layout.actions, panel_layout.scale);
            let expected_btn = action_btns[0];

            for panel_top in [None, Some(panel_layout.panel.y)] {
                let max_y = panel_top.unwrap_or(h);
                let anchors = [
                    Vector2::new(0.0, 0.0),
                    Vector2::new(w * 0.5, h * 0.5),
                    Vector2::new(w - 1.0, 0.0),
                    Vector2::new(0.0, max_y - 1.0),
                    Vector2::new(w - 1.0, max_y - 1.0),
                ];
                for anchor in anchors {
                    let menu = BuildMenuLayout::new(anchor, win, panel_top);
                    assert_eq!(menu.scale, panel_layout.scale);
                    assert!(
                        menu.frame.x >= 0.0
                            && menu.frame.y >= 0.0
                            && menu.frame.x + menu.frame.width <= w
                            && menu.frame.y + menu.frame.height <= max_y,
                        "{w}x{h} anchor={anchor:?} frame outside bounds"
                    );
                    for (i, a) in menu.buttons.iter().enumerate() {
                        assert_eq!(a.width, expected_btn.width, "{w}x{h} btn {i} width mismatch");
                        assert_eq!(a.height, expected_btn.height, "{w}x{h} btn {i} height mismatch");
                        assert!(
                            a.x >= menu.grid.x
                                && a.y >= menu.grid.y
                                && a.x + a.width <= menu.grid.x + menu.grid.width
                                && a.y + a.height <= menu.grid.y + menu.grid.height,
                            "{w}x{h} btn {i} outside grid"
                        );
                        for (j, b) in menu.buttons.iter().enumerate().skip(i + 1) {
                            let separated = a.x + a.width <= b.x
                                || b.x + b.width <= a.x
                                || a.y + a.height <= b.y
                                || b.y + b.height <= a.y;
                            assert!(separated, "{w}x{h} buttons {i} and {j} overlap");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn long_press_on_map_opens_build_menu_after_threshold() {
        let win = Vector2::new(1280.0, 720.0);
        let pos = Vector2::new(500.0, 300.0);
        let ground = Vector3::new(3.5, 0.0, -2.0);
        let mut ui = Ui::new();

        // Initial press starts hold, indicator not shown yet
        let press = FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert!(!ui.update_map_hold(0.016, &press, Some(ground), false));
        assert!(!ui.is_build_menu_open());
        assert!(ui.map_hold_progress().is_none());

        // Hold past indicator delay, before open threshold
        let hold = FrameInput {
            mouse_pos: Vector2::new(pos.x + 2.0, pos.y - 2.0), // small jitter within DRAG_THRESHOLD
            window_size: win,
            left_down: true,
            ..FrameInput::default()
        };
        assert!(!ui.update_map_hold(LONG_PRESS_INDICATOR_DELAY + 0.05, &hold, None, false));
        let (origin, progress) = ui.map_hold_progress().expect("indicator should be visible");
        assert_eq!(origin, pos);
        assert!(progress > 0.0 && progress < 1.0);
        assert!(!ui.is_build_menu_open());

        // Hold past LONG_PRESS_DURATION -> opens build context menu
        assert!(ui.update_map_hold(LONG_PRESS_DURATION, &hold, None, false));
        assert!(ui.is_build_menu_open());
        assert!(ui.map_hold_progress().is_none());
        assert_eq!(ui.build_menu_world_pos(), Some(ground));

        // Releasing the left mouse button keeps the context menu open
        let mut release = FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_released: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut release), None);
        assert!(ui.is_build_menu_open());
    }

    #[test]
    fn short_click_drag_off_map_and_suppressed_do_not_open_build_menu() {
        let win = Vector2::new(1280.0, 720.0);
        let pos = Vector2::new(500.0, 300.0);
        let ground = Vector3::new(0.0, 0.0, 0.0);
        let mut ui = Ui::new();

        // 1. Short click released before threshold
        let press = FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        let hold = FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_down: true,
            ..FrameInput::default()
        };
        let release = FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_released: true,
            ..FrameInput::default()
        };
        assert!(!ui.update_map_hold(0.016, &press, Some(ground), false));
        assert!(!ui.update_map_hold(LONG_PRESS_DURATION * 0.5, &hold, None, false));
        assert!(!ui.update_map_hold(0.016, &release, None, false));
        assert!(!ui.is_build_menu_open());

        // 2. Dragging past DRAG_THRESHOLD cancels the hold even if held for a long time
        assert!(!ui.update_map_hold(0.016, &press, Some(ground), false));
        let dragged = FrameInput {
            mouse_pos: Vector2::new(pos.x + DRAG_THRESHOLD + 2.0, pos.y),
            window_size: win,
            left_down: true,
            ..FrameInput::default()
        };
        assert!(!ui.update_map_hold(1.0, &dragged, None, false));
        assert!(!ui.is_build_menu_open());
        assert!(ui.map_hold_progress().is_none());

        // 3. Pressing off-map (ground == None) never starts a hold
        assert!(!ui.update_map_hold(0.016, &press, None, false));
        assert!(!ui.update_map_hold(1.0, &hold, None, false));
        assert!(!ui.is_build_menu_open());

        // 4. Suppressed (e.g. pending order armed) never opens the build menu
        assert!(!ui.update_map_hold(0.016, &press, Some(ground), true));
        assert!(!ui.update_map_hold(1.0, &hold, None, true));
        assert!(!ui.is_build_menu_open());
    }

    #[test]
    fn build_menu_clicks_buildings_hotkeys_and_dismisses_cleanly() {
        let win = Vector2::new(1280.0, 720.0);
        let anchor = Vector2::new(500.0, 300.0);
        let ground = Vector3::new(1.0, 0.0, 1.0);
        let center = |r: Rectangle| Vector2::new(r.x + r.width * 0.5, r.y + r.height * 0.5);

        let open_menu = |ui: &mut Ui| {
            let press = FrameInput {
                mouse_pos: anchor,
                window_size: win,
                left_pressed: true,
                left_down: true,
                ..FrameInput::default()
            };
            let hold = FrameInput {
                mouse_pos: anchor,
                window_size: win,
                left_down: true,
                ..FrameInput::default()
            };
            ui.update_map_hold(0.016, &press, Some(ground), false);
            assert!(ui.update_map_hold(LONG_PRESS_DURATION + 0.05, &hold, None, false));
            let mut release = FrameInput {
                mouse_pos: anchor,
                window_size: win,
                left_released: true,
                ..FrameInput::default()
            };
            ui.handle_input(&mut release);
        };

        let mut ui = Ui::new();

        // Clicking every building rectangle button emits the right Build action and closes the menu
        for (idx, expected_kind) in BuildingKind::ALL.iter().copied().enumerate() {
            open_menu(&mut ui);
            let layout = ui.build_menu_layout(win).expect("menu open");
            let btn_pos = center(layout.buttons[idx]);
            assert!(ui.wants_mouse(btn_pos, win));

            // Hover first
            let mut hover = FrameInput {
                mouse_pos: btn_pos,
                window_size: win,
                scroll: 2.0,
                ..FrameInput::default()
            };
            assert_eq!(ui.handle_input(&mut hover), None);
            assert_eq!(hover.scroll, 0.0, "scroll over menu must be swallowed");
            assert_eq!(ui.build_menu.unwrap().hover, Some(idx));

            // Click button
            let mut click = FrameInput {
                mouse_pos: btn_pos,
                window_size: win,
                left_pressed: true,
                left_down: true,
                ..FrameInput::default()
            };
            assert_eq!(ui.handle_input(&mut click), Some(UiAction::Build(expected_kind)));
            assert!(!click.left_pressed, "clicking build button must swallow left_pressed");
            assert!(!ui.is_build_menu_open(), "clicking build button closes menu");
        }

        // Number hotkeys select buildings (Observation Tower is first on key 1) and close menu
        open_menu(&mut ui);
        let mut hk = FrameInput {
            mouse_pos: anchor,
            window_size: win,
            build_hotkey_pressed: Some(0),
            build_hotkey_down: Some(0),
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut hk), Some(UiAction::Build(BuildingKind::ObservationTower)));
        assert!(!ui.is_build_menu_open());

        // Clicking empty recessed slots or header keeps menu open and swallows left_pressed
        open_menu(&mut ui);
        let layout = ui.build_menu_layout(win).unwrap();
        for empty_idx in BUILD_SLOTS.len()..BUILD_MENU_SLOTS {
            let mut empty_click = FrameInput {
                mouse_pos: center(layout.buttons[empty_idx]),
                window_size: win,
                left_pressed: true,
                left_down: true,
                ..FrameInput::default()
            };
            assert_eq!(ui.handle_input(&mut empty_click), None);
            assert!(!empty_click.left_pressed);
            assert_eq!(ui.build_menu.unwrap().hover, None);
            assert!(ui.is_build_menu_open());
        }
        let mut header_click = FrameInput {
            mouse_pos: center(layout.header),
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut header_click), None);
        assert!(!header_click.left_pressed);
        assert!(ui.is_build_menu_open());

        // Left-clicking outside dismisses menu and swallows click
        let mut outside_left = FrameInput {
            mouse_pos: Vector2::new(10.0, 10.0),
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut outside_left), None);
        assert!(!outside_left.left_pressed);
        assert!(!ui.is_build_menu_open());

        // Right-clicking anywhere dismisses menu and swallows right_pressed
        open_menu(&mut ui);
        let mut right_click = FrameInput {
            mouse_pos: Vector2::new(10.0, 10.0),
            window_size: win,
            right_pressed: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut right_click), None);
        assert!(!right_click.right_pressed);
        assert!(!ui.is_build_menu_open());
    }

    #[test]
    fn selected_building_shows_construction_progress_and_hides_unit_actions() {
        use crate::sim::map::{terrain::TerrainKind, Map, TileCoord};

        let mut w = World::new();
        w.map = Map::from_tiles(16, 16, vec![TerrainKind::Grass; 256]);
        let tower = w
            .spawn_building(BuildingKind::ObservationTower, TileCoord { x: 4, z: 4 }, 0)
            .expect("tower spawns");

        let mut ui = Ui::new();
        ui.update(0.1, &[tower], &w, false, None);
        assert!(!ui.can_move && !ui.can_attack && !ui.show_formations);
        assert_eq!(ui.stats.title, "Observation Tower");
        assert!(ui.stats.rows.iter().any(|(k, v)| *k == "Build" && v.contains("60s")));

        // Complete construction -> shows Active + Vision
        w.construction.remove(tower);
        ui.update(0.1, &[tower], &w, false, None);
        assert!(ui.stats.rows.iter().any(|(k, v)| *k == "Status" && v == "Active"));
        assert!(ui.stats.rows.iter().any(|(k, v)| *k == "Vision" && v == "22"));
    }

    #[test]
    fn observation_tower_context_window_shows_machine_gun_upgrade_option() {
        use crate::sim::map::{terrain::TerrainKind, Map, TileCoord};

        let win = Vector2::new(1280.0, 720.0);
        let mut w = World::new();
        w.map = Map::from_tiles(20, 20, vec![TerrainKind::Grass; 400]);
        w.export_zones.clear();
        let tower = w
            .spawn_building(BuildingKind::ObservationTower, TileCoord { x: 4, z: 4 }, 0)
            .expect("tower spawns");

        let mut ui = Ui::new();
        for _ in 0..30 {
            ui.update(1.0 / 60.0, &[tower], &w, false, None);
        }

        // 1. While under initial construction: MG slot is visible but locked (not clickable)
        assert_eq!(ui.upgrade_mg, Some(UpgradeButtonState::Locked));
        let l = ui.layout(win);
        let buttons = action_button_rects(l.actions, l.scale);
        let mg_center = Vector2::new(
            buttons[3].x + buttons[3].width * 0.5,
            buttons[3].y + buttons[3].height * 0.5,
        );
        let mut click = FrameInput {
            mouse_pos: mg_center,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click), None);

        // 2. Once tower completes: MG button is available and clickable (or triggered via U hotkey)
        w.construction.remove(tower);
        ui.update(1.0 / 60.0, &[tower], &w, false, None);
        assert_eq!(ui.upgrade_mg, Some(UpgradeButtonState::Available));

        let mut click_ready = FrameInput {
            mouse_pos: mg_center,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(
            ui.handle_input(&mut click_ready),
            Some(UiAction::Upgrade(BuildingUpgrade::MachineGun))
        );

        let mut hk = FrameInput {
            window_size: win,
            action_upgrade_pressed: true,
            action_upgrade_down: true,
            ..FrameInput::default()
        };
        assert_eq!(
            ui.handle_input(&mut hk),
            Some(UiAction::Upgrade(BuildingUpgrade::MachineGun))
        );

        // 3. While installing: Installing state, stats show Upgrade progress, not re-clickable
        assert!(w.start_upgrade(tower, BuildingUpgrade::MachineGun));
        ui.update(1.0 / 60.0, &[tower], &w, false, None);
        assert_eq!(ui.upgrade_mg, Some(UpgradeButtonState::Installing));
        assert!(ui.stats.rows.iter().any(|(k, v)| *k == "Upgrade" && v.contains("MG")));
        let mut click_during = FrameInput {
            mouse_pos: mg_center,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click_during), None);

        // 4. Once installed: Installed state, Attack action enabled, stats show MG weapon
        for _ in 0..400 {
            crate::sim::systems::construction::update_construction(&mut w);
        }
        ui.update(1.0 / 60.0, &[tower], &w, false, None);
        assert_eq!(ui.upgrade_mg, Some(UpgradeButtonState::Installed));
        assert!(ui.can_attack && !ui.can_move);
        assert!(ui.stats.rows.iter().any(|(k, v)| *k == "Damage" && v == "12"));
        assert!(ui.stats.rows.iter().any(|(k, v)| *k == "Reload" && v == "0.25s"));
        assert!(ui.stats.rows.iter().any(|(k, v)| *k == "Upgrade" && v == "Machine Gun"));

        // 5. Other buildings (e.g. Barracks) do not show the MG upgrade option
        let barracks = w
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 10, z: 10 }, 0)
            .expect("barracks spawns");
        w.construction.remove(barracks);
        ui.update(1.0 / 60.0, &[barracks], &w, false, None);
        assert_eq!(ui.upgrade_mg, None);
    }

    #[test]
    fn turret_context_window_shows_attack_button_once_completed_and_toggles_cancel() {
        use crate::sim::commands::Command;
        use crate::sim::map::{terrain::TerrainKind, Map, TileCoord};

        let win = Vector2::new(1280.0, 720.0);
        let mut sim = crate::sim::Sim::new();
        let all: Vec<_> = sim.world.positions.iter().map(|(e, _)| e).collect();
        for e in all {
            sim.world.despawn(e);
        }
        sim.world.map = Map::from_tiles(20, 20, vec![TerrainKind::Grass; 400]);
        let turret = sim
            .world
            .spawn_building(BuildingKind::Turret, TileCoord { x: 8, z: 8 }, 0)
            .expect("turret spawns");
        let enemy = sim
            .world
            .spawn_unit(UnitKind::HeavyTank, Position { x: 4.5, z: -1.5 }, 1);

        let mut ui = Ui::new();
        for _ in 0..30 {
            ui.update(1.0 / 60.0, &[turret], &sim.world, false, None);
        }

        // 1. Under construction: no Attack button, no Damage/Reload rows yet, shows Build progress
        assert!(!ui.can_attack && !ui.can_move && !ui.show_formations);
        assert!(ui.stats.rows.iter().any(|(k, _)| *k == "Build"));
        assert!(!ui.stats.rows.iter().any(|(k, _)| *k == "Damage"));

        let l = ui.layout(win);
        let buttons = action_button_rects(l.actions, l.scale);
        let atk_center = Vector2::new(
            buttons[1].x + buttons[1].width * 0.5,
            buttons[1].y + buttons[1].height * 0.5,
        );
        let make_click = |pos: Vector2| FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut make_click(atk_center)), None);

        // 2. Once completed: Attack button is active (auto-attack ON); clicking disables it
        sim.world.construction.remove(turret);
        ui.update(1.0 / 60.0, &[turret], &sim.world, false, None);
        assert!(ui.can_attack && !ui.can_move && ui.attack_active && ui.auto_attack_active);
        let turret_wpn = BuildingKind::Turret.def().weapon.expect("turret weapon");
        assert!(ui.stats.rows.iter().any(|(k, v)| *k == "Damage" && *v == turret_wpn.damage.to_string()));
        assert!(ui.stats.rows.iter().any(|(k, _)| *k == "Reload"));

        assert_eq!(ui.handle_input(&mut make_click(atk_center)), Some(UiAction::CancelAttack));
        let mut a_press = FrameInput {
            window_size: win,
            action_attack_pressed: true,
            action_attack_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut a_press), Some(UiAction::CancelAttack));

        // After disabling auto-attack: short click or A tap arms manual Attack targeting
        sim.push_command(Command::SetAutoAttack { units: vec![turret], enabled: false });
        sim.tick();
        ui.update(1.0 / 60.0, &[turret], &sim.world, false, None);
        assert!(!ui.attack_active);
        assert_eq!(ui.handle_input(&mut make_click(atk_center)), None);
        let mut atk_release = FrameInput {
            mouse_pos: atk_center,
            window_size: win,
            left_released: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut atk_release), Some(UiAction::Attack));

        // 3. With a manual target assigned: Attack button highlights active and clicking cancels it
        sim.push_command(Command::AttackUnit { units: vec![turret], target: enemy });
        sim.tick();
        ui.update(1.0 / 60.0, &[turret], &sim.world, false, None);
        assert!(ui.attack_active);
        assert_eq!(ui.handle_input(&mut make_click(atk_center)), Some(UiAction::CancelAttack));
        assert_eq!(ui.handle_input(&mut a_press), Some(UiAction::CancelAttack));
    }

    #[test]
    fn barracks_and_factory_context_window_shows_collection_point_action() {
        use crate::sim::map::{terrain::TerrainKind, Map, TileCoord};

        let win = Vector2::new(1280.0, 720.0);
        let mut w = World::new();
        w.map = Map::from_tiles(24, 24, vec![TerrainKind::Grass; 24 * 24]);

        let barracks = w
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 4, z: 4 }, 0)
            .expect("barracks spawns");
        let factory = w
            .spawn_building(BuildingKind::Factory, TileCoord { x: 10, z: 4 }, 0)
            .expect("factory spawns");
        let radar = w
            .spawn_building(BuildingKind::Radar, TileCoord { x: 16, z: 4 }, 0)
            .expect("radar spawns");

        let mut ui = Ui::new();
        for _ in 0..30 {
            ui.update(1.0 / 60.0, &[barracks], &w, false, None);
        }

        // 1. Barracks shows Rally action in slot 0 (clickable + Y hotkey) and Rally: None stat
        assert!(ui.show_rally);
        assert!(!ui.rally_active);
        assert!(ui.stats.rows.iter().any(|(k, v)| *k == "Rally" && v == "None"));

        let l = ui.layout(win);
        let buttons = action_button_rects(l.actions, l.scale);
        let rly_center = Vector2::new(
            buttons[0].x + buttons[0].width * 0.5,
            buttons[0].y + buttons[0].height * 0.5,
        );
        let mut click = FrameInput {
            mouse_pos: rly_center,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click), Some(UiAction::RallyPoint));

        let mut hk = FrameInput {
            window_size: win,
            action_rally_pressed: true,
            action_rally_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut hk), Some(UiAction::RallyPoint));

        // 2. After setting a collection point, button marks active and stats show coordinates
        assert!(w.set_rally_point(barracks, Position { x: 3.5, z: -2.5 }));
        ui.update(1.0 / 60.0, &[barracks], &w, false, None);
        assert!(ui.show_rally && ui.rally_active);
        assert!(ui.stats.rows.iter().any(|(k, v)| *k == "Rally" && v != "None"));

        // 3. Factory alone and Barracks + Factory together both show the collection point action
        ui.update(1.0 / 60.0, &[factory], &w, false, None);
        assert!(ui.show_rally && !ui.rally_active);
        let mut click_fac = FrameInput {
            mouse_pos: rly_center,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click_fac), Some(UiAction::RallyPoint));

        ui.update(1.0 / 60.0, &[barracks, factory], &w, false, None);
        assert!(ui.show_rally && ui.rally_active);

        // 4. Non-production buildings (e.g. Radar) do NOT show the collection point button
        ui.update(1.0 / 60.0, &[radar], &w, false, None);
        assert!(!ui.show_rally);
        let mut click_radar = FrameInput {
            mouse_pos: rly_center,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click_radar), None);
    }

    #[test]
    fn rocket_launcher_ui_shows_rockets_empty_state_and_depot_refill() {
        use crate::sim::map::{terrain::TerrainKind, Map, TileCoord};
        use crate::sim::Sim;

        let win = Vector2::new(1280.0, 720.0);
        let mut sim = Sim::new();
        let all: Vec<Entity> = sim.world.positions.iter().map(|(e, _)| e).collect();
        for e in all {
            sim.world.despawn(e);
        }
        sim.world.map = Map::from_tiles(20, 20, vec![TerrainKind::Grass; 400]);
        sim.world.export_zones.clear();

        let depot = sim
            .world
            .spawn_building(BuildingKind::Depot, TileCoord { x: 8, z: 8 }, 0)
            .expect("depot spawns");
        sim.world.construction.remove(depot);
        let depot_pos = *sim.world.positions.get(depot).unwrap();

        let mlrs = sim.world.spawn_unit(
            UnitKind::RocketLauncher,
            Position { x: depot_pos.x + 8.0, z: depot_pos.z },
            0,
        );

        let mut ui = Ui::new();
        for _ in 0..60 {
            ui.update(1.0 / 60.0, &[mlrs], &sim.world, false, None);
        }

        // 1. Full RocketLauncher: shows 12 / 12 rockets and Attack is available
        assert!(ui.can_move && ui.can_attack);
        assert!(ui.stats.rows.contains(&("Rockets", "12 / 12".to_string())));

        // 2. Empty away from Depot: Attack disabled, shows Empty status & Depot hint
        sim.world.weapons.get_mut(mlrs).unwrap().ammo = Some(0);
        ui.update(1.0 / 60.0, &[mlrs], &sim.world, false, None);
        assert!(ui.can_move && !ui.can_attack);
        assert!(ui.stats.rows.contains(&("Rockets", "0 / 12 (Empty)".to_string())));
        assert_eq!(ui.stats.hint, Some("Empty - Refill at Depot"));

        let mut a_press = FrameInput {
            window_size: win,
            action_attack_pressed: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut a_press), None);

        // 3. Move next to completed Depot -> shows Refill status and hint, then restores Attack
        let near = Position { x: depot_pos.x + 2.0, z: depot_pos.z };
        sim.world.positions.insert(mlrs, near);
        sim.tick();
        ui.update(1.0 / 60.0, &[mlrs], &sim.world, false, None);
        assert!(ui.stats.rows.iter().any(|(k, v)| *k == "Rockets" && v.contains("(Refill)")));
        assert_eq!(ui.stats.hint, Some("Refilling at Depot..."));

        // 4. Selecting the completed Depot shows its Resupply range row
        ui.update(1.0 / 60.0, &[depot], &sim.world, false, None);
        assert!(ui.stats.rows.iter().any(|(k, _)| *k == "Resupply"));
    }

    #[test]
    fn armistice_zone_disables_attack_action_in_ui() {
        use crate::config::LOCAL_PLAYER;
        use crate::sim::Sim;

        let mut sim = Sim::new();
        let zone = *sim.world.export_zones.first().expect("default ExportZone exists");
        let tank = sim.world.spawn_unit(UnitKind::LightTank, zone.center, LOCAL_PLAYER);

        let mut ui = Ui::new();
        let win = Vector2::new(1280.0, 720.0);
        for _ in 0..60 {
            ui.update(1.0 / 60.0, &[tank], &sim.world, false, None);
        }

        // Inside Armistice / Export Zone: Move works, Attack button & hotkey are disabled
        assert!(ui.can_move && !ui.can_attack);
        let mut a_press = FrameInput {
            window_size: win,
            action_attack_pressed: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut a_press), None);

        // Moving outside Armistice Zone restores Attack action (LightTank has auto-attack ON by default)
        sim.world.positions.insert(
            tank,
            Position { x: zone.center.x - zone.armistice_radius - 2.0, z: zone.center.z },
        );
        ui.update(1.0 / 60.0, &[tank], &sim.world, false, None);
        assert!(ui.can_move && ui.can_attack && ui.attack_active);
        let mut a_press2 = FrameInput {
            window_size: win,
            action_attack_pressed: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut a_press2), Some(UiAction::CancelAttack));
    }

    #[test]
    fn economy_hud_tracks_credits_payout_and_cargo_helicopter_phases() {
        use crate::sim::export_zone::{
            HELICOPTER_INTERVAL_TICKS, HELICOPTER_LAUNCH_LEAD_TICKS,
        };
        use crate::sim::{Sim, STARTING_CREDITS};

        let mut sim = Sim::new();
        let zone = *sim.world.export_zones.first().expect("default ExportZone exists");
        sim.world.spawn_unit(UnitKind::Transporter, zone.center, LOCAL_PLAYER);

        let mut ui = Ui::new();
        ui.update(1.0 / 60.0, &[], &sim.world, false, None);
        assert_eq!(ui.local_credits, STARTING_CREDITS);
        assert_eq!(ui.recent_payout, None);
        assert_eq!(ui.cargo_status, Some(CargoHudStatus::Countdown(60)));

        // Advance to inbound launch
        let launch_tick = HELICOPTER_INTERVAL_TICKS - HELICOPTER_LAUNCH_LEAD_TICKS;
        for _ in 0..launch_tick {
            sim.tick();
        }
        ui.update(1.0 / 60.0, &[], &sim.world, false, None);
        assert!(matches!(ui.cargo_status, Some(CargoHudStatus::Inbound(_))));

        // Advance to pickup tick (1 minute)
        let expected_payout = sim.world.export_market.price_for(UnitKind::Transporter);
        for _ in launch_tick..HELICOPTER_INTERVAL_TICKS {
            sim.tick();
        }
        ui.update(1.0 / 60.0, &[], &sim.world, false, None);
        assert_eq!(ui.local_credits, STARTING_CREDITS + expected_payout);
        assert_eq!(ui.recent_payout, Some(expected_payout));
        assert_eq!(ui.cargo_status, Some(CargoHudStatus::Pickup));
    }

    #[test]
    fn clicking_credits_hud_toggles_export_contracts_dropdown_and_swallows_clicks() {
        use crate::sim::Sim;

        let win = Vector2::new(1280.0, 720.0);
        let sim = Sim::new();
        let mut ui = Ui::new();
        ui.update(1.0 / 60.0, &[], &sim.world, false, None);

        // Closed by default to keep UI minimal, but quotes are synced
        assert!(!ui.contracts_open);
        assert_eq!(ui.export_quotes.len(), UnitKind::ALL.len());

        let hud = economy_hud_rect(win, true);
        let hud_center = Vector2::new(hud.x + hud.width * 0.5, hud.y + hud.height * 0.5);
        assert!(ui.wants_mouse(hud_center, win));

        // 1. Clicking top-right $ HUD opens Export Contracts dropdown and swallows the click
        let mut click_open = FrameInput {
            mouse_pos: hud_center,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click_open), None);
        assert!(ui.contracts_open);
        assert!(!click_open.left_pressed, "HUD click must be swallowed");

        // 2. Dropdown rect claims mouse and swallows clicks inside it
        let drop = export_contracts_rect(win, true, ui.export_quotes.len());
        let drop_center = Vector2::new(drop.x + drop.width * 0.5, drop.y + drop.height * 0.5);
        assert!(ui.wants_mouse(drop_center, win));
        let mut click_inside = FrameInput {
            mouse_pos: drop_center,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click_inside), None);
        assert!(ui.contracts_open);
        assert!(!click_inside.left_pressed);

        // 3. Clicking top-right $ HUD again closes it
        let mut click_close = FrameInput {
            mouse_pos: hud_center,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click_close), None);
        assert!(!ui.contracts_open);
        assert!(!ui.wants_mouse(drop_center, win));

        // 4. Re-open and verify Escape closes it cleanly
        let mut click_reopen = FrameInput {
            mouse_pos: hud_center,
            window_size: win,
            left_pressed: true,
            ..FrameInput::default()
        };
        ui.handle_input(&mut click_reopen);
        assert!(ui.contracts_open);
        let mut esc = FrameInput {
            mouse_pos: Vector2::new(640.0, 360.0),
            window_size: win,
            escape_pressed: true,
            ..FrameInput::default()
        };
        ui.handle_input(&mut esc);
        assert!(!ui.contracts_open);
        assert!(!esc.escape_pressed);
    }

    #[test]
    fn barracks_and_factory_context_window_shows_unit_production_options() {
        use crate::sim::map::{terrain::TerrainKind, Map, TileCoord};

        let win = Vector2::new(1280.0, 720.0);
        let mut w = World::new();
        w.map = Map::from_tiles(24, 24, vec![TerrainKind::Grass; 24 * 24]);
        w.export_zones.clear();
        w.add_credits(LOCAL_PLAYER, 1000);

        let barracks = w
            .spawn_building(BuildingKind::Barracks, TileCoord { x: 4, z: 4 }, LOCAL_PLAYER)
            .expect("barracks spawns");
        let factory = w
            .spawn_building(BuildingKind::Factory, TileCoord { x: 10, z: 4 }, LOCAL_PLAYER)
            .expect("factory spawns");

        let mut ui = Ui::new();
        for _ in 0..30 {
            ui.update(1.0 / 60.0, &[barracks], &w, false, None);
        }

        // 1. Unfinished Barracks shows its production slots locked (clicking/hotkeys blocked)
        assert_eq!(ui.producer_kind, Some(BuildingKind::Barracks));
        assert!(!ui.producer_ready);
        let l = ui.layout(win);
        let buttons = action_button_rects(l.actions, l.scale);
        let center_of = |r: Rectangle| Vector2::new(r.x + r.width * 0.5, r.y + r.height * 0.5);
        let mut click_locked = FrameInput {
            mouse_pos: center_of(buttons[1]),
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click_locked), None);

        // 2. Completed Barracks exposes Soldier (slot 1 / key 1) and Scout (slot 2 / key 2)
        w.construction.remove(barracks);
        ui.update(1.0 / 60.0, &[barracks], &w, false, None);
        assert!(ui.producer_ready);

        for (slot_idx, expected_unit) in [(1, UnitKind::Soldier), (2, UnitKind::Scout)] {
            let mut click = FrameInput {
                mouse_pos: center_of(buttons[slot_idx]),
                window_size: win,
                left_pressed: true,
                left_down: true,
                ..FrameInput::default()
            };
            assert_eq!(ui.handle_input(&mut click), Some(UiAction::ProduceUnit(expected_unit)));

            let mut hk = FrameInput {
                window_size: win,
                build_hotkey_pressed: Some(slot_idx - 1),
                build_hotkey_down: Some(slot_idx - 1),
                ..FrameInput::default()
            };
            assert_eq!(ui.handle_input(&mut hk), Some(UiAction::ProduceUnit(expected_unit)));
        }

        // 3. Completed Factory exposes LightTank (1), MediumTank (2), HeavyTank (3), RocketLauncher (4)
        w.construction.remove(factory);
        ui.update(1.0 / 60.0, &[factory], &w, false, None);
        assert_eq!(ui.producer_kind, Some(BuildingKind::Factory));
        assert!(ui.producer_ready);

        let l_fac = ui.layout(win);
        let fac_buttons = action_button_rects(l_fac.actions, l_fac.scale);
        for (slot_idx, expected_unit) in [
            (1, UnitKind::LightTank),
            (2, UnitKind::Transporter),
            (3, UnitKind::HeavyTank),
            (4, UnitKind::RocketLauncher),
        ] {
            let mut click = FrameInput {
                mouse_pos: center_of(fac_buttons[slot_idx]),
                window_size: win,
                left_pressed: true,
                left_down: true,
                ..FrameInput::default()
            };
            assert_eq!(ui.handle_input(&mut click), Some(UiAction::ProduceUnit(expected_unit)));
        }

        // 4. Insufficient credits disables unaffordable Heavy Tank while keeping Light Tank clickable
        w.credits.insert(LOCAL_PLAYER, UnitKind::LightTank.def().cost);
        ui.update(1.0 / 60.0, &[factory], &w, false, None);
        let mut click_heavy = FrameInput {
            mouse_pos: center_of(fac_buttons[3]),
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click_heavy), None);
        let mut click_light = FrameInput {
            mouse_pos: center_of(fac_buttons[1]),
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click_light), Some(UiAction::ProduceUnit(UnitKind::LightTank)));
    }

    #[test]
    fn dollar_extract_action_button_shows_for_all_units_and_not_structures() {
        use crate::sim::export_zone::ExportZone;
        use crate::sim::map::{terrain::TerrainKind, Map, TileCoord};

        let win = Vector2::new(1280.0, 720.0);
        let mut w = World::new();
        w.map = Map::from_tiles(24, 24, vec![TerrainKind::Grass; 24 * 24]);
        w.export_zones = vec![ExportZone::new(Position { x: 0.0, z: 0.0 }, 3.0, 7.5)];

        let mut ui = Ui::new();
        let center_of = |r: Rectangle| Vector2::new(r.x + r.width * 0.5, r.y + r.height * 0.5);

        // 1. Every unit kind exposes the clickable Dollar ($) Extract button in slot 6 + G hotkey
        for &kind in &UnitKind::ALL {
            let u = w.spawn_unit(kind, Position { x: -8.0, z: 0.0 }, LOCAL_PLAYER);
            for _ in 0..30 {
                ui.update(1.0 / 60.0, &[u], &w, false, None);
            }
            assert!(ui.show_extract, "{kind:?} should show Dollar Extract button");
            let l = ui.layout(win);
            let btns = action_button_rects(l.actions, l.scale);
            let mut click = FrameInput {
                mouse_pos: center_of(btns[6]),
                window_size: win,
                left_pressed: true,
                left_down: true,
                ..FrameInput::default()
            };
            assert_eq!(ui.handle_input(&mut click), Some(UiAction::Extract), "{kind:?} click");

            let mut hk = FrameInput {
                window_size: win,
                action_extract_pressed: true,
                action_extract_down: true,
                ..FrameInput::default()
            };
            assert_eq!(ui.handle_input(&mut hk), Some(UiAction::Extract), "{kind:?} hotkey");
            w.despawn(u);
        }

        // 2. Multi-unit selection shows BOTH Formations (slots 3..=5) AND Extract (slot 6)
        let u1 = w.spawn_unit(UnitKind::LightTank, Position { x: -8.0, z: 0.0 }, LOCAL_PLAYER);
        let u2 = w.spawn_unit(UnitKind::Soldier, Position { x: -6.0, z: 0.0 }, LOCAL_PLAYER);
        ui.update(1.0 / 60.0, &[u1, u2], &w, false, None);
        assert!(ui.show_formations && ui.show_extract);
        let l = ui.layout(win);
        let btns = action_button_rects(l.actions, l.scale);
        let mut click_form = FrameInput {
            mouse_pos: center_of(btns[3]),
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(
            ui.handle_input(&mut click_form),
            Some(UiAction::ToggleFormation(FormationKind::Line))
        );
        let mut click_ext = FrameInput {
            mouse_pos: center_of(btns[6]),
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click_ext), Some(UiAction::Extract));

        // 3. Anchored Artillery shows the Dollar button locked (non-clickable until detached)
        let art = w.spawn_unit(UnitKind::Artillery, Position { x: -8.0, z: 2.0 }, LOCAL_PLAYER);
        w.anchors.get_mut(art).unwrap().phase = AnchorPhase::Anchored;
        ui.update(1.0 / 60.0, &[art], &w, false, None);
        assert!(ui.show_extract && !ui.can_move);
        let mut click_locked = FrameInput {
            mouse_pos: center_of(btns[6]),
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut click_locked), None);

        // 4. Structures NEVER show or trigger the Dollar Extract button
        for bkind in [
            BuildingKind::Barracks,
            BuildingKind::Factory,
            BuildingKind::ObservationTower,
            BuildingKind::Turret,
            BuildingKind::Wall,
            BuildingKind::Depot,
            BuildingKind::Radar,
        ] {
            let b = w
                .spawn_building(bkind, TileCoord { x: 1, z: 1 }, LOCAL_PLAYER)
                .expect("building spawns");
            w.construction.remove(b);
            ui.update(1.0 / 60.0, &[b], &w, false, None);
            assert!(!ui.show_extract, "{bkind:?} must not show Dollar Extract button");
            let mut click_b = FrameInput {
                mouse_pos: center_of(btns[6]),
                window_size: win,
                left_pressed: true,
                left_down: true,
                ..FrameInput::default()
            };
            assert_eq!(ui.handle_input(&mut click_b), None, "{bkind:?} click slot 6");
            let mut hk_b = FrameInput {
                window_size: win,
                action_extract_pressed: true,
                ..FrameInput::default()
            };
            assert_eq!(ui.handle_input(&mut hk_b), None, "{bkind:?} G hotkey");
            w.despawn(b);
        }
    }

    #[test]
    fn transporter_ui_shows_cargo_count_and_dismount_unloads_soldiers() {
        use crate::sim::commands::Command;
        use crate::sim::Sim;

        let win = Vector2::new(1280.0, 720.0);
        let mut sim = Sim::new();
        let all: Vec<Entity> = sim.world.positions.iter().map(|(e, _)| e).collect();
        for e in all {
            sim.world.despawn(e);
        }

        let tp = sim.world.spawn_unit(UnitKind::Transporter, Position { x: -8.0, z: -8.0 }, 0);
        let s1 = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -8.0, z: -8.0 }, 0);
        let s2 = sim.world.spawn_unit(UnitKind::Soldier, Position { x: -8.0, z: -8.0 }, 0);

        let mut ui = Ui::new();
        for _ in 0..60 {
            ui.update(1.0 / 60.0, &[tp], &sim.world, false, None);
        }
        assert!(!ui.show_dismount, "empty Transporter hides Unload/Dismount");
        assert!(!ui.can_attack, "unarmed Transporter cannot attack");
        assert!(
            ui.stats.rows.iter().any(|(k, v)| *k == "Cargo" && v == "0 / 12"),
            "empty Transporter should display Cargo 0 / 12, got {:?}",
            ui.stats.rows
        );
        assert_eq!(ui.stats.hint, Some("Right-click with Soldiers to board"));

        // Board 2 Soldiers -> Cargo shows 2 / 12 and Dismount/Unload button activates
        assert!(sim.world.board_soldier_into_transport(s1, tp));
        assert!(sim.world.board_soldier_into_transport(s2, tp));
        ui.update(1.0 / 60.0, &[tp], &sim.world, false, None);
        assert!(ui.show_dismount, "loaded Transporter shows Unload/Dismount");
        assert!(
            ui.stats.rows.iter().any(|(k, v)| *k == "Cargo" && v == "2 / 12"),
            "loaded Transporter should display Cargo 2 / 12, got {:?}",
            ui.stats.rows
        );

        // Press F hotkey -> triggers UiAction::Dismount
        let mut hk = FrameInput {
            window_size: win,
            action_dismount_pressed: true,
            ..FrameInput::default()
        };
        assert_eq!(ui.handle_input(&mut hk), Some(UiAction::Dismount));

        // Execute DismountScout -> unloads both Soldiers and hides Dismount button
        sim.push_command(Command::DismountScout { units: vec![tp] });
        sim.tick();
        ui.update(1.0 / 60.0, &[tp], &sim.world, false, None);
        assert!(!ui.show_dismount);
        assert!(
            ui.stats.rows.iter().any(|(k, v)| *k == "Cargo" && v == "0 / 12"),
            "unloaded Transporter should return to Cargo 0 / 12"
        );
    }
}

