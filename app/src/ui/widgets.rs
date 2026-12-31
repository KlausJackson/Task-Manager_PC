//! Small parts that all pages use.

use std::sync::Arc;

use chrono::{Datelike, Days, Months, NaiveDate};
use egui::text::{LayoutJob, TextFormat};
use egui::{
    FontId,
    pos2, vec2, Align2, Button, Color32, CornerRadius, CursorIcon, Frame, Galley, Id, Margin, Painter, Popup,
    PopupCloseBehavior, Rect, Response, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2, WidgetInfo, WidgetType,
};
use task_core::{Priority, Tag};

use super::time::today;
use super::theme::{bold, colors, icon, symbols, tag_color, text, Colors};

pub const PRIORITIES: [(Priority, &str); 3] =
    [(Priority::High, "High"), (Priority::Medium, "Medium"), (Priority::Low, "Low")];

pub fn priority_name(priority: Priority) -> &'static str {
    PRIORITIES.iter().find(|(other, _)| *other == priority).map_or("No priority", |(_, name)| name)
}

pub fn priority_color(c: &Colors, priority: Priority) -> Color32 {
    match priority {
        Priority::High => c.danger,
        Priority::Medium => c.warn,
        _ => c.muted,
    }
}

/// "1 note", "2 notes"
pub fn count(n: usize, unit: &str) -> String {
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

pub fn title_or_untitled(title: &str) -> &str {
    if title.trim().is_empty() { "Untitled" } else { title }
}

/// Tells screen readers what something is.
pub fn describe(response: &Response, kind: WidgetType, label: &str) {
    response.widget_info(|| WidgetInfo::labeled(kind, true, label));
}

/// `radius` is the one without a theme.
fn focus_ring(ui: &Ui, response: &Response, radius: u8) {
    if response.has_focus() {
        let c = colors(ui);
        let radius = c.round(radius);
        let stroke = Stroke::new(2.0, c.primary);
        ui.painter().rect_stroke(response.rect, radius, stroke, StrokeKind::Outside);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Plain,
    Primary,
    Danger,
    /// A filter that is in use, for example.
    On,
}

pub fn button(ui: &mut Ui, kind: Kind, symbol: Option<&str>, label: &str) -> Response {
    button_sized(ui, kind, symbol, label, None)
}

pub fn button_sized(ui: &mut Ui, kind: Kind, symbol: Option<&str>, label: &str, width: Option<f32>) -> Response {
    let c = colors(ui);
    let (fill, hover, front) = match kind {
        Kind::Plain => (c.card, c.hovered(c.card), c.text),
        Kind::Primary => (c.primary, super::theme::mix(c.primary, c.text, 0.15), c.on_primary),
        Kind::Danger => (c.card, c.hovered(c.card), c.danger),
        Kind::On => (c.soft, c.soft, c.on_soft),
    };
    let galley = ui.painter().layout_no_wrap(label.into(), if kind == Kind::Primary { bold(14.0) } else { text(14.0) }, front);
    let symbol_width = if symbol.is_some() { 25.0 } else { 0.0 };
    let content = symbol_width + galley.size().x;
    let size = vec2(width.unwrap_or(content + 30.0), 36.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    describe(&response, WidgetType::Button, label);
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let is_over = response.hovered() || response.is_pointer_button_down_on();
        let border = if kind == Kind::Primary { Stroke::NONE } else { Stroke::new(1.0, c.line) };
        painter.rect(rect, c.round(8), if is_over { hover } else { fill }, border, StrokeKind::Inside);
        let left = rect.center().x - content / 2.0;
        if let Some(symbol) = symbol {
            painter.text(pos2(left + 8.0, rect.center().y), Align2::CENTER_CENTER, symbol, symbols(16.0), front);
        }
        painter.galley(pos2(left + symbol_width, rect.center().y - galley.size().y / 2.0), galley, front);
        focus_ring(ui, &response, 8);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn icon_button(ui: &mut Ui, symbol: &str, tip: &str, is_on: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
    paint_icon_button(ui, rect, response, symbol, tip, is_on, 17.0)
}

/// A row of text that can be clicked, as wide as `width`.
pub fn flat(ui: &mut Ui, symbol: &str, label: &str, width: f32) -> Response {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(width.max(40.0), 32.0), Sense::click());
    describe(&response, WidgetType::Button, label);
    if ui.is_rect_visible(rect) {
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, c.round(7), c.hover_strong);
        }
        let left = if symbol.is_empty() { 6.0 } else { 28.0 };
        ui.painter().text(pos2(rect.left() + 14.0, rect.center().y), Align2::CENTER_CENTER, symbol, symbols(13.0), c.muted);
        let galley = one_line(ui, label, text(13.5), c.text, rect.width() - left - 6.0);
        ui.painter().galley(pos2(rect.left() + left, rect.center().y - galley.size().y / 2.0), galley, c.text);
        focus_ring(ui, &response, 7);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// At a fixed place, which is what cards need.
pub fn icon_button_at(ui: &mut Ui, rect: Rect, id: Id, symbol: &str, tip: &str) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    paint_icon_button(ui, rect, response, symbol, tip, false, 15.0)
}

fn paint_icon_button(ui: &Ui, rect: Rect, response: Response, symbol: &str, tip: &str, is_on: bool, size: f32) -> Response {
    let c = colors(ui);
    describe(&response, WidgetType::Button, tip);
    if ui.is_rect_visible(rect) {
        let is_open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(&response));
        if is_on {
            ui.painter().rect_filled(rect, c.round(8), c.soft);
        } else if response.hovered() || is_open {
            ui.painter().rect_filled(rect, c.round(8), c.hover_strong);
        }
        let color = if is_on { c.on_soft } else if response.hovered() { c.text } else { c.muted };
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, symbol, symbols(size), color);
        focus_ring(ui, &response, 8);
    }
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip)
}

