use sola_raylib::prelude::*;

use crate::config::TICK_DURATION;
use crate::input::FrameInput;
use crate::render::units::owner_color_by_id;
use crate::sim::{
    components::AnchorPhase,
    defs::UnitKind,
    ecs::Entity,
    formation::{selection_formation, FormationKind},
    World,
};

const PANEL_FRACTION: f32 = 0.18; // share of window height
const REF_HEIGHT: i32 = 360;      // one UI scale step per 360 px of window height
const SLIDE_SPEED: f32 = 5.0;     // full travel per second (0.2 s)
const HIDE_DELAY: f32 = 0.15;     // seconds with nothing selected before it hides
const MIN_STATS_W: i32 = 80;      // minimum stats column width in UI-scale units
pub const MAX_PORTRAIT_TILES: usize = 16;

/// A distinct `(kind, owner)` bucket derived from the current selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortraitGroup {
    pub kind: UnitKind,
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
    SelectGroup { kind: UnitKind, owner: u8, remove: bool },
    Move,
    Attack,
    CancelAttack,
    Patrol,
    Anchor,
    Detach,
    ToggleFormation(FormationKind),
}

/// Active map-targeting mode armed from the command card (local client state).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PendingOrder {
    Move,
    Attack,
}

#[derive(Clone, Copy)]
struct ActionSlot {
    action: UiAction,
    label: &'static str,
    hotkey: &'static str,
    accent: Color,
}

/// 3 columns x 2 rows command card (row-major): top row holds Move, Attack, Patrol;
/// bottom row displays Anchor/Detach for Artillery or Formations when >1 non-artillery unit is selected.
const BASE_ACTION_SLOTS: [Option<ActionSlot>; 6] = [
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
];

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

fn action_slots(
    show_formations: bool,
    show_anchor: bool,
    can_move: bool,
    can_attack: bool,
) -> [Option<ActionSlot>; 6] {
    let mut slots = BASE_ACTION_SLOTS;
    if !can_move {
        slots[0] = None;
        slots[2] = None;
    }
    if !can_attack {
        slots[1] = None;
    }
    if show_anchor {
        slots[3] = Some(ANCHOR_SLOTS[0]);
        slots[4] = Some(ANCHOR_SLOTS[1]);
    } else if show_formations {
        slots[3] = Some(FORMATION_SLOTS[0]);
        slots[4] = Some(FORMATION_SLOTS[1]);
        slots[5] = Some(FORMATION_SLOTS[2]);
    }
    slots
}

