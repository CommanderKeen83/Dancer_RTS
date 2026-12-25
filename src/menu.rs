use sola_raylib::prelude::*;

use crate::sim::ai::AiDifficulty;

/// Top-level screen state of the application.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AppScreen {
    MainMenu,
    InGame,
}

/// Menu items shown on the main screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MainMenuItem {
    NewGame,
    Continue,
    Options,
    Exit,
}

impl MainMenuItem {
    pub fn label(self) -> &'static str {
        match self {
            MainMenuItem::NewGame => "New Game",
            MainMenuItem::Continue => "Continue",
            MainMenuItem::Options => "Options",
            MainMenuItem::Exit => "Exit",
        }
    }
}

/// Items shown inside the Options sub-menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OptionsItem {
    Difficulty,
    Fullscreen,
    Back,
}

/// Sub-view active inside the Main Menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuView {
    Main,
    Options,
}

/// Actions emitted by `MainMenu` for `Application` to execute.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuAction {
    NewGame,
    Continue,
    SetDifficulty(AiDifficulty),
    ToggleFullscreen,
    Exit,
}

/// Per-frame input snapshot consumed by `MainMenu::handle_input`.
#[derive(Clone, Copy, Default)]
pub struct MenuInput {
    pub mouse_pos: Vector2,
    pub window_size: Vector2,
    pub left_pressed: bool,
    pub up_pressed: bool,
    pub down_pressed: bool,
    pub left_key_pressed: bool,
    pub right_key_pressed: bool,
    pub confirm_pressed: bool,
    pub escape_pressed: bool,
}

/// Main Menu + Options UI state.
pub struct MainMenu {
    view: MenuView,
    selected_idx: usize,
    hovered_idx: Option<usize>,
}

impl MainMenu {
    pub fn new() -> Self {
        Self {
            view: MenuView::Main,
            selected_idx: 0,
            hovered_idx: None,
        }
    }

    #[allow(dead_code)]
    pub fn view(&self) -> MenuView {
        self.view
    }

    /// Resets view to the main button list when returning from gameplay via ESC.
    pub fn on_open(&mut self, has_active_game: bool) {
        self.view = MenuView::Main;
        self.hovered_idx = None;
        // Highlight "Continue" by default when pausing an active game so Enter resumes effortlessly,
        // or "New Game" when no game is running yet.
        self.selected_idx = if has_active_game { 1 } else { 0 };
    }

    /// Ordered main menu items. When a game is running in the GameState, `Continue` appears
    /// directly under `New Game`.
    pub fn main_items(has_active_game: bool) -> Vec<MainMenuItem> {
        if has_active_game {
            vec![
                MainMenuItem::NewGame,
                MainMenuItem::Continue,
                MainMenuItem::Options,
                MainMenuItem::Exit,
            ]
        } else {
            vec![
                MainMenuItem::NewGame,
                MainMenuItem::Options,
                MainMenuItem::Exit,
            ]
        }
    }

    pub fn options_items() -> [OptionsItem; 3] {
        [
            OptionsItem::Difficulty,
            OptionsItem::Fullscreen,
            OptionsItem::Back,
        ]
    }

    pub fn handle_input(
        &mut self,
        input: &MenuInput,
        has_active_game: bool,
        difficulty: AiDifficulty,
    ) -> Option<MenuAction> {
        match self.view {
            MenuView::Main => self.handle_main_input(input, has_active_game),
            MenuView::Options => self.handle_options_input(input, difficulty),
        }
    }

    fn handle_main_input(
        &mut self,
        input: &MenuInput,
        has_active_game: bool,
    ) -> Option<MenuAction> {
        let items = Self::main_items(has_active_game);
        let count = items.len();
        if self.selected_idx >= count {
            self.selected_idx = 0;
        }

        if input.escape_pressed && has_active_game {
            return Some(MenuAction::Continue);
        }

        if input.up_pressed {
            self.selected_idx = if self.selected_idx == 0 {
                count - 1
            } else {
                self.selected_idx - 1
            };
        }
        if input.down_pressed {
            self.selected_idx = (self.selected_idx + 1) % count;
        }

        let rects = layout_button_rects(input.window_size, count);
        self.hovered_idx = rects
            .iter()
            .position(|r| point_in_rect(input.mouse_pos, *r));

        if let Some(hi) = self.hovered_idx {
            self.selected_idx = hi;
            if input.left_pressed {
                return self.activate_main_item(items[hi]);
            }
        }

        if input.confirm_pressed {
            return self.activate_main_item(items[self.selected_idx]);
        }

        None
    }