/// A rounded button in the editor for a tag, a date and so on. `color` is set when it has a value.
pub fn pill(ui: &mut Ui, mark: Mark, label: &str, tip: &str, color: Option<Color32>) -> Response {
    let c = colors(ui);
    let front = color.unwrap_or(c.muted);
    let galley = one_line(ui, label, text(13.5), front, 240.0);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 45.0, 32.0), Sense::click());
    describe(&response, WidgetType::Button, &format!("{tip}: {label}"));
    if ui.is_rect_visible(rect) {
        let fill = match (response.hovered(), color.is_some()) {
            (true, _) => c.hover_strong,
            (false, true) => c.hover,
            (false, false) => Color32::TRANSPARENT,
        };
        ui.painter().rect(rect, c.round(16), fill, Stroke::new(1.0, c.line), StrokeKind::Inside);
        mark.paint(ui.painter(), pos2(rect.left() + 20.0, rect.center().y), front);
        ui.painter().galley(pos2(rect.left() + 33.0, rect.center().y - galley.size().y / 2.0), galley, front);
        focus_ring(ui, &response, 16);
    }
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip)
}

/// What stands in front of a label.
#[derive(Clone, Copy)]
pub enum Mark {
    Symbol(&'static str),
    Dot(Color32),
}

impl Mark {
    pub fn tag(tag: &Tag) -> Self {
        Mark::Dot(tag_color(&tag.color))
    }

    pub fn paint(self, painter: &Painter, center: egui::Pos2, color: Color32) {
        match self {
            Mark::Symbol(symbol) => drop(painter.text(center, Align2::CENTER_CENTER, symbol, symbols(14.0), color)),
            Mark::Dot(color) => drop(painter.circle_filled(center, 5.0, color)),
        }
    }
}

/// Text on one line, with "…" if it is too long.
pub fn one_line(ui: &Ui, content: &str, font: egui::FontId, color: Color32, width: f32) -> Arc<Galley> {
    lines(ui, content, TextFormat::simple(font, color), width, 1)
}

/// Wrapped text of at most `rows` lines.
pub fn lines(ui: &Ui, content: &str, format: TextFormat, width: f32, rows: usize) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(content.to_owned(), format);
    job.wrap.max_width = width.max(1.0);
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = rows == 1;
    if rows == 1 {
        job.break_on_newline = false;
    }
    ui.painter().layout_job(job)
}

