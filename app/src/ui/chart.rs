//! Bars, heatmaps and the like, drawn with a few shapes.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use egui::{pos2, vec2, Align2, Color32, CursorIcon, Rect, Response, RichText, Sense, Stroke, Ui};
use task_core::Day;

use super::theme::{bold, colors, mix, text};
use super::time::today;
use super::widgets::{button, calendar, icon_button, menu, one_line, Kind};

pub fn day_of(date: NaiveDate) -> Day {
    (date - NaiveDate::default()).num_days()
}

pub fn date_of(day: Day) -> NaiveDate {
    NaiveDate::default() + chrono::TimeDelta::days(day.clamp(-100_000, 1_000_000))
}

pub fn this_day() -> Day {
    day_of(today())
}

/// "Today", "Mon, 28 Dec"
pub fn day_name(day: Day) -> String {
    match day - this_day() {
        -1 => "Yesterday".into(),
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        1..300 | -60..0 => date_of(day).format("%a, %-d %b").to_string(),
        _ => date_of(day).format("%-d %b %Y").to_string(),
    }
}

/// "1.5 h"
pub fn hours(hours: f32) -> String {
    let hours = hours + 0.0; // never "-0"
    if hours.fract().abs() < 0.05 { format!("{hours:.0} h") } else { format!("{hours:.1} h") }
}

/// How much of something is done, from 0 to 1.
pub fn bar(ui: &mut Ui, width: f32, part: f32, color: Color32) -> Response {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 8.0), Sense::hover());
    ui.painter().rect_filled(rect, 4, c.hover_strong);
    if part > 0.0 {
        ui.painter().rect_filled(rect.with_max_x(rect.left() + (rect.width() * part.min(1.0)).max(6.0)), 4, color);
    }
    response
}

/// A button with a calendar. True if another day was chosen.
pub fn day_button(ui: &mut Ui, label: &str, day: &mut Option<Day>, can_be_empty: bool) -> bool {
    let shown = day.map_or_else(|| label.to_string(), |day| format!("{label}: {}", day_name(day)));
    let response = button(ui, Kind::Plain, Some(super::icon::CLOCK), &shown);
    let id = response.id.with("month");
    let before = *day;
    menu(&response, |ui| {
        let current = day.map_or_else(today, date_of);
        let mut month = ui.data_mut(|data| *data.get_temp_mut_or(id, current.with_day(1).unwrap_or(current)));
        if let Some(chosen) = calendar(ui, &mut month, current) {
            *day = Some(day_of(chosen));
            super::widgets::close_menu(ui);
        }
        if can_be_empty && day.is_some() && button(ui, Kind::Plain, None, "No date").clicked() {
            *day = None;
            super::widgets::close_menu(ui);
        }
        ui.data_mut(|data| data.insert_temp(id, month));
    });
    before != *day
}

/// One column for each value, with its name below. The names may be long.
pub fn columns(ui: &mut Ui, values: &[(String, f32)], height: f32, show: impl Fn(f32) -> String) {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let top = values.iter().map(|(_, value)| *value).fold(0.0, f32::max);
    if values.is_empty() || top <= 0.0 {
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Nothing yet", text(13.5), c.muted);
        return;
    }
    let plot = rect.with_max_y(rect.bottom() - 22.0).with_min_y(rect.top() + 18.0);
    let step = plot.width() / values.len() as f32;
    let every = (46.0 / step).ceil().max(1.0) as usize;
    ui.painter().hline(plot.x_range(), plot.bottom(), Stroke::new(1.0, c.line));
    let over = response.hover_pos().map(|pos| ((pos.x - plot.left()) / step) as usize);
    for (index, (name, value)) in values.iter().enumerate() {
        let left = plot.left() + step * index as f32;
        let high = plot.height() * value / top;
        let column = Rect::from_min_max(pos2(left + (step * 0.14).min(6.0), plot.bottom() - high), pos2(left + step - (step * 0.14).min(6.0), plot.bottom()));
        let is_over = over == Some(index);
        ui.painter().rect_filled(column, egui::CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, if is_over { c.text } else { c.primary });
        if index % every == 0 {
            let galley = one_line(ui, name, text(12.0), c.muted, step * every as f32 - 4.0);
            ui.painter().galley(pos2(left + step / 2.0 - (galley.size().x / 2.0).min(step / 2.0), plot.bottom() + 5.0), galley, c.muted);
        }
        if is_over || (values.len() <= 14 && *value > 0.0) {
            ui.painter().text(pos2(left + step / 2.0, column.top() - 2.0), Align2::CENTER_BOTTOM, show(*value), text(12.0), c.text);
        }
    }
    if let Some((name, value)) = over.and_then(|index| values.get(index)) {
        response.on_hover_text(format!("{name}: {}", show(*value)));
    }
}

/// Bars from left to right with their names in front, the largest first.
pub fn rows(ui: &mut Ui, values: &[(String, f32, Color32)], show: impl Fn(f32) -> String) {
    let c = colors(ui);
    let top = values.iter().map(|(_, value, _)| *value).fold(0.0, f32::max).max(0.0001);
    for (name, value, color) in values {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
        let label_width = (rect.width() * 0.32).min(240.0);
        let galley = one_line(ui, name, text(13.5), c.text, label_width - 10.0);
        ui.painter().galley(pos2(rect.left(), rect.center().y - galley.size().y / 2.0), galley, c.text);
        let space = rect.width() - label_width - 70.0;
        let line = Rect::from_min_size(pos2(rect.left() + label_width, rect.center().y - 6.0), vec2((space * value / top).max(2.0), 12.0));
        ui.painter().rect_filled(line, 3, *color);
        ui.painter().text(pos2(line.right() + 8.0, rect.center().y), Align2::LEFT_CENTER, show(*value), text(12.5), c.muted);
        response.on_hover_text(name);
    }
}

