//! Notifications and settings.

use egui::{pos2, vec2, Align2, CursorIcon, Layout, ScrollArea, Sense, Ui, WidgetType};
use task_core::{Notification, NotificationKind};

use super::cards::SCROLL_BAR;
use super::theme::{bold, colors, icon, symbols, text, FONT_SIZES};
use super::time::ago;
use super::widgets::*;
use super::{Action, Data};

pub fn title(ui: &mut Ui, title: &str) {
    let title = one_line(ui, title, bold(24.0), colors(ui).text, 400.0);
    let (rect, _) = ui.allocate_exact_size(vec2(title.size().x, 38.0), Sense::hover());
    ui.painter().galley(pos2(rect.left(), rect.center().y - title.size().y / 2.0), title, colors(ui).text);
}

/// Leaves as much space on the right as there is on the left.
fn column(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let place = ui.available_rect_before_wrap();
    let place = place.with_max_x(place.right() - SCROLL_BAR);
    ui.scope_builder(egui::UiBuilder::new().max_rect(place), content);
}

pub fn notifications(ui: &mut Ui, items: &[Notification], actions: &mut Vec<Action>) {
    column(ui, |ui| notification_list(ui, items, actions));
}

fn notification_list(ui: &mut Ui, items: &[Notification], actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        title(ui, "Notifications");
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            let has_unread = items.iter().any(|item| !item.is_read);
            if has_unread && button(ui, Kind::Plain, Some(icon::CHECK), "Mark all as read").clicked() {
                actions.push(Action::MarkRead(None));
            }
        });
    });
    ui.add_space(10.0);
    if items.is_empty() {
        return empty(ui, icon::BELL, "No notifications", "Reminders and passed deadlines show up here.");
    }
    const ROW: f32 = 74.0;
    list_frame(ui).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical().auto_shrink([false, true]).show_rows(ui, ROW, items.len(), |ui, range| {
            for index in range {
                notification(ui, &items[index], index > 0, ROW, actions);
            }
        });
    });
    ui.add_space(12.0);
}

fn notification(ui: &mut Ui, item: &Notification, has_line: bool, height: f32, actions: &mut Vec<Action>) {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    describe(&response, WidgetType::Button, &format!("{}: {}", item.title, item.body));
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect.shrink(1.0), c.round(10), c.hover);
    }
    if has_line {
        ui.painter().hline(rect.x_range().shrink(20.0), rect.top(), egui::Stroke::new(1.0, c.line));
    }
    let symbol = match item.kind {
        NotificationKind::Reminder => icon::BELL,
        NotificationKind::Deadline => icon::CLOCK,
    };
    let center = pos2(rect.left() + 38.0, rect.center().y);
    let (circle, front) = if item.is_read { (c.hover, c.muted) } else { (c.soft, c.on_soft) };
    ui.painter().circle_filled(center, 20.0, circle);
    ui.painter().text(center, Align2::CENTER_CENTER, symbol, symbols(16.0), front);

    let left = rect.left() + 74.0;
    let width = rect.right() - left - 104.0;
    let (font, color) = if item.is_read { (text(14.0), c.muted) } else { (bold(14.0), c.text) };
    let body = one_line(ui, &item.body, font, color, width);
    ui.painter().galley(pos2(left, rect.center().y - body.size().y), body, color);
    let details = format!("{}  ·  {}", item.title, ago(item.created_at));
    ui.painter().text(pos2(left, rect.center().y + 3.0), Align2::LEFT_TOP, details, text(13.0), c.muted);

    let place = |x: f32| egui::Rect::from_center_size(pos2(rect.right() - x, rect.center().y), egui::Vec2::splat(32.0));
    if !item.is_read && icon_button_at(ui, place(66.0), response.id.with("read"), icon::CHECK, "Mark as read").clicked() {
        actions.push(Action::MarkRead(Some(item.id)));
    }
    if icon_button_at(ui, place(30.0), response.id.with("delete"), icon::CLOSE, "Delete").clicked() {
        actions.push(Action::DeleteNotification(item.id));
    }
    if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        actions.push(Action::OpenNotification(item.clone()));
    }
}

pub fn settings(ui: &mut Ui, data: &Data, is_autostart: bool, actions: &mut Vec<Action>) {
    column(ui, |ui| setting_list(ui, data, is_autostart, actions));
}

const SWITCH: f32 = 42.0;

