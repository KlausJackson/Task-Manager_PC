//! Tables between the lines of a note. A click writes into a cell, a right click has everything else.
//!
//! Only the open cell is a text field. All others are painted, so a long table costs next to nothing.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use egui::text_edit::TextEditState;
use egui::{pos2, vec2, Align2, CornerRadius, CursorIcon, Frame, Galley, Id, Key, Margin, Modifiers, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, WidgetType};
use task_core::{best_widths, Grid, Words};

use super::objects;
use super::theme::{bold, colors, icon, symbols, text};
use super::widgets::*;

const PAD: egui::Vec2 = vec2(11.0, 7.0);
const LINE: f32 = 23.0;
/// What the text is lower than the top of its line, to be in the middle of it.
const SINK: f32 = 1.5;
const CHECK: f32 = 26.0;
const NARROWEST: f32 = 40.0;
/// A column that follows its text wraps from here on.
const WIDEST: f32 = 280.0;
/// Free space around the table. Below it is a place to add a row.
const GAP: f32 = 6.0;
const ADD: f32 = 20.0;

pub enum Event {
    /// Write into this cell, or stop writing.
    Edit(Option<(usize, usize)>),
    /// `is_step` can be undone on its own.
    Change { table: Grid, is_step: bool },
    Object(objects::Event),
}

pub struct Editing {
    pub row: usize,
    pub column: usize,
    /// It gets the keyboard in the next frame.
    is_new: bool,
    is_changed: bool,
}

impl Editing {
    pub fn new((row, column): (usize, usize)) -> Self {
        Self { row, column, is_new: true, is_changed: false }
    }
}

/// Where everything is, measured from the corner of the table.
struct Layout {
    key: u64,
    widths: Vec<f32>,
    /// Where columns and rows begin, and where the last one ends.
    lefts: Vec<f32>,
    tops: Vec<f32>,
}

fn job(content: &str, is_heading: bool, is_done: bool, width: f32, ui: &Ui) -> LayoutJob {
    let c = colors(ui);
    let mut format = TextFormat::simple(if is_heading { bold(14.5) } else { text(14.5) }, if is_done { c.muted } else { c.text });
    format.line_height = Some(LINE);
    format.valign = egui::Align::Center;
    if is_done {
        format.strikethrough = Stroke::new(1.0, c.muted);
    }
    let mut job = LayoutJob::single_section(content.to_owned(), format);
    job.wrap.max_width = width.max(8.0);
    job
}

fn text_width(ui: &Ui, content: &str, is_heading: bool) -> f32 {
    let font = if is_heading { bold(14.5) } else { text(14.5) };
    ui.fonts_mut(|fonts| content.chars().map(|letter| fonts.glyph_width(&font, letter)).sum())
}

/// What a cell needs besides its text.
fn around(table: &Grid, column: usize) -> f32 {
    let has_check = table.rows.iter().any(|row| row[column].done.is_some());
    2.0 * PAD.x + if has_check { CHECK } else { 0.0 } + 2.0
}

fn words(ui: &Ui, table: &Grid, column: usize) -> Vec<Words> {
    let of = |(index, row): (usize, &Vec<task_core::Cell>)| row[column].text.split('\n').map(|line| line.split_whitespace().map(|word| text_width(ui, word, table.heading && index == 0)).collect()).collect();
    table.rows.iter().enumerate().map(of).collect()
}

fn widths(ui: &Ui, table: &Grid, room: f32) -> Vec<f32> {
    let space = text_width(ui, " ", false);
    let mut least = Vec::new();
    let mut widths = Vec::new();
    for (column, chosen) in table.widths.iter().enumerate() {
        let around = around(table, column);
        let words = words(ui, table, column);
        let word = words.iter().flatten().flatten().copied().fold(0.0, f32::max) + around;
        let line = words.iter().flatten().map(|line| line.iter().sum::<f32>() + space * line.len().saturating_sub(1) as f32).fold(0.0, f32::max) + around;
        least.push(chosen.unwrap_or(word).min(word).max(NARROWEST));
        // Never narrower than a word, unless somebody wants it.
        widths.push(chosen.map_or_else(|| line.min(WIDEST).max(word).max(72.0), |width| width.max(NARROWEST)));
    }
    let (all, needed) = (widths.iter().sum::<f32>(), least.iter().sum::<f32>());
    if all > room {
        if needed < room {
            // The ones that can wrap give the most.
            let part = (room - needed) / (all - needed);
            widths.iter_mut().zip(&least).for_each(|(width, least)| *width = least + (*width - least) * part);
        } else {
            widths = least.iter().map(|width| width * room / needed).collect();
        }
    }
    widths.iter().map(|width| width.floor()).collect()
}

