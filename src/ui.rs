use sola_raylib::prelude::*;

use crate::input::FrameInput;
use crate::sim::{defs::UnitKind, ecs::Entity, World};

const PANEL_FRACTION: f32 = 0.18; // share of window height
const REF_HEIGHT: i32 = 360;      // one UI scale step per 360 px of window height
const SLIDE_SPEED: f32 = 5.0;     // full travel per second (0.2 s)
const HIDE_DELAY: f32 = 0.15;     // seconds with nothing selected before it hides
pub const MAX_PORTRAIT_GROUPS: usize = 4;

/// A distinct `(kind, owner)` bucket derived from the current selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortraitGroup {
    pub kind: UnitKind,
    pub owner: u8,
    pub count: usize,
}

/// Groups selected entities by `(kind, owner)` in deterministic `(kind, owner)` order.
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
    groups.sort_by_key(|g| (g.kind, g.owner));
    groups
}

/// Splits the portrait zone into 0..=4 sub-rectangles:
/// - 0 (or >4, reserved for swatch fallback): empty
/// - 1: full portrait zone
/// - 2: two horizontal halves (left, right)
/// - 3: 2x2 grid with top-left, top-right, bottom-left occupied
/// - 4: full 2x2 grid
pub fn portrait_tiles(zone: Rectangle, count: usize) -> Vec<Rectangle> {
    match count {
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
        3 | 4 => {
            let gap = (zone.width.min(zone.height) / 50.0).floor().max(1.0) * 2.0;
            let w = ((zone.width - gap) / 2.0).floor().max(1.0);
            let h = ((zone.height - gap) / 2.0).floor().max(1.0);
            let x1 = zone.x + zone.width - w;
            let y1 = zone.y + zone.height - h;
            let mut tiles = vec![
                Rectangle::new(zone.x, zone.y, w, h),
                Rectangle::new(x1, zone.y, w, h),
                Rectangle::new(zone.x, y1, w, h),
            ];
            if count == 4 {
                tiles.push(Rectangle::new(x1, y1, w, h));
            }
            tiles
        }
        _ => Vec::new(),
    }
}

/// All panel rectangles in window pixels, computed from the window size alone.
#[derive(Clone, Copy)]
pub struct Layout {
    pub scale: i32,
    pub panel: Rectangle,
    pub portrait: Rectangle,
    pub stats: Rectangle,
    pub actions: Rectangle,
}

impl Layout {
    /// `slide`: 0.0 = fully hidden below the window, 1.0 = fully shown.
    pub fn new(win_w: f32, win_h: f32, slide: f32) -> Self {
        let scale = (win_h as i32 / REF_HEIGHT).max(1);
        let h = ((win_h * PANEL_FRACTION) as i32 / scale).max(1) * scale;
        let h = h as f32;

        let pad = (6 * scale) as f32;
        let gap = (4 * scale) as f32;

        let panel = Rectangle::new(0.0, win_h - h, win_w, h);
        let side = (h - 2.0 * pad).max(1.0);
        let top = panel.y + pad;

        let portrait = Rectangle::new(pad, top, side, side);

        // 3 columns x 2 rows of square buttons
        let btn = ((side - gap) / 2.0).max(1.0);
        let actions_w = 3.0 * btn + 2.0 * gap;
        let actions = Rectangle::new(win_w - pad - actions_w, top, actions_w, side);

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
        }
    }
}

pub fn contains(r: Rectangle, p: Vector2) -> bool {
    p.x >= r.x && p.x < r.x + r.width && p.y >= r.y && p.y < r.y + r.height
}

pub struct Ui {
    slide: f32,                 // 0..1 linear progress
    hide_timer: f32,
    shown_count: usize,         // last non-empty selection size, drawn while sliding out
    groups: Vec<PortraitGroup>, // last non-empty portrait groups, kept while sliding out
}

impl Ui {
    pub fn new() -> Self {
        Ui {
            slide: 0.0,
            hide_timer: HIDE_DELAY,
            shown_count: 0,
            groups: Vec::new(),
        }
    }

    fn eased(&self) -> f32 {
        let s = self.slide;
        s * s * (3.0 - 2.0 * s) // smoothstep
    }

    fn layout(&self, win: Vector2) -> Layout {
        Layout::new(win.x, win.y, self.eased())
    }