/// A square for each day, a column for each week. Returns the day under the pointer.
pub fn heatmap(ui: &mut Ui, values: &BTreeMap<Day, f32>, first: Day, last: Day, top: f32, tip: impl Fn(Day, f32) -> String) -> Option<Day> {
    const SIZE: f32 = 15.0;
    let c = colors(ui);
    let first = first - (first + 3).rem_euclid(7);
    let weeks = (last - first) / 7 + 1;
    let step = SIZE + 3.0;
    let (rect, response) = ui.allocate_exact_size(vec2(34.0 + weeks as f32 * step, 18.0 + 7.0 * step), Sense::click());
    for (row, name) in [(0, "Mon"), (2, "Wed"), (4, "Fri")] {
        ui.painter().text(pos2(rect.left(), rect.top() + 18.0 + (row as f32 + 0.5) * step), Align2::LEFT_CENTER, name, text(11.5), c.muted);
    }
    let mut over = None;
    for day in first..=last {
        let (week, row) = ((day - first) / 7, (day - first) % 7);
        let square = Rect::from_min_size(pos2(rect.left() + 34.0 + week as f32 * step, rect.top() + 18.0 + row as f32 * step), vec2(SIZE, SIZE));
        let date = date_of(day);
        if date.day() == 1 || day == first && date.day() < 22 {
            ui.painter().text(pos2(square.left(), rect.top()), Align2::LEFT_TOP, date.format("%b").to_string(), text(11.5), c.muted);
        }
        let value = values.get(&day).copied().unwrap_or(0.0);
        ui.painter().rect_filled(square, 3, heat(c.hover_strong, c.primary, c.danger, value, top));
        if day == this_day() {
            ui.painter().rect_stroke(square, 3, Stroke::new(1.5, c.text), egui::StrokeKind::Outside);
        }
        if response.hover_pos().is_some_and(|pos| square.expand(1.5).contains(pos)) {
            over = Some((day, value));
        }
    }
    let (day, value) = over?;
    let response = response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip(day, value));
    response.clicked().then_some(day)
}

/// More than `top` is too much.
pub fn heat(empty: Color32, full: Color32, over: Color32, value: f32, top: f32) -> Color32 {
    match value / top.max(0.001) {
        ..=0.0 => empty,
        part if part > 1.001 => over,
        part => mix(empty, full, 0.25 + 0.75 * part),
    }
}

/// A number with what it means below it.
pub fn figure(ui: &mut Ui, value: &str, name: &str, color: Option<Color32>) {
    let c = colors(ui);
    let value = one_line(ui, value, bold(21.0), color.unwrap_or(c.text), 220.0);
    let name = one_line(ui, name, text(13.0), c.muted, 220.0);
    let (rect, _) = ui.allocate_exact_size(vec2(value.size().x.max(name.size().x) + 26.0, 50.0), Sense::hover());
    let below = pos2(rect.left(), rect.top() + 28.0);
    ui.painter().galley(rect.left_top(), value, c.text);
    ui.painter().galley(below, name, c.muted);
}

/// A small word in a colored box.
pub fn chip(ui: &mut Ui, label: &str, color: Color32) {
    let galley = one_line(ui, label, bold(12.0), color, 260.0);
    let (rect, _) = ui.allocate_exact_size(galley.size() + vec2(16.0, 8.0), Sense::hover());
    ui.painter().rect_filled(rect, colors(ui).round(7), mix(colors(ui).card.to_opaque(), color, 0.16));
    ui.painter().galley(rect.min + vec2(8.0, 4.0), galley, color);
}

/// Cells of a table. The first one gets what the others leave.
pub fn table(ui: &mut Ui, head: &[&str], widths: &[f32], lines: impl Iterator<Item = Vec<(String, Option<Color32>)>>) -> Option<usize> {
    let c = colors(ui);
    let rest = (ui.available_width() - widths.iter().sum::<f32>()).max(90.0);
    let mut clicked = None;
    let line = |ui: &mut Ui, cells: Vec<(String, Option<Color32>)>, is_head: bool| {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), if is_head { Sense::hover() } else { Sense::click() });
        if response.hovered() && !is_head {
            ui.painter().rect_filled(rect, c.round(6), c.hover);
        }
        let mut left = rect.left() + 6.0;
        for (index, (cell, color)) in cells.iter().enumerate() {
            let width = if index == 0 { rest } else { widths[index - 1] };
            let color = color.unwrap_or(if is_head { c.muted } else { c.text });
            let galley = one_line(ui, cell, if is_head { bold(12.5) } else { text(13.5) }, color, width - 10.0);
            ui.painter().galley(pos2(left, rect.center().y - galley.size().y / 2.0), galley, color);
            left += width;
        }
        if is_head {
            ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, c.line));
        }
        response.clicked()
    };
    line(ui, head.iter().map(|name| (name.to_string(), None)).collect(), true);
    for (index, cells) in lines.enumerate() {
        if line(ui, cells, false) {
            clicked = Some(index);
        }
    }
    clicked
}

/// Says something on the left and lets it be thrown away on the right.
pub fn removable(ui: &mut Ui, label: &str, hint: &str) -> bool {
    let mut is_gone = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).font(text(14.0)));
        ui.label(RichText::new(hint).font(text(13.0)).color(colors(ui).muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            is_gone = icon_button(ui, super::icon::TRASH, &format!("Delete {label}"), false).clicked();
        });
    });
    is_gone
}