fn layout(ui: &Ui, id: Id, table: &Grid, room: f32) -> Arc<Layout> {
    let mut hasher = DefaultHasher::new();
    (table.heading, room.to_bits(), ui.ctx().pixels_per_point().to_bits()).hash(&mut hasher);
    table.widths.iter().for_each(|width| width.map(f32::to_bits).hash(&mut hasher));
    table.rows.hash(&mut hasher);
    text_width(ui, "mg0", false).to_bits().hash(&mut hasher); // another font
    let key = hasher.finish();
    let id = id.with("layout");
    if let Some(known) = ui.data(|data| data.get_temp::<Arc<Layout>>(id)).filter(|known| known.key == key) {
        return known;
    }
    let widths = widths(ui, table, room);
    let mut lefts = vec![0.0];
    widths.iter().for_each(|width| lefts.push(lefts[lefts.len() - 1] + width));
    let mut tops = vec![0.0];
    for (index, row) in table.rows.iter().enumerate() {
        let height = row.iter().zip(&widths).map(|(cell, width)| {
            if cell.text.is_empty() {
                return LINE;
            }
            let inside = width - 2.0 * PAD.x - if cell.done.is_some() { CHECK } else { 0.0 };
            ui.fonts_mut(|fonts| fonts.layout_job(job(&cell.text, table.heading && index == 0, false, inside, ui))).size().y
        }).fold(LINE, f32::max);
        tops.push((tops[index] + height + 2.0 * PAD.y).round());
    }
    let layout = Arc::new(Layout { key, widths, lefts, tops });
    ui.data_mut(|data| data.insert_temp(id, layout.clone()));
    layout
}

pub fn height(ui: &Ui, id: Id, table: &Grid, room: f32) -> f32 {
    layout(ui, id, table, room).tops[table.rows.len()] + GAP + ADD
}

/// Widths with which the table is as low as it can be.
fn fitted(ui: &Ui, table: &Grid, room: f32) -> Vec<Option<f32>> {
    let around: Vec<f32> = (0..table.columns()).map(|column| around(table, column) + 1.0).collect();
    let cells: Vec<Vec<Words>> = (0..table.columns()).map(|column| words(ui, table, column)).collect();
    let best = best_widths(&cells, text_width(ui, " ", false), room - around.iter().sum::<f32>());
    best.iter().zip(&around).map(|(width, around)| Some((width + around).ceil().max(NARROWEST))).collect()
}

fn paste(content: &str) -> Option<Vec<Vec<String>>> {
    if !content.contains('\t') {
        return Grid::from_markdown(content).map(|table| table.rows.into_iter().map(|row| row.into_iter().map(|cell| cell.text).collect()).collect());
    }
    Some(content.trim_end_matches(['\n', '\r']).lines().map(|line| line.split('\t').map(|cell| cell.trim().trim_matches('"').to_owned()).collect()).collect())
}