/// Pure 3x2 command card button rects inside `zone`, shared by hit-testing and drawing.
pub fn action_button_rects(zone: Rectangle, scale: i32) -> [Rectangle; 6] {
    let gap = (4 * scale) as f32;
    let btn = ((zone.height - gap) / 2.0).floor().max(1.0);
    std::array::from_fn(|i| {
        let col = (i % 3) as f32;
        let row = (i / 3) as f32;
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
        let Some(&kind) = world.kinds.get(entity) else {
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
    groups.sort_by_key(|g| (g.kind.def().strength(), g.kind, g.owner));
    groups
}

/// Pure builder for the stats column. Only adds rows for components that exist on the unit(s).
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
                    world.kinds.get(e) == Some(&g.kind)
                        && world.owners.get(e).map(|o| o.0) == Some(g.owner)
                })
                .collect();
            if !matching.is_empty() {
                let title = if matching.len() == 1 {
                    g.kind.def().name.to_string()
                } else {
                    format!("{} x{}", g.kind.def().name, matching.len())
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

    // Single group (1 unit, or N units of the exact same kind & owner)
    if groups.len() == 1 {
        let g = groups[0];
        let title = if entities.len() == 1 {
            g.kind.def().name.to_string()
        } else {
            format!("{} x{}", g.kind.def().name, entities.len())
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

    // Mixed army (2+ groups, or entities without UnitKind)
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

/// Component-driven stat rows for a single representative unit.
/// Future components (Weapon, Kills, Ammo, Fuel) slot in here as one `if let Some(...)` each.
fn unit_component_rows(e: Entity, world: &World) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    if let Some(speed) = world.speeds.get(e) {
        rows.push(("Speed", format!("{:.1}", speed.0)));
    }
    if let Some(wpn) = world.weapons.get(e) {
        rows.push(("Damage", wpn.def.damage.to_string()));
        rows.push(("Reload", format!("{:.0}s", wpn.def.cooldown)));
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
        let scale = (win_h as i32 / REF_HEIGHT).max(1);
        let h = ((win_h * PANEL_FRACTION) as i32 / scale).max(1) * scale;
        let h = h as f32;

        let pad = (6 * scale) as f32;
        let gap = (4 * scale) as f32;

        let panel = Rectangle::new(0.0, win_h - h, win_w, h);
        let side = (h - 2.0 * pad).max(1.0);
        let top = panel.y + pad;

        // 3 columns x 2 rows of square buttons
        let btn = ((side - gap) / 2.0).floor().max(1.0);
        let actions_w = 3.0 * btn + 2.0 * gap;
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

pub fn contains(r: Rectangle, p: Vector2) -> bool {
    p.x >= r.x && p.x < r.x + r.width && p.y >= r.y && p.y < r.y + r.height
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AnchorActive {
    Anchored, // anchored or anchoring (highlights ANC slot)
    Mobile,   // detached / mobile (highlights DET slot)
}

pub struct Ui {
    slide: f32,                 // 0..1 linear progress
    hide_timer: f32,
    groups: Vec<PortraitGroup>, // last non-empty portrait groups, kept while sliding out
    stats: StatsView,           // last non-empty stats snapshot, kept while sliding out
    show_formations: bool,      // true when >1 unit is selected (cached while sliding out)
    active_formation: Option<FormationKind>, // active formation shared by selected units
    show_anchor: bool,          // true when all selected units have Anchor capability (Artillery)
    anchor_active: Option<AnchorActive>,
    can_move: bool,             // false when all selected units are anchored/anchoring
    can_attack: bool,           // false when all selected units are unanchored Artillery
    attack_active: bool,        // true when any selected unit has an active AttackTarget
    has_selection: bool,        // true when 1+ units are currently selected
    interactive: bool,          // false while sliding out so stale cached groups aren't clickable
    pending_order: Option<PendingOrder>,
    shift_queuing: bool,
    hover_tile: Option<usize>,
    hover_action: Option<usize>,
    pressed_action: Option<usize>,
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
            can_move: true,
            can_attack: true,
            attack_active: false,
            has_selection: false,
            interactive: false,
            pending_order: None,
            shift_queuing: false,
            hover_tile: None,
            hover_action: None,
            pressed_action: None,
        }
    }

    fn eased(&self) -> f32 {
        let s = self.slide;
        s * s * (3.0 - 2.0 * s) // smoothstep
    }

    fn layout(&self, win: Vector2) -> Layout {
        Layout::new(win.x, win.y, self.eased(), self.groups.len())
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
        self.has_selection = !selected.is_empty();
        self.interactive = self.has_selection && !suppressed;
        if !selected.is_empty() {
            let groups = group_selection(selected, world);
            let hovered = self.hover_tile.and_then(|i| groups.get(i).copied());
            self.stats = build_stats(selected, world, &groups, hovered);
            self.can_move = selected
                .iter()
                .any(|&e| world.anchors.get(e).is_none_or(|a| a.phase == AnchorPhase::Mobile));
            self.can_attack = selected
                .iter()
                .any(|&e| world.anchors.get(e).is_none_or(|a| a.phase == AnchorPhase::Anchored));
            self.attack_active = selected
                .iter()
                .any(|&e| world.attack_targets.get(e).is_some());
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
            self.show_formations = selected.len() > 1 && !self.show_anchor;
            self.active_formation = selection_formation(selected, world);
            if !groups.is_empty() {
                self.groups = groups;
            }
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
    pub fn hovered_group(&self) -> Option<(UnitKind, u8)> {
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
        self.pending_order.is_none()
            && self.slide > 0.0
            && contains(self.layout(win).panel, mouse)
    }

    /// Call once per frame, first. Returns a UI action if a widget was clicked or an action
    /// hotkey (M / A / P, plus E / R for Artillery) was pressed while units are selected,
    /// and swallows mouse presses that land on the panel. Releases pass through (see rule 2).
    pub fn handle_input(&mut self, input: &mut FrameInput) -> Option<UiAction> {
        let win = input.window_size;
        self.shift_queuing = input.shift_down;
        self.hover_tile = None;
        self.hover_action = None;
        self.pressed_action = None;

        let mut action = None;
        if self.has_selection {
            if self.can_move && input.action_move_down {
                self.pressed_action = Some(0);
            } else if self.can_attack && input.action_attack_down {
                self.pressed_action = Some(1);
            } else if self.can_move && input.action_patrol_down {
                self.pressed_action = Some(2);
            } else if self.show_anchor && input.action_anchor_down {
                self.pressed_action = Some(3);
            } else if self.show_anchor && input.action_detach_down {
                self.pressed_action = Some(4);
            }

            if self.can_move && input.action_move_pressed {
                action = Some(UiAction::Move);
            } else if self.can_attack && input.action_attack_pressed {
                action = Some(if self.attack_active {
                    UiAction::CancelAttack
                } else {
                    UiAction::Attack
                });
            } else if self.can_move && input.action_patrol_pressed {
                action = Some(UiAction::Patrol);
            } else if self.show_anchor && input.action_anchor_pressed {
                action = Some(UiAction::Anchor);
            } else if self.show_anchor && input.action_detach_pressed {
                action = Some(UiAction::Detach);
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

            // 2. Action buttons (3x2 command card)
            let l = self.layout(win);
            let buttons = action_button_rects(l.actions, l.scale);
            let slots = action_slots(self.show_formations, self.show_anchor, self.can_move, self.can_attack);
            if let Some(i) = tile_hit(&buttons, input.mouse_pos) {
                if let Some(slot) = slots[i] {
                    self.hover_action = Some(i);
                    if input.left_down {
                        self.pressed_action = Some(i);
                    }
                    if input.left_pressed {
                        action = Some(match slot.action {
                            UiAction::Attack if self.attack_active => UiAction::CancelAttack,
                            other => other,
                        });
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
        if let Some(order) = self.pending_order {
            let scale = (win.y as i32 / REF_HEIGHT).max(1);
            draw_order_cursor(d, mouse, scale, order, self.shift_queuing);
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
            self.can_move,
            self.can_attack,
            self.attack_active,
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
    can_move: bool,
    can_attack: bool,
    attack_active: bool,
) {
    let buttons = action_button_rects(zone, scale);
    let slots = action_slots(show_formations, show_anchor, can_move, can_attack);
    let label_fs = 4 * scale;
    let key_fs = 4 * scale;
    let pad = 2 * scale;

    for (i, (&rect, slot)) in buttons.iter().zip(slots.iter()).enumerate() {
        let (x, y, w, h) = (rect.x as i32, rect.y as i32, rect.width as i32, rect.height as i32);
        let Some(slot) = slot else {
            // Recessed empty command slot
            d.draw_rectangle(x, y, w, h, Color::new(20, 24, 32, 255));
            d.draw_rectangle_lines(x, y, w, h, Color::new(40, 46, 58, 255));
            continue;
        };

        let is_pressed = pressed == Some(i);
        let is_hovered = hover == Some(i);
        let is_active = match slot.action {
            UiAction::Attack => attack_active,
            UiAction::ToggleFormation(k) => active_formation == Some(k),
            UiAction::Anchor => anchor_active == Some(AnchorActive::Anchored),
            UiAction::Detach => anchor_active == Some(AnchorActive::Mobile),
            _ => false,
        };
        let bg = if is_pressed {
            if is_active { tint_active_bg(slot.accent, 0.16) } else { Color::new(22, 28, 38, 255) }
        } else if is_active && is_hovered {
            tint_active_bg(slot.accent, 0.34)
        } else if is_active {
            tint_active_bg(slot.accent, 0.24)
        } else if is_hovered {
            Color::new(46, 56, 74, 255)
        } else {
            Color::new(34, 40, 52, 255)
        };
        let border = if is_hovered || is_pressed {
            Color::YELLOW
        } else if is_active {
            slot.accent
        } else {
            Color::new(66, 78, 98, 255)
        };

        d.draw_rectangle(x, y, w, h, bg);
        d.draw_rectangle_lines(x, y, w, h, border);
        if is_active {
            // Top accent bar makes active toggle state unmistakable at a glance
            d.draw_rectangle(x + scale, y + scale, (w - 2 * scale).max(1), scale, slot.accent);
        }

        let off = if is_pressed { scale } else { 0 };
        // Corner hotkey badge
        let key_color = if is_active {
            slot.accent
        } else {
            Color::new(140, 152, 172, 255)
        };
        d.draw_text(slot.hotkey, x + pad, y + pad + off, key_fs, key_color);

        // Centered geometric icon
        let cx = x + w / 2;
        let cy = y + (h * 45) / 100 + off;
        draw_action_icon(d, slot.action, cx, cy, scale, slot.accent);

        // Bottom-centered short label
        let tw = d.measure_text(slot.label, label_fs);
        d.draw_text(
            slot.label,
            x + (w - tw) / 2,
            y + h - label_fs - pad + off,
            label_fs,
            if is_active { Color::YELLOW } else { Color::RAYWHITE },
        );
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
        UiAction::Attack | UiAction::CancelAttack => {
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
        UiAction::SelectGroup { .. } => {}
    }
}

fn draw_order_cursor(
    d: &mut RaylibDrawHandle,
    mouse: Vector2,
    scale: i32,
    order: PendingOrder,
    queuing: bool,
) {
    let (color, label) = match (order, queuing) {
        (PendingOrder::Move, false) => (Color::new(80, 210, 110, 255), "MOVE"),
        (PendingOrder::Move, true) => (Color::new(80, 210, 110, 255), "MOVE +QUEUE"),
        (PendingOrder::Attack, _) => (Color::new(230, 82, 82, 255), "ATTACK"),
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
    d.draw_text(label, lx + scale, ly + scale, fs, Color::new(10, 12, 16, 200));
    d.draw_text(label, lx, ly, fs, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::portrait::{PORTRAIT_RES_MULTI, PORTRAIT_RES_SINGLE};
    use crate::sim::components::Position;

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

        // Hovering the Scout portrait previews just the Scout group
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

        for (slot_idx, expected) in [
            (0, Some(UiAction::Move)),
            (1, Some(UiAction::Attack)),
            (2, Some(UiAction::Patrol)),
            (3, None), // empty slot
        ] {
            let mut input = make_click(center(btns[slot_idx]));
            assert_eq!(ui.handle_input(&mut input), expected, "slot {slot_idx}");
            assert!(!input.left_pressed, "panel must swallow press on slot {slot_idx}");
            assert_eq!(ui.hover_action, expected.map(|_| slot_idx));
            assert_eq!(ui.pressed_action, expected.map(|_| slot_idx));
        }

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
        let u2 = w.spawn_unit(UnitKind::MediumTank, Position { x: -9.5, z: -8.5 }, 0);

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

        // Single unit selected: M -> Move, A -> Attack, P -> Patrol (even with cursor on map)
        ui.update(1.0 / 60.0, &[u1], &w, false, None);
        for (m, a, p, expected, slot) in [
            (true, false, false, UiAction::Move, 0),
            (false, true, false, UiAction::Attack, 1),
            (false, false, true, UiAction::Patrol, 2),
        ] {
            let mut input = key_input(m, a, p);
            assert_eq!(ui.handle_input(&mut input), Some(expected));
            assert_eq!(ui.pressed_action, Some(slot));
        }

        // Group of units selected: M, A, P all still work
        ui.update(1.0 / 60.0, &[u1, u2], &w, false, None);
        let mut input = key_input(false, true, false);
        assert_eq!(ui.handle_input(&mut input), Some(UiAction::Attack));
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
            w.spawn_unit(UnitKind::MediumTank, p, 0),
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
            Some(UiAction::SelectGroup { kind: UnitKind::MediumTank, owner: 0, remove: false })
        );
        assert_eq!(ui.hovered_group(), Some((UnitKind::MediumTank, 0)));
        assert!(!click.left_pressed, "panel must swallow press");
        assert_eq!(click.scroll, 0.0);

        // Shift-click removes the group
        click.left_pressed = true;
        click.shift_down = true;
        assert_eq!(
            ui.handle_input(&mut click),
            Some(UiAction::SelectGroup { kind: UnitKind::MediumTank, owner: 0, remove: true })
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
            selected.push(w.spawn_unit(UnitKind::MediumTank, p, 0));
        }
        selected.push(w.spawn_unit(UnitKind::Scout, p, 1));
        for _ in 0..7 {
            selected.push(w.spawn_unit(UnitKind::Scout, p, 0));
        }

        let groups = group_selection(&selected, &w);
        assert_eq!(
            groups,
            vec![
                PortraitGroup { kind: UnitKind::Scout, owner: 0, count: 7 },
                PortraitGroup { kind: UnitKind::Scout, owner: 1, count: 1 },
                PortraitGroup { kind: UnitKind::MediumTank, owner: 0, count: 3 },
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
            w.spawn_unit(UnitKind::MediumTank, p, 0),
            w.spawn_unit(UnitKind::Soldier, p, 0),
        ];

        let groups = group_selection(&sel, &w);
        let strengths: Vec<i32> = groups.iter().map(|g| g.kind.def().strength()).collect();
        assert!(strengths.windows(2).all(|pair| pair[0] <= pair[1]));

        let l = Layout::new(1280.0, 720.0, 1.0, groups.len());
        let tiles = portrait_tiles(l.portrait, groups.len());
        // Weakest (Scout) is in the leftmost column; strongest (HeavyTank) is in the rightmost column
        assert!(tiles.first().unwrap().x < tiles.last().unwrap().x);
        assert_eq!(groups.first().unwrap().kind, UnitKind::Scout);
        assert_eq!(groups.last().unwrap().kind, UnitKind::HeavyTank);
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
            w.spawn_unit(UnitKind::MediumTank, p, 0),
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

        // Complete 5s anchor deploy -> Attacking Mode: Attack available, Move/Patrol unavailable
        for _ in 0..99 {
            sim.tick();
        }
        ui.update(1.0 / 60.0, &[art], &sim.world, false, None);
        assert!(!ui.can_move && ui.can_attack);
        assert_eq!(ui.handle_input(&mut make_click(center(btns[0]))), None);
        assert_eq!(ui.handle_input(&mut make_click(center(btns[1]))), Some(UiAction::Attack));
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
    fn attack_button_shows_active_while_attacking_and_toggles_off_to_cancel() {
        use crate::sim::commands::Command;
        let win = Vector2::new(1280.0, 720.0);
        let mut sim = crate::sim::Sim::new();
        let tank = sim.world.spawn_unit(UnitKind::HeavyTank, Position { x: -10.5, z: -8.5 }, 0);

        let mut ui = Ui::new();
        for _ in 0..60 {
            ui.update(1.0 / 60.0, &[tank], &sim.world, false, None);
        }

        let l = ui.layout(win);
        let btns = action_button_rects(l.actions, l.scale);
        let atk_center = Vector2::new(btns[1].x + btns[1].width * 0.5, btns[1].y + btns[1].height * 0.5);
        let make_click = |pos: Vector2| FrameInput {
            mouse_pos: pos,
            window_size: win,
            left_pressed: true,
            left_down: true,
            ..FrameInput::default()
        };
        let mut a_press = FrameInput {
            window_size: win,
            action_attack_pressed: true,
            ..FrameInput::default()
        };

        // Idle: Attack button is inactive; clicking or pressing A arms Attack targeting
        assert!(!ui.attack_active);
        assert_eq!(ui.handle_input(&mut make_click(atk_center)), Some(UiAction::Attack));
        assert_eq!(ui.handle_input(&mut a_press), Some(UiAction::Attack));

        // After issuing AttackGround and returning to the panel: Attack button is active ("enabled")
        sim.push_command(Command::AttackGround {
            units: vec![tank],
            target: Position { x: -5.5, z: -8.5 },
        });
        sim.tick();
        ui.update(1.0 / 60.0, &[tank], &sim.world, false, None);
        assert!(ui.attack_active);

        // Clicking the already-enabled Attack button (or pressing A) disables it via CancelAttack
        assert_eq!(ui.handle_input(&mut make_click(atk_center)), Some(UiAction::CancelAttack));
        assert_eq!(ui.handle_input(&mut a_press), Some(UiAction::CancelAttack));

        // Applying CancelAttack clears the attack state and returns the button to inactive
        sim.push_command(Command::CancelAttack { units: vec![tank] });
        sim.tick();
        ui.update(1.0 / 60.0, &[tank], &sim.world, false, None);
        assert!(!ui.attack_active);
        assert_eq!(ui.handle_input(&mut make_click(atk_center)), Some(UiAction::Attack));
    }
}