    /// Call once per frame with real frame time. `pinned` is for things that keep
    /// the panel open without a selection (the build menu, later).
    pub fn update(
        &mut self,
        dt: f32,
        selected: usize,
        groups: Vec<PortraitGroup>,
        pinned: bool,
    ) {
        if !groups.is_empty() {
            self.groups = groups;
        }
        let wanted = selected > 0 || pinned;
        if selected > 0 {
            self.shown_count = selected;
        }
        if wanted {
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

    pub fn portrait_groups(&self) -> &[PortraitGroup] {
        &self.groups
    }

    /// Sub-rectangles for the currently displayed portrait groups, or empty while hidden.
    pub fn portrait_tiles(&self, win: Vector2) -> Vec<Rectangle> {
        if !self.is_visible() {
            return Vec::new();
        }
        let l = self.layout(win);
        portrait_tiles(l.portrait, self.groups.len())
    }

    pub fn wants_mouse(&self, mouse: Vector2, win: Vector2) -> bool {
        self.slide > 0.0 && contains(self.layout(win).panel, mouse)
    }

    /// Call once per frame, before anything else reads the input.
    /// Presses over the panel are swallowed. Releases pass through (see rule 2).
    pub fn filter_input(&self, input: &mut FrameInput) {
        if self.wants_mouse(input.mouse_pos, input.window_size) {
            input.left_pressed = false;
            input.right_pressed = false;
            input.scroll = 0.0; // later: scrolling inside lists
        }
    }

    pub fn draw(&self, d: &mut impl RaylibDraw, win: Vector2) {
        if self.slide <= 0.0 {
            return;
        }
        let l = self.layout(win);
        let fs = 8 * l.scale; // font size, a multiple of the scale keeps text crisp

        d.draw_rectangle_rec(l.panel, Color::new(24, 28, 36, 255));
        d.draw_rectangle(
            l.panel.x as i32,
            l.panel.y as i32,
            l.panel.width as i32,
            l.scale,
            Color::new(70, 80, 96, 255),
        );

        for r in [l.portrait, l.stats, l.actions] {
            d.draw_rectangle_lines(
                r.x as i32,
                r.y as i32,
                r.width as i32,
                r.height as i32,
                Color::new(50, 58, 72, 255),
            );
        }

        let title = if self.shown_count == 0 {
            "Nothing selected".to_string()
        } else {
            format!("{} selected", self.shown_count)
        };
        d.draw_text(
            &title,
            l.stats.x as i32 + 4 * l.scale,
            l.stats.y as i32 + 4 * l.scale,
            fs,
            Color::RAYWHITE,
        );
    }

    /// Drawn after the portrait textures are blitted: per-tile frames (for splits) and count badges.
    pub fn draw_portrait_overlays(&self, d: &mut RaylibDrawHandle, win: Vector2) {
        if !self.is_visible() {
            return;
        }
        let l = self.layout(win);
        let tiles = portrait_tiles(l.portrait, self.groups.len());
        let fs = 5 * l.scale;
        let pad = 2 * l.scale;

        for (tile, group) in tiles.iter().zip(self.groups.iter()) {
            if tiles.len() > 1 {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::portrait::{PORTRAIT_RES_MULTI, PORTRAIT_RES_SINGLE};
    use crate::sim::components::Position;

    #[test]
    fn zones_fit_inside_the_panel_and_do_not_overlap() {
        for (w, h) in [(640.0, 360.0), (1280.0, 720.0), (1920.0, 1080.0), (2560.0, 1440.0)] {
            let l = Layout::new(w, h, 1.0);
            let inside = |r: Rectangle| {
                r.x >= l.panel.x
                    && r.y >= l.panel.y
                    && r.x + r.width <= l.panel.x + l.panel.width
                    && r.y + r.height <= l.panel.y + l.panel.height
            };
            assert!(inside(l.portrait) && inside(l.stats) && inside(l.actions), "{w}x{h}");
            assert!(l.portrait.x + l.portrait.width <= l.stats.x, "{w}x{h}");
            assert!(l.stats.x + l.stats.width <= l.actions.x, "{w}x{h}");
            assert_eq!(l.panel.y + l.panel.height, h);
        }
    }

    #[test]
    fn portrait_tiles_fit_without_overlap_and_preserve_integer_scale() {
        for (w, h) in [(640.0, 360.0), (1280.0, 720.0), (1920.0, 1080.0), (2560.0, 1440.0)] {
            let l = Layout::new(w, h, 1.0);
            let zone = l.portrait;

            assert!(portrait_tiles(zone, 0).is_empty());
            assert!(portrait_tiles(zone, 5).is_empty());

            for count in 1..=MAX_PORTRAIT_GROUPS {
                let tiles = portrait_tiles(zone, count);
                assert_eq!(tiles.len(), count, "{w}x{h} count={count}");

                let expected_res = if count == 1 { PORTRAIT_RES_SINGLE } else { PORTRAIT_RES_MULTI };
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
            selected.push(w.spawn_unit(UnitKind::Tank, p, 0));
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
                PortraitGroup { kind: UnitKind::Tank, owner: 0, count: 3 },
            ]
        );
    }

    #[test]
    fn panel_hides_and_shows_with_selection() {
        let win = Vector2::new(1280.0, 720.0);
        let low = Vector2::new(640.0, 710.0); // inside the panel area when shown
        let mut ui = Ui::new();
        assert!(!ui.wants_mouse(low, win), "hidden panel must not block");

        // Stays completely hidden at startup with nothing selected
        for _ in 0..30 {
            ui.update(1.0 / 60.0, 0, vec![], false);
            assert!(!ui.wants_mouse(low, win), "panel must not peek on startup");
        }

        let groups = vec![PortraitGroup { kind: UnitKind::Scout, owner: 0, count: 2 }];
        for _ in 0..60 {
            ui.update(1.0 / 60.0, 2, groups.clone(), false);
        }
        assert!(ui.wants_mouse(low, win));

        for _ in 0..120 {
            ui.update(1.0 / 60.0, 0, vec![], false);
        }
        assert!(!ui.wants_mouse(low, win));
    }

    #[test]
    fn groups_are_remembered_while_sliding_out() {
        let win = Vector2::new(1280.0, 720.0);
        let mut ui = Ui::new();
        assert!(ui.portrait_tiles(win).is_empty());

        let groups = vec![
            PortraitGroup { kind: UnitKind::Scout, owner: 0, count: 2 },
            PortraitGroup { kind: UnitKind::Tank, owner: 0, count: 1 },
        ];
        for _ in 0..60 {
            ui.update(1.0 / 60.0, 3, groups.clone(), false);
        }
        assert_eq!(ui.portrait_tiles(win).len(), 2);

        ui.update(1.0 / 60.0, 0, vec![], false); // selection just emptied
        assert_eq!(ui.portrait_groups(), groups.as_slice());
        assert_eq!(ui.portrait_tiles(win).len(), 2);
    }
}