/// `row` is all of the line in the note.
pub fn show(ui: &mut Ui, row: Rect, id: Id, table: &Grid, editing: Option<&mut Editing>, is_selected: bool) -> Vec<Event> {
    let c = colors(ui);
    let mut events = Vec::new();
    ui.interact(row, id.with("free"), Sense::click());
    let layout = layout(ui, id, table, row.width());
    let corner = row.min + vec2(0.0, GAP / 2.0);
    let (rows, columns) = (table.rows.len(), table.columns());
    let place = Rect::from_min_size(corner, vec2(layout.lefts[columns], layout.tops[rows]));
    if !ui.is_rect_visible(row) && editing.is_none() {
        return events;
    }
    let cell_rect = |row: usize, column: usize| Rect::from_min_max(corner + vec2(layout.lefts[column], layout.tops[row]), corner + vec2(layout.lefts[column + 1], layout.tops[row + 1]));
    let cell_at = |pos: Pos2| -> (usize, usize) {
        let find = |edges: &[f32], at: f32| edges.partition_point(|edge| *edge <= at).saturating_sub(1).min(edges.len() - 2);
        (find(&layout.tops, pos.y - corner.y), find(&layout.lefts, pos.x - corner.x))
    };
    let response = ui.interact(place, id, Sense::click()).on_hover_cursor(CursorIcon::Text);
    describe(&response, WidgetType::Button, "Table");

    // The paper, the heading and the lines.
    let radius = c.round(9);
    let place_width = row.width();
    ui.painter().rect_filled(place, radius, c.card);
    if table.heading {
        let bottom = if rows == 1 { radius } else { 0 };
        ui.painter().rect_filled(cell_rect(0, 0).union(cell_rect(0, columns - 1)), CornerRadius { nw: radius, ne: radius, sw: bottom, se: bottom }, c.hover_strong);
    }
    let pointer = response.hover_pos();
    let over = pointer.map(cell_at);
    let view = ui.clip_rect();
    let first = layout.tops.partition_point(|top| corner.y + top < view.top()).saturating_sub(1).min(rows - 1);
    let last = layout.tops.partition_point(|top| corner.y + top < view.bottom()).min(rows);
    if let Some((row, _)) = over.filter(|(row, _)| *row > 0 || !table.heading) {
        ui.painter().rect_filled(cell_rect(row, 0).union(cell_rect(row, columns - 1)).shrink(1.0), 0, c.hover);
    }
    for row in first..last {
        for column in 0..columns {
            let cell = &table.rows[row][column];
            let rect = cell_rect(row, column);
            let mut inside = rect.shrink2(PAD);
            if let Some(done) = cell.done {
                let check = Rect::from_min_size(inside.min + vec2(0.0, 2.5), egui::Vec2::splat(18.0));
                let label = if cell.text.is_empty() { format!("Row {}", row + 1) } else { cell.text.clone() };
                let response = check_at(ui, check, id.with(("check", row, column)), done, &label);
                context_menu(&response, |ui| cell_menu(ui, table, (row, column), place_width, &mut events));
                if response.clicked() {
                    let mut table = table.clone();
                    table.rows[row][column].done = Some(!done);
                    events.push(Event::Change { table, is_step: true });
                }
                inside.min.x += CHECK;
            }
            if cell.text.is_empty() || editing.as_ref().is_some_and(|at| (at.row, at.column) == (row, column)) {
                continue;
            }
            let galley: Arc<Galley> = ui.painter().layout_job(job(&cell.text, table.heading && row == 0, cell.done == Some(true), inside.width(), ui));
            ui.painter().with_clip_rect(rect.intersect(view)).galley(inside.min + vec2(0.0, SINK), galley, c.text);
        }
    }
    let line = Stroke::new(1.0, c.line);
    for top in &layout.tops[1..rows] {
        ui.painter().hline(place.x_range().shrink(1.0), corner.y + top, line);
    }
    for left in &layout.lefts[1..columns] {
        ui.painter().vline(corner.x + left, place.y_range(), line);
    }
    ui.painter().rect_stroke(place, radius, if is_selected { Stroke::new(2.0, c.primary) } else { line }, StrokeKind::Inside);

    // The lines between columns can be pulled.
    for column in 0..columns {
        let at = corner.x + layout.lefts[column + 1];
        let grip = ui.interact(Rect::from_x_y_ranges(at - 4.0..=at + 4.0, place.y_range()), id.with(("width", column)), Sense::click_and_drag());
        describe(&grip, WidgetType::Slider, &format!("Width of column {}", column + 1));
        if grip.hovered() || grip.dragged() {
            ui.painter().vline(at, place.y_range(), Stroke::new(2.0, c.primary));
        }
        if let Some(pos) = grip.interact_pointer_pos().filter(|_| grip.dragged()) {
            let mut table = table.clone();
            table.widths[column] = Some((pos.x - corner.x - layout.lefts[column]).clamp(NARROWEST, row.width()).round());
            if table.widths[column] != Some(layout.widths[column]) || grip.drag_started() {
                events.push(Event::Change { table, is_step: grip.drag_started() });
            }
        }
        if grip.double_clicked() {
            let mut table = table.clone();
            table.widths[column] = None;
            events.push(Event::Change { table, is_step: true });
        }
        grip.on_hover_cursor(CursorIcon::ResizeHorizontal);
    }

    // One more row or column.
    let near = ui.input(|input| input.pointer.hover_pos()).is_some_and(|pos| place.expand2(vec2(30.0, ADD + 2.0)).contains(pos) && view.contains(pos)) && !egui::Popup::is_any_open(ui.ctx());
    let below = Rect::from_min_size(place.left_bottom() + vec2(0.0, 3.0), vec2(place.width(), ADD - 5.0));
    let beside = Rect::from_min_size(place.right_top() + vec2(6.0, 0.0), vec2(ADD - 5.0, place.height()));
    for (rect, label, is_row) in [(below, "Add a row", true), (beside, "Add a column", false)] {
        let response = ui.interact(rect, id.with(label), Sense::click());
        describe(&response, WidgetType::Button, label);
        if near {
            ui.painter().rect_filled(rect, c.round(5), if response.hovered() { c.soft } else { c.hover });
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon::ADD, symbols(10.0), if response.hovered() { c.on_soft } else { c.muted });
        }
        if response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label).clicked() {
            let mut table = table.clone();
            let is_added = if is_row { table.insert_row(rows) } else { table.insert_column(columns) };
            if is_added {
                events.push(Event::Change { table, is_step: true });
                events.push(Event::Edit(Some(if is_row { (rows, 0) } else { (0, columns) })));
            }
        }
    }

    // Where the menu was opened.
    let target = id.with("menu");
    let is_right_click = ui.input(|input| input.pointer.secondary_pressed());
    if let Some(pos) = ui.input(|input| input.pointer.interact_pos()).filter(|pos| is_right_click && place.contains(*pos)) {
        ui.data_mut(|data| data.insert_temp(target, cell_at(pos)));
    }
    let at = ui.data(|data| data.get_temp::<(usize, usize)>(target)).unwrap_or_default();
    let at = (at.0.min(rows - 1), at.1.min(columns - 1));
    let room = row.width();
    context_menu(&response, |ui| cell_menu(ui, table, at, room, &mut events));

    if let Some(editing) = editing {
        if editing.row >= rows || editing.column >= columns {
            events.push(Event::Edit(None));
        } else if let Some(field) = write(ui, id, table, editing, cell_rect(editing.row, editing.column), &mut events) {
            context_menu(&field, |ui| cell_menu(ui, table, at, room, &mut events));
        }
    }
    if response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            events.push(Event::Edit(Some(cell_at(pos))));
        }
    }
    events
}