    fn activate_main_item(&mut self, item: MainMenuItem) -> Option<MenuAction> {
        match item {
            MainMenuItem::NewGame => Some(MenuAction::NewGame),
            MainMenuItem::Continue => Some(MenuAction::Continue),
            MainMenuItem::Options => {
                self.view = MenuView::Options;
                self.selected_idx = 0;
                self.hovered_idx = None;
                None
            }
            MainMenuItem::Exit => Some(MenuAction::Exit),
        }
    }

    fn handle_options_input(
        &mut self,
        input: &MenuInput,
        difficulty: AiDifficulty,
    ) -> Option<MenuAction> {
        let items = Self::options_items();
        let count = items.len();
        if self.selected_idx >= count {
            self.selected_idx = 0;
        }

        if input.escape_pressed {
            self.view = MenuView::Main;
            self.selected_idx = 0;
            self.hovered_idx = None;
            return None;
        }

        if input.up_pressed {
            self.selected_idx = if self.selected_idx == 0 {
                count - 1
            } else {
                self.selected_idx - 1
            };
        }
        if input.down_pressed {
            self.selected_idx = (self.selected_idx + 1) % count;
        }

        let rects = layout_button_rects(input.window_size, count);
        self.hovered_idx = rects
            .iter()
            .position(|r| point_in_rect(input.mouse_pos, *r));

        if let Some(hi) = self.hovered_idx {
            self.selected_idx = hi;
            if input.left_pressed {
                return self.activate_options_item(items[hi], difficulty, 1);
            }
        }

        if input.left_key_pressed {
            return self.activate_options_item(items[self.selected_idx], difficulty, -1);
        }
        if input.right_key_pressed || input.confirm_pressed {
            return self.activate_options_item(items[self.selected_idx], difficulty, 1);
        }

        None
    }

    fn activate_options_item(
        &mut self,
        item: OptionsItem,
        difficulty: AiDifficulty,
        dir: i32,
    ) -> Option<MenuAction> {
        match item {
            OptionsItem::Difficulty => Some(MenuAction::SetDifficulty(cycle_difficulty(difficulty, dir))),
            OptionsItem::Fullscreen => Some(MenuAction::ToggleFullscreen),
            OptionsItem::Back => {
                self.view = MenuView::Main;
                self.selected_idx = 0;
                self.hovered_idx = None;
                None
            }
        }
    }