pub fn paint_check(painter: &Painter, c: &Colors, rect: Rect, is_checked: bool, is_over: bool) {
    // Never round, or it would look like a choice between several.
    let radius = c.round(5).min(5);
    if is_checked {
        painter.rect_filled(rect, radius, c.primary);
        let at = |x: f32, y: f32| rect.min + rect.size() * vec2(x, y);
        let stroke = Stroke::new(1.8, c.on_primary);
        painter.line(vec![at(0.24, 0.52), at(0.43, 0.7), at(0.77, 0.32)], stroke);
    } else {
        let border = if is_over { c.primary } else { c.muted };
        painter.rect_stroke(rect, radius, Stroke::new(1.5, border), StrokeKind::Inside);
    }
}

pub fn check_at(ui: &mut Ui, rect: Rect, id: Id, is_checked: bool, label: &str) -> Response {
    let response = ui.interact(rect.expand(3.0), id, Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, is_checked, label));
    paint_check(ui.painter(), &colors(ui), rect, is_checked, response.hovered());
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn switch(ui: &mut Ui, is_on: bool, label: &str) -> Response {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(42.0, 24.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, is_on, label));
    let (fill, knob, x) = if is_on {
        (c.primary, c.on_primary, rect.right() - 12.0)
    } else {
        (c.hover_strong, c.muted, rect.left() + 12.0)
    };
    ui.painter().rect_filled(rect, 12, fill);
    ui.painter().circle_filled(pos2(x, rect.center().y), 8.0, knob);
    focus_ring(ui, &response, 12);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn field<'a>(value: &'a mut String, hint: &str, limit: usize) -> TextEdit<'a> {
    TextEdit::singleline(value).hint_text(hint.to_owned()).char_limit(limit).margin(Margin::symmetric(12, 10))
}

/// A field for more than one line, with some air between them.
pub fn many_lines(ui: &mut Ui, id: Id, value: &mut String, hint: &str, rows: usize, font: Option<FontId>) -> Response {
    const HEIGHT: f32 = 24.0;
    let (is_code, font, color) = (font.is_some(), font.unwrap_or_else(|| text(14.0)), colors(ui).text);
    let hint = RichText::new(hint).font(font.clone()).line_height(Some(HEIGHT));
    let mut layouter = |ui: &Ui, buffer: &dyn egui::TextBuffer, width: f32| {
        let format = egui::TextFormat { font_id: font.clone(), color, line_height: Some(HEIGHT), valign: egui::Align::Center, ..Default::default() };
        let mut job = egui::text::LayoutJob::single_section(buffer.as_str().to_owned(), format);
        job.wrap.max_width = width;
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let mut edit = TextEdit::multiline(value).id(id).hint_text(hint).desired_width(f32::INFINITY).margin(Margin { left: 12, right: 12, top: 12, bottom: 8 }).lock_focus(is_code);
    edit = edit.layouter(&mut layouter);
    let least = vec2(0.0, HEIGHT * rows as f32 + 20.0);
    ui.add(edit.desired_rows(rows).min_size(least))
}

pub fn search_field(ui: &mut Ui, id: Id, value: &mut String, hint: &str, width: f32) -> Response {
    let c = colors(ui);
    let output = ui.allocate_ui(vec2(width, 36.0), |ui| {
        let edit = TextEdit::singleline(value)
            .id(id)
            .hint_text(hint.to_owned())
            .char_limit(200)
            .desired_width(width)
            .margin(Margin { left: 38, right: 34, top: 8, bottom: 8 });
        ui.add(edit)
    });
    let mut response = output.inner;
    let rect = response.rect;
    ui.painter().text(rect.left_center() + vec2(20.0, 0.0), Align2::CENTER_CENTER, icon::SEARCH, symbols(15.0), c.muted);
    if !value.is_empty() {
        let clear = Rect::from_center_size(rect.right_center() - vec2(18.0, 0.0), Vec2::splat(26.0));
        if icon_button_at(ui, clear, id.with("clear"), icon::CLOSE, "Clear").clicked() {
            value.clear();
            response.request_focus();
            response.mark_changed();
        }
    }
    response
}

/// A page without content.
pub fn empty(ui: &mut Ui, symbol: &str, title: &str, hint: &str) {
    let c = colors(ui);
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.28).clamp(24.0, 200.0));
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 32.0, c.soft);
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, symbol, symbols(26.0), c.on_soft);
        ui.add_space(8.0);
        ui.label(RichText::new(title).font(bold(18.0)));
        ui.label(RichText::new(hint).color(c.muted));
        ui.add_space(8.0);
    });
}