/// The text field of the open cell.
fn write(ui: &mut Ui, id: Id, table: &Grid, editing: &mut Editing, rect: Rect, events: &mut Vec<Event>) -> Option<egui::Response> {
    let c = colors(ui);
    let field = id.with("write");
    let (row, column) = (editing.row, editing.column);
    let cell = &table.rows[row][column];
    if std::mem::take(&mut editing.is_new) {
        let end = CCursor::new(cell.text.chars().count());
        let mut state = TextEditState::default();
        state.cursor.set_char_range(Some(CCursorRange::one(end)));
        state.store(ui.ctx(), field);
        ui.memory_mut(|memory| memory.request_focus(field));
        ui.scroll_to_rect(rect.expand(8.0), None);
    } else if !ui.memory(|memory| memory.has_focus(field)) && !egui::Popup::is_any_open(ui.ctx()) {
        events.push(Event::Edit(None));
        return None;
    }

    let (rows, columns) = (table.rows.len(), table.columns());
    let pressed = |modifiers, key| ui.input_mut(|input| input.consume_key(modifiers, key));
    let has_one_line = !cell.text.contains('\n') && rect.height() < 2.0 * LINE + 2.0 * PAD.y;
    let to = if pressed(Modifiers::NONE, Key::Escape) {
        events.push(Event::Edit(None));
        return None;
    } else if pressed(Modifiers::SHIFT, Key::Tab) {
        if column > 0 { Some((row, column - 1)) } else { row.checked_sub(1).map(|row| (row, columns - 1)) }
    } else if pressed(Modifiers::NONE, Key::Tab) {
        Some(if column + 1 < columns { (row, column + 1) } else { (row + 1, 0) })
    } else if !ui.input(|input| input.modifiers.shift) && pressed(Modifiers::NONE, Key::Enter) {
        Some((row + 1, column))
    } else if has_one_line && pressed(Modifiers::NONE, Key::ArrowUp) {
        Some((row.saturating_sub(1), column))
    } else if has_one_line && row + 1 < rows && pressed(Modifiers::NONE, Key::ArrowDown) {
        Some((row + 1, column))
    } else {
        None
    };
    if let Some(to) = to {
        // Past the end there is a new row.
        if to.0 == rows {
            let mut table = table.clone();
            if table.insert_row(rows) {
                events.push(Event::Change { table, is_step: true });
            }
        }
        events.push(Event::Edit(Some(to)));
        return None;
    }
    // Cells from another program go into cells.
    let cells = ui.input_mut(|input| {
        let index = input.events.iter().position(|event| matches!(event, egui::Event::Paste(content) if paste(content).is_some()))?;
        let egui::Event::Paste(content) = input.events.remove(index) else { return None };
        paste(&content)
    });
    if let Some(cells) = cells {
        let mut table = table.clone();
        table.fill(row, column, &cells);
        events.push(Event::Change { table, is_step: true });
        return None;
    }

    let is_heading = table.heading && row == 0;
    let mut inside = rect.shrink2(PAD);
    if cell.done.is_some() {
        inside.min.x += CHECK;
    }
    ui.painter().add(Shape::rect_filled(Rect::from_min_max(pos2(inside.left() - 4.0, rect.top() + 2.0), rect.max - vec2(2.0, 2.0)), 3, c.raised));
    ui.painter().rect_stroke(rect, 3, Stroke::new(2.0, c.primary), StrokeKind::Inside);
    let mut content = cell.text.clone();
    let width = inside.width();
    let mut layouter = |ui: &Ui, buffer: &dyn egui::TextBuffer, _: f32| {
        let job = job(buffer.as_str(), is_heading, false, width, ui);
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let mut child = ui.new_child(UiBuilder::new().max_rect(inside.translate(vec2(0.0, SINK))));
    let edit = TextEdit::multiline(&mut content).id(field).frame(Frame::NONE.inner_margin(Margin::ZERO)).desired_width(width).desired_rows(1).lock_focus(true).char_limit(5000);
    let response = child.add(edit.min_size(vec2(width, inside.height())).layouter(&mut layouter));
    if content != cell.text {
        let mut table = table.clone();
        table.rows[row][column].text = content;
        events.push(Event::Change { table, is_step: !std::mem::replace(&mut editing.is_changed, true) });
    }
    Some(response)
}

fn cell_menu(ui: &mut Ui, table: &Grid, (row, column): (usize, usize), room: f32, events: &mut Vec<Event>) {
    let mut change = |change: &dyn Fn(&mut Grid)| {
        let mut table = table.clone();
        change(&mut table);
        events.push(Event::Edit(None));
        events.push(Event::Change { table, is_step: true });
    };
    let has_check = table.rows[row][column].done.is_some();
    if menu_choice(ui, Some(Mark::Symbol(icon::TASK)), "Check box in this cell", has_check, true) {
        change(&|table| table.rows[row][column].done = if has_check { None } else { Some(false) });
    }
    if menu_item(ui, icon::TASK, "Check boxes in this column, on or off") {
        change(&|table| table.toggle_checks(column));
    }
    ui.separator();
    if menu_item(ui, icon::FIT, "Auto resize: as few lines as possible") {
        let widths = fitted(ui, table, room);
        change(&|table| table.widths.clone_from(&widths));
    }
    if menu_hint(ui, "Widths follow the text", "Double-click") {
        change(&|table| table.widths.fill(None));
    }
    if menu_choice(ui, None, "First row is a heading", table.heading, true) {
        change(&|table| table.heading = !table.heading);
    }
    ui.separator();
    submenu(ui, icon::ADD, "Insert", |ui| {
        if menu_hint(ui, "Row above", "") {
            change(&|table| { table.insert_row(row); });
        }
        if menu_hint(ui, "Row below", "") {
            change(&|table| { table.insert_row(row + 1); });
        }
        if menu_hint(ui, "Column on the left", "") {
            change(&|table| { table.insert_column(column); });
        }
        if menu_hint(ui, "Column on the right", "") {
            change(&|table| { table.insert_column(column + 1); });
        }
    });
    if table.rows.len() > 1 && menu_danger(ui, icon::TRASH, "Delete this row") {
        change(&|table| table.remove_row(row));
    }
    if table.columns() > 1 && menu_danger(ui, icon::TRASH, "Delete this column") {
        change(&|table| table.remove_column(column));
    }
    ui.separator();
    submenu(ui, icon::GRID, "The whole table", |ui| {
        for (label, happens) in [("Copy", objects::Event::Copy), ("Cut", objects::Event::Cut), ("Duplicate", objects::Event::Duplicate), ("Move up", objects::Event::Move { up: true }), ("Move down", objects::Event::Move { up: false })] {
            if menu_hint(ui, label, "") {
                events.push(Event::Edit(None));
                events.push(Event::Object(happens));
            }
        }
        ui.separator();
        if menu_danger(ui, icon::TRASH, "Delete the table") {
            events.push(Event::Edit(None));
            events.push(Event::Object(objects::Event::Delete));
        }
    });
}