    /// Draws the full-resolution Main Menu overlay on the left side so the Heavy Tank (bottom-right)
    /// and rotating Strange Planet (upper-right) remain cleanly framed.
    pub fn draw(
        &self,
        d: &mut RaylibDrawHandle,
        win: Vector2,
        has_active_game: bool,
        difficulty: AiDifficulty,
        is_fullscreen: bool,
    ) {
        let scale = ui_scale(win);
        let panel_x = (win.x * 0.06).round() as i32;
        let title_y = (win.y * 0.13).round() as i32;

        // Subtle left-side vignette gradient for effortless text legibility without hiding the sky/tank
        let vignette_w = (win.x * 0.44).round() as i32;
        d.draw_rectangle_gradient_h(
            0,
            0,
            vignette_w,
            win.y as i32,
            Color::new(10, 8, 20, 175),
            Color::new(10, 8, 20, 0),
        );

        // Title header
        let title_size = (26 * scale).max(26);
        let sub_size = (9 * scale).max(11);
        d.draw_text("DANCER", panel_x + 2, title_y + 2, title_size, Color::new(6, 5, 14, 210));
        d.draw_text("DANCER", panel_x, title_y, title_size, Color::new(238, 234, 248, 255));

        let rule_y = title_y + title_size + 4 * scale;
        let rule_w = (150 * scale).min((win.x * 0.30) as i32);
        d.draw_rectangle(panel_x, rule_y, rule_w, (2 * scale).max(2), Color::new(242, 186, 72, 230));
        d.draw_rectangle(
            panel_x + rule_w,
            rule_y,
            40 * scale,
            (2 * scale).max(2),
            Color::new(72, 210, 152, 180),
        );

        let subtitle = match (self.view, has_active_game) {
            (MenuView::Options, _) => "OPTIONS",
            (MenuView::Main, true) => "GAME PAUSED  //  MAIN MENU",
            (MenuView::Main, false) => "TACTICAL COMMAND",
        };
        d.draw_text(
            subtitle,
            panel_x,
            rule_y + 7 * scale,
            sub_size,
            if has_active_game && self.view == MenuView::Main {
                Color::new(252, 210, 95, 240)
            } else {
                Color::new(162, 174, 204, 225)
            },
        );

        // Menu buttons
        match self.view {
            MenuView::Main => {
                let items = Self::main_items(has_active_game);
                let rects = layout_button_rects(win, items.len());
                for (idx, (&item, &rect)) in items.iter().zip(rects.iter()).enumerate() {
                    let selected = idx == self.selected_idx;
                    let hovered = self.hovered_idx == Some(idx);
                    let accent = match item {
                        MainMenuItem::NewGame => Color::new(82, 212, 128, 255),
                        MainMenuItem::Continue => Color::new(248, 198, 72, 255),
                        MainMenuItem::Options => Color::new(96, 192, 242, 255),
                        MainMenuItem::Exit => Color::new(232, 92, 86, 255),
                    };
                    draw_menu_button(d, rect, item.label(), None, selected, hovered, accent, scale);
                }
            }
            MenuView::Options => {
                let items = Self::options_items();
                let rects = layout_button_rects(win, items.len());
                for (idx, (&item, &rect)) in items.iter().zip(rects.iter()).enumerate() {
                    let selected = idx == self.selected_idx;
                    let hovered = self.hovered_idx == Some(idx);
                    let (label, value, accent) = match item {
                        OptionsItem::Difficulty => (
                            "AI Difficulty",
                            Some(difficulty_label(difficulty)),
                            Color::new(248, 198, 72, 255),
                        ),
                        OptionsItem::Fullscreen => (
                            "Fullscreen",
                            Some(if is_fullscreen { "On" } else { "Off" }),
                            Color::new(96, 192, 242, 255),
                        ),
                        OptionsItem::Back => ("Back", None, Color::new(172, 182, 206, 255)),
                    };
                    draw_menu_button(d, rect, label, value, selected, hovered, accent, scale);
                }
            }
        }

        // Subtle footer control hint
        let hint_size = (8 * scale).max(10);
        let hint = match (self.view, has_active_game) {
            (MenuView::Options, _) => "Left/Right or Click: Change   |   ESC: Back",
            (MenuView::Main, true) => "Enter/Click: Select   |   ESC: Resume Game",
            (MenuView::Main, false) => "Up/Down + Enter or Click to Select",
        };
        d.draw_text(
            hint,
            panel_x,
            win.y as i32 - hint_size - 14 * scale,
            hint_size,
            Color::new(150, 158, 185, 190),
        );
    }
}

fn draw_menu_button(
    d: &mut RaylibDrawHandle,
    rect: Rectangle,
    label: &str,
    value: Option<&str>,
    selected: bool,
    hovered: bool,
    accent: Color,
    scale: i32,
) {
    let x = rect.x.round() as i32;
    let y = rect.y.round() as i32;
    let w = rect.width.round() as i32;
    let h = rect.height.round() as i32;

    let bg = if hovered {
        Color::new(34, 30, 56, 224)
    } else if selected {
        Color::new(26, 23, 44, 212)
    } else {
        Color::new(16, 14, 28, 178)
    };
    let border = if selected || hovered {
        accent
    } else {
        Color::new(78, 74, 108, 170)
    };

    d.draw_rectangle(x, y, w, h, bg);
    d.draw_rectangle_lines(x, y, w, h, border);

    // Crisp left accent bar on selected/hovered button
    let bar_w = if selected || hovered { (4 * scale).max(4) } else { (2 * scale).max(2) };
    let bar_col = if selected || hovered {
        accent
    } else {
        Color::new(accent.r, accent.g, accent.b, 120)
    };
    d.draw_rectangle(x, y, bar_w, h, bar_col);

    let font_size = (12 * scale).max(16);
    let text_y = y + (h - font_size) / 2;
    let text_x = x + bar_w + 10 * scale;
    let text_col = if selected || hovered {
        Color::new(248, 246, 255, 255)
    } else {
        Color::new(205, 206, 224, 235)
    };
    d.draw_text(label, text_x, text_y, font_size, text_col);

    if let Some(val) = value {
        let badge = format!("< {val} >");
        let val_w = d.measure_text(&badge, font_size);
        let val_x = x + w - val_w - 10 * scale;
        d.draw_text(&badge, val_x, text_y, font_size, accent);
    }
}