// ------------------------------------------------------------------- menus

/// Items decide themselves whether they close the menu.
pub fn menu(response: &Response, content: impl FnOnce(&mut Ui)) {
    Popup::menu(response).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| fill_menu(ui, content));
}

pub fn context_menu(response: &Response, content: impl FnOnce(&mut Ui)) {
    Popup::context_menu(response).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| fill_menu(ui, content));
}

fn fill_menu(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    ui.set_width(250.0);
    ui.spacing_mut().item_spacing.y = 2.0;
    let max_height = (ui.ctx().content_rect().height() - 60.0).min(560.0);
    // Without a minimum, a menu that has more to show than last time would stay as small as it was.
    egui::ScrollArea::vertical().max_height(max_height).min_scrolled_height(max_height).show(ui, content);
}

pub fn menu_label(ui: &mut Ui, label: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(label).font(bold(13.0)).color(colors(ui).muted));
}

fn item<'a>(ui: &Ui, mark: Option<Mark>, label: &str, color: Color32) -> Button<'a> {
    let label = RichText::new(label).color(color);
    match mark {
        Some(Mark::Symbol(symbol)) => Button::new((RichText::new(symbol).font(symbols(15.0)).color(color), label)),
        Some(Mark::Dot(dot)) => Button::new((RichText::new("●").font(text(13.5)).color(dot), label)),
        None => Button::new(label),
    }
    .truncate()
    .min_size(vec2(ui.available_width(), 34.0))
}

/// The symbols are only for the eye, so the label is told without them.
fn add_item(ui: &mut Ui, item: Button, label: &str) -> bool {
    let response = ui.add(item);
    describe(&response, WidgetType::Button, label);
    response.clicked()
}

/// Something that happens once. The menu closes.
pub fn menu_item(ui: &mut Ui, symbol: &'static str, label: &str) -> bool {
    let clicked = add_item(ui, item(ui, Some(Mark::Symbol(symbol)), label, colors(ui).text), label);
    if clicked {
        close_menu(ui);
    }
    clicked
}

pub fn menu_danger(ui: &mut Ui, symbol: &'static str, label: &str) -> bool {
    let clicked = add_item(ui, item(ui, Some(Mark::Symbol(symbol)), label, colors(ui).danger), label);
    if clicked {
        close_menu(ui);
    }
    clicked
}

/// Shows a check mark, and closes the menu unless several can be chosen.
pub fn menu_choice(ui: &mut Ui, mark: Option<Mark>, label: &str, is_chosen: bool, closes: bool) -> bool {
    let check = RichText::new(if is_chosen { icon::CHECK } else { "" }).font(symbols(14.0)).color(colors(ui).primary);
    let response = ui.add(item(ui, mark, label, colors(ui).text).right_text(check));
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, is_chosen, label));
    let clicked = response.clicked();
    if clicked && closes {
        close_menu(ui);
    }
    clicked
}

pub fn menu_hint(ui: &mut Ui, label: &str, hint: &str) -> bool {
    let hint = RichText::new(hint).font(text(13.0)).color(colors(ui).muted);
    let clicked = add_item(ui, item(ui, None, label, colors(ui).text).right_text(hint), label);
    if clicked {
        close_menu(ui);
    }
    clicked
}

pub fn submenu(ui: &mut Ui, symbol: &'static str, label: &str, content: impl FnOnce(&mut Ui)) {
    let config = egui::containers::menu::MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside);
    let arrow = RichText::new(icon::RIGHT).font(symbols(11.0)).color(colors(ui).muted);
    let button = item(ui, Some(Mark::Symbol(symbol)), label, colors(ui).text).right_text(arrow);
    let (response, _) = egui::containers::menu::SubMenuButton::from_button(button).config(config).ui(ui, |ui| fill_menu(ui, content));
    describe(&response, WidgetType::Button, label);
}

pub fn close_menu(ui: &Ui) {
    Popup::close_all(ui.ctx());
}