fn setting_list(ui: &mut Ui, data: &Data, is_autostart: bool, actions: &mut Vec<Action>) {
    title(ui, "Settings");
    ui.add_space(10.0);
    list_frame(ui).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let hint = match data.forced_dark {
            Some(true) => "The theme below is always dark.",
            Some(false) => "The theme below is always light.",
            None => "System follows the Windows setting.",
        };
        row(ui, "Light or dark", hint, 220.0, |ui| {
            if data.forced_dark.is_some() {
                ui.disable();
            }
            let current = data.setting("theme").unwrap_or("system");
            // Added from the right.
            for (value, label) in [("dark", "Dark"), ("light", "Light"), ("system", "System")] {
                let kind = if value == current { Kind::On } else { Kind::Plain };
                if button(ui, kind, None, label).clicked() {
                    actions.push(Action::Set("theme", value.into()));
                }
            }
        });
        ui.separator();
        row(ui, "Theme", "Colors, font and background from a JSON file.", 360.0, |ui| {
            let current = data.setting("themeFile").unwrap_or_default();
            if !current.is_empty() && icon_button(ui, icon::TRASH, "Remove this theme", false).clicked() {
                actions.push(Action::RemoveTheme(current.into()));
            }
            if button(ui, Kind::Plain, Some(icon::ADD), "Import").clicked() {
                actions.push(Action::PickThemes);
            }
            let name = |name: &str| if name.is_empty() { "Standard".to_owned() } else { name.to_owned() };
            let mut label = name(current);
            if label.chars().count() > 16 {
                label = label.chars().take(15).collect::<String>() + "…";
            }
            let choose = button(ui, Kind::Plain, Some(icon::OPENED), &label).on_hover_text("Choose a theme");
            menu(&choose, |ui| {
                for other in std::iter::once("").chain(data.themes.iter().map(String::as_str)) {
                    if menu_choice(ui, None, &name(other), other == current, true) {
                        actions.push(Action::Wear(other.into()));
                    }
                }
            });
        });
        ui.separator();
        row(ui, "Hidden sidebar", "What brings it back after you hide it. Ctrl+\\ always does.", 330.0, |ui| {
            let is_hovered = data.is_sidebar_hovered();
            for (value, label) in [("button", "With a button"), ("hover", "Mouse at the left edge")] {
                let kind = if is_hovered == (value == "hover") { Kind::On } else { Kind::Plain };
                if button(ui, kind, None, label).clicked() {
                    actions.push(Action::Set("sidebarBack", value.into()));
                }
            }
        });
        ui.separator();
        row(ui, "Font size", "Icons and spacing grow with it. Also Ctrl + and Ctrl −.", 310.0, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for size in FONT_SIZES.into_iter().rev() {
                let kind = if size == data.font_size() { Kind::On } else { Kind::Plain };
                if button(ui, kind, None, &size.to_string()).on_hover_text("Font size").clicked() {
                    actions.push(Action::Set("fontSize", size.to_string()));
                }
            }
        });
        ui.separator();
        row(ui, "Keep running when closed", "The app moves to the tray, so reminders still arrive.", SWITCH, |ui| {
            let is_on = data.setting("closeToTray") != Some("false");
            if switch(ui, is_on, "Keep running when closed").clicked() {
                actions.push(Action::Set("closeToTray", (!is_on).to_string()));
            }
        });
        ui.separator();
        row(ui, "Workspaces", "Other notes in a folder of their own, in a window of their own.", 200.0, |ui| {
            let choose = button(ui, Kind::Plain, Some(icon::OPENED), "Open a workspace");
            menu(&choose, |ui| {
                for folder in super::workspaces(&data.settings) {
                    let name = std::path::Path::new(&folder).file_name().map_or(folder.clone(), |name| name.to_string_lossy().into_owned());
                    if menu_choice(ui, None, &name, false, true) {
                        actions.push(Action::change(move |_| Ok(crate::system::open_workspace(std::path::Path::new(&folder))?)));
                    }
                }
                if menu_choice(ui, None, "Choose a folder…", false, true) {
                    actions.push(Action::pick_workspace());
                }
            });
        });
        ui.separator();
        row(ui, "Start with Windows", "Starts in the tray when you sign in.", SWITCH, |ui| {
            if switch(ui, is_autostart, "Start with Windows").clicked() {
                actions.push(Action::Autostart(!is_autostart));
            }
        });
    });
}

/// The control goes below the text where there is no room for its `width` next to it.
fn row(ui: &mut Ui, title: &str, hint: &str, width: f32, control: impl FnOnce(&mut Ui)) {
    let c = colors(ui);
    let is_stacked = ui.available_width() - 44.0 - width < 220.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), if is_stacked { 124.0 } else { 78.0 }), Sense::hover());
    let inside = rect.shrink2(vec2(22.0, 0.0));
    let place = if is_stacked { inside.with_min_y(rect.top() + 70.0).with_max_y(rect.bottom() - 18.0) } else { inside };
    let layout = Layout::right_to_left(egui::Align::Center);
    control(&mut ui.new_child(egui::UiBuilder::new().max_rect(place).layout(layout).id_salt(title)));
    let width = if is_stacked { inside.width() } else { inside.width() - width - 16.0 };
    let middle = rect.top() + 39.0;
    let title = one_line(ui, title, bold(15.0), c.text, width);
    let hint = one_line(ui, hint, text(13.5), c.muted, width);
    ui.painter().galley(pos2(inside.left(), middle - 1.0 - title.size().y), title, c.text);
    ui.painter().galley(pos2(inside.left(), middle + 3.0), hint, c.muted);
}