fn ui_scale(win: Vector2) -> i32 {
    ((win.y as i32) / 360).clamp(1, 4)
}

pub fn layout_button_rects(win: Vector2, count: usize) -> Vec<Rectangle> {
    let scale = ui_scale(win);
    let x = (win.x * 0.06).round();
    let start_y = (win.y * 0.36).round();
    let btn_w = (180 * scale).min((win.x * 0.32) as i32) as f32;
    let btn_h = (28 * scale).max(34) as f32;
    let gap = (8 * scale).max(10) as f32;

    (0..count)
        .map(|i| Rectangle::new(x, start_y + i as f32 * (btn_h + gap), btn_w, btn_h))
        .collect()
}

fn point_in_rect(p: Vector2, r: Rectangle) -> bool {
    p.x >= r.x && p.x <= r.x + r.width && p.y >= r.y && p.y <= r.y + r.height
}

fn difficulty_label(d: AiDifficulty) -> &'static str {
    match d {
        AiDifficulty::Easy => "Easy",
        AiDifficulty::Normal => "Normal",
        AiDifficulty::Hard => "Hard",
    }
}

fn cycle_difficulty(d: AiDifficulty, dir: i32) -> AiDifficulty {
    let order = [AiDifficulty::Easy, AiDifficulty::Normal, AiDifficulty::Hard];
    let idx = order.iter().position(|&x| x == d).unwrap_or(1) as i32;
    let next = (idx + dir).rem_euclid(order.len() as i32) as usize;
    order[next]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_menu_shows_new_game_options_exit_before_game_starts() {
        let items = MainMenu::main_items(false);
        assert_eq!(
            items,
            vec![MainMenuItem::NewGame, MainMenuItem::Options, MainMenuItem::Exit]
        );
    }

    #[test]
    fn continue_option_appears_directly_under_new_game_when_game_is_running() {
        let items = MainMenu::main_items(true);
        assert_eq!(
            items,
            vec![
                MainMenuItem::NewGame,
                MainMenuItem::Continue,
                MainMenuItem::Options,
                MainMenuItem::Exit,
            ]
        );
        assert_eq!(items[0], MainMenuItem::NewGame);
        assert_eq!(items[1], MainMenuItem::Continue);
    }

    #[test]
    fn clicking_options_opens_options_and_escape_returns_to_main() {
        let mut menu = MainMenu::new();
        let win = Vector2::new(1280.0, 720.0);
        let rects = layout_button_rects(win, 3);
        let opts_center = Vector2::new(
            rects[1].x + rects[1].width * 0.5,
            rects[1].y + rects[1].height * 0.5,
        );
        let act = menu.handle_input(
            &MenuInput {
                mouse_pos: opts_center,
                window_size: win,
                left_pressed: true,
                ..Default::default()
            },
            false,
            AiDifficulty::Normal,
        );
        assert_eq!(act, None);
        assert_eq!(menu.view(), MenuView::Options);

        // Cycle difficulty via confirm
        let act_diff = menu.handle_input(
            &MenuInput {
                window_size: win,
                confirm_pressed: true,
                ..Default::default()
            },
            false,
            AiDifficulty::Normal,
        );
        assert_eq!(act_diff, Some(MenuAction::SetDifficulty(AiDifficulty::Hard)));

        // ESC inside Options returns to Main view
        let act_esc = menu.handle_input(
            &MenuInput {
                window_size: win,
                escape_pressed: true,
                ..Default::default()
            },
            false,
            AiDifficulty::Hard,
        );
        assert_eq!(act_esc, None);
        assert_eq!(menu.view(), MenuView::Main);
    }

    #[test]
    fn on_open_with_active_game_highlights_continue_and_esc_resumes() {
        let mut menu = MainMenu::new();
        menu.on_open(true);
        let win = Vector2::new(1280.0, 720.0);

        let confirm = menu.handle_input(
            &MenuInput {
                window_size: win,
                confirm_pressed: true,
                ..Default::default()
            },
            true,
            AiDifficulty::Normal,
        );
        assert_eq!(confirm, Some(MenuAction::Continue));

        let esc = menu.handle_input(
            &MenuInput {
                window_size: win,
                escape_pressed: true,
                ..Default::default()
            },
            true,
            AiDifficulty::Normal,
        );
        assert_eq!(esc, Some(MenuAction::Continue));
    }
}