/// A box around rows that belong together.
pub fn list_frame(ui: &Ui) -> Frame {
    let c = colors(ui);
    Frame::new().fill(c.card).stroke(Stroke::new(1.0, c.line)).corner_radius(CornerRadius::same(c.round(12)))
}

// -------------------------------------------------------- parts of a page

/// The views of one page next to each other.
pub fn tab_row<T: Copy + PartialEq>(ui: &mut Ui, tabs: &[(T, &str)], current: &mut T) -> bool {
    let c = colors(ui);
    let before = *current;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (tab, label) in tabs {
            let is_current = tab == current;
            let galley = one_line(ui, label, if is_current { bold(14.0) } else { text(14.0) }, if is_current { c.on_soft } else { c.muted }, 200.0);
            let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 24.0, 34.0), Sense::click());
            describe(&response, WidgetType::Button, label);
            if is_current || response.hovered() {
                ui.painter().rect_filled(rect, c.round(8), if is_current { c.soft } else { c.hover });
            }
            ui.painter().galley(rect.center() - galley.size() / 2.0, galley, c.text);
            focus_ring(ui, &response, 8);
            if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                *current = *tab;
            }
        }
    });
    before != *current
}

/// A box with a title, across the page.
pub fn section<R>(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui) -> R) -> R {
    let inner = list_frame(ui).inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 9.0;
        if !title.is_empty() {
            let galley = one_line(ui, title, bold(15.0), colors(ui).text, ui.available_width());
            ui.label(galley);
        }
        content(ui)
    });
    ui.add_space(6.0);
    inner.inner
}

pub fn note_line(ui: &mut Ui, content: &str) {
    let color = colors(ui).muted;
    ui.add(egui::Label::new(RichText::new(content).font(text(13.5)).color(color)).wrap());
}

/// Everything below the title of a page.
pub fn scrolled(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.set_max_width(ui.available_width() - super::cards::SCROLL_BAR);
        content(ui);
        ui.add_space(20.0);
    });
}

/// One month to choose a day from. Returns the chosen one.
pub fn calendar(ui: &mut Ui, month: &mut NaiveDate, current: NaiveDate) -> Option<NaiveDate> {
    const CELL: Vec2 = vec2(35.0, 30.0);
    let mut chosen = None;
    let c = colors(ui);
    ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
    ui.spacing_mut().interact_size.y = 18.0;
    ui.horizontal(|ui| {
        if icon_button(ui, icon::LEFT, "Previous month", false).clicked() {
            *month = *month - Months::new(1);
        }
        let label = RichText::new(month.format("%B %Y").to_string()).font(bold(14.0));
        ui.add_sized([CELL.x * 7.0 - 72.0, 34.0], egui::Label::new(label));
        if icon_button(ui, icon::RIGHT, "Next month", false).clicked() {
            *month = *month + Months::new(1);
        }
    });
    ui.horizontal(|ui| {
        for name in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] {
            let (rect, _) = ui.allocate_exact_size(vec2(CELL.x, 18.0), Sense::hover());
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, name, text(12.5), c.muted);
        }
    });
    let first = *month - Days::new(month.weekday().num_days_from_monday().into());
    for week in 0..6 {
        ui.horizontal(|ui| {
            for weekday in 0..7 {
                let day = first + Days::new(week * 7 + weekday);
                let (rect, response) = ui.allocate_exact_size(CELL, Sense::click());
                describe(&response, WidgetType::Button, &day.format("%-d %B %Y").to_string());
                let is_chosen = day == current;
                if is_chosen {
                    ui.painter().rect_filled(rect.shrink(1.0), c.round(8), c.primary);
                } else if response.hovered() || response.has_focus() {
                    ui.painter().rect_filled(rect.shrink(1.0), c.round(8), c.hover_strong);
                }
                let color = match () {
                    _ if is_chosen => c.on_primary,
                    _ if day == today() => c.primary,
                    _ if day.month() != month.month() || day < today() => c.muted,
                    _ => c.text,
                };
                let font = if day == today() { bold(13.5) } else { text(13.5) };
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, day.day().to_string(), font, color);
                if response.clicked() {
                    chosen = Some(day);
                }
            }
        });
    }
    chosen
}
