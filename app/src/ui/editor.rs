//! One note: title, text and tasks, tags, dates and files. Saves by itself.

use std::ops::RangeInclusive;
use std::time::Duration;

use chrono::{Datelike, Days, Months, NaiveDate, Timelike};
use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use egui::text_edit::TextEditState;
use egui::{
    pos2, vec2, Align, Align2, Context, CursorIcon, DragValue, Event, Frame, Id, Key, Layout, Margin, Modifiers, Popup,
    Rect, RichText, ScrollArea, Sense, Shape, Stroke, TextBuffer, TextEdit, Ui, UiBuilder, Vec2, ViewportCommand,
    WidgetType,
};
use task_core::{Attachment, Note, NoteInput, Priority, Result, Store};

use super::dialogs::Confirm;
use super::doc::{lines_after, Doc, Line};
use super::theme::{bold, colors, icon, symbols, text};
use super::time::{ago, at, due, local, millis, now, today, HOUR, MINUTE};
use super::widgets::*;
use super::{cards, Action, Data, NewFor};

const SAVE_DELAY: f64 = 0.4;
/// Typing without a longer pause is undone at once.
const TYPING_PAUSE: f64 = 0.8;
const NOT_SAVED: &str = "Not saved";
const MAX_UNDO: usize = 200;

/// The handle and the check box in front of every line.
const GUTTER: f32 = 54.0;
/// The convert button behind every line.
const TRAIL: f32 = 40.0;
const LINE_HEIGHT: f32 = 28.0;
/// The space that stays free below the last line.
const BELOW: f32 = LINE_HEIGHT * 3.0;

pub struct Editor {
    /// `body` is only filled while saving, until then it is in `doc`.
    note: NoteInput,
    doc: Doc,
    files: Vec<Attachment>,
    is_stored: bool,
    /// When to save.
    save_at: Option<f64>,
    status: String,
    /// The part that gets the keyboard in the next frame.
    focus: Option<Focus>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_typed: f64,
    /// The lines that are being dragged to another place.
    dragged: Option<RangeInclusive<usize>>,
    picker: Option<Picker>,
}

#[derive(PartialEq)]
enum Focus {
    Title,
    /// With the caret at this character.
    Body(usize),
}

#[derive(Clone)]
struct Snapshot {
    doc: Doc,
    caret: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum DateField {
    Deadline,
    Reminder,
}

/// A date and time that is being chosen.
struct Picker {
    month: NaiveDate,
    day: NaiveDate,
    hour: u32,
    minute: u32,
    error: &'static str,
}

fn body_id() -> Id {
    Id::new("note body")
}

impl Editor {
    pub fn open(note: Note) -> Self {
        let status = format!("Edited {}", ago(note.edited_at).to_lowercase());
        let doc = Doc::new(&note.body);
        let input = NoteInput {
            id: note.id,
            title: note.title,
            body: Vec::new(),
            is_pinned: note.is_pinned,
            priority: note.priority,
            deadline: note.deadline,
            reminder: note.reminder,
            group_id: note.group_id,
            tag_ids: note.tag_ids,
        };
        Self::new(input, doc, note.attachments, status)
    }

    /// A new note. It is stored once there is something in it.
    pub fn create(group_id: Option<String>, tag: Option<String>) -> Self {
        let id = uuid::Uuid::new_v4().to_string();
        let note = NoteInput { id, group_id, tag_ids: tag.into_iter().collect(), ..NoteInput::default() };
        let mut editor = Self::new(note, Doc::new(&[]), Vec::new(), String::new());
        editor.is_stored = false;
        editor.focus = Some(Focus::Title);
        editor
    }

    fn new(note: NoteInput, doc: Doc, files: Vec<Attachment>, status: String) -> Self {
        Self {
            note,
            doc,
            files,
            is_stored: true,
            save_at: None,
            status,
            focus: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last_typed: 0.0,
            dragged: None,
            picker: None,
        }
    }

    pub fn id(&self) -> &str {
        &self.note.id
    }

    pub fn is_stored(&self) -> bool {
        self.is_stored
    }

    // -------------------------------------------------------------- saving

    /// Something changed that has to be saved soon.
    pub fn touch(&mut self) {
        self.save_at = Some(f64::MAX);
        self.status.clear();
    }

    pub fn autosave(&mut self, ctx: &Context, store: &mut Store) -> Result<()> {
        let time = ctx.input(|input| input.time);
        match self.save_at {
            // Just changed: the wait starts now.
            Some(f64::MAX) => self.save_at = Some(time + SAVE_DELAY),
            Some(at) if at <= time => {
                ctx.request_repaint(); // shows "Saved"
                return self.save(store, false);
            }
            Some(_) => {}
            None => return Ok(()),
        }
        ctx.request_repaint_after(Duration::from_secs_f64(self.save_at.map_or(SAVE_DELAY, |at| at - time).max(0.01)));
        Ok(())
    }

    /// `force` stores even a blank note.
    pub fn save(&mut self, store: &mut Store, force: bool) -> Result<()> {
        let is_blank = self.note.title.trim().is_empty() && self.doc.is_blank();
        if !force && (self.save_at.is_none() || (!self.is_stored && is_blank)) {
            return Ok(());
        }
        let input = NoteInput { body: self.doc.blocks(), ..self.note.clone() };
        match store.save_note(input, now()) {
            Ok(_) => {
                self.save_at = None;
                self.is_stored = true;
                self.status = "Saved".into();
                Ok(())
            }
            Err(error) => {
                // Tried again after the next change, or when the note is closed.
                self.save_at = Some(f64::INFINITY);
                self.status = NOT_SAVED.into();
                Err(error)
            }
        }
    }

    pub fn reload_files(&mut self, store: &Store) -> Result<()> {
        self.files = store.note(&self.note.id)?.attachments;
        Ok(())
    }

    pub fn set_tag(&mut self, tag: &str, on: bool) {
        self.note.tag_ids.retain(|id| id != tag);
        if on {
            self.note.tag_ids.push(tag.into());
        }
    }

    // ------------------------------------------------------------- drawing

    pub fn show(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>) {
        self.toolbar(ui, actions);
        let height = ui.available_height();
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let top = ui.cursor().top();
            ui.set_max_width(ui.available_width() - 12.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(GUTTER);
                ui.vertical(|ui| {
                    self.pills(ui, data, actions);
                    self.attachments(ui, actions);
                });
            });
            ui.add_space(10.0);
            // The text reaches down to the end of the window, so that a click below it works too.
            let rest = height - (ui.cursor().top() - top) - 12.0;
            self.body(ui, rest.max(LINE_HEIGHT + BELOW));
        });
    }

    /// Back, the title, when it was saved, and what can be done with the note. All in one row.
    fn toolbar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        const HEIGHT: f32 = 36.0;
        let c = colors(ui);
        let full = ui.available_rect_before_wrap();
        let row = Rect::from_min_size(full.min, vec2(full.width() - 12.0, HEIGHT));
        let mut left = ui.new_child(UiBuilder::new().max_rect(row));
        if icon_button(&mut left, icon::BACK, "Back (Esc)", false).clicked() {
            actions.push(Action::Back);
        }

        let mut right = ui.new_child(UiBuilder::new().max_rect(row).layout(Layout::right_to_left(Align::Center)));
        right.spacing_mut().item_spacing.x = 4.0;
        if icon_button(&mut right, icon::TRASH, "Move to trash", false).clicked() {
            actions.push(Action::Discard);
        }
        if icon_button(&mut right, icon::CLIP, "Attach files", false).clicked() {
            actions.push(Action::PickFiles);
        }
        let tip = if self.note.is_pinned { "Unpin" } else { "Pin to top" };
        if icon_button(&mut right, icon::PIN, tip, self.note.is_pinned).clicked() {
            self.note.is_pinned = !self.note.is_pinned;
            self.touch();
        }
        let selected = self.selected_lines(ui.ctx());
        let is_task = selected.clone().all(|line| self.doc.lines[line].is_task());
        if icon_button(&mut right, icon::TASK, "Task or text, for all selected lines (Ctrl+L)", is_task).clicked() {
            self.convert(ui.ctx(), selected);
        }
        let mut end = right.min_rect().left() - 10.0;
        // In a narrow window the title needs the space more, unless something is wrong.
        let status = one_line(ui, &self.status, text(13.0), c.muted, 200.0);
        let is_narrow = row.width() < 600.0;
        if !is_narrow || self.status == NOT_SAVED {
            ui.painter().galley(pos2(end - status.size().x, row.center().y - status.size().y / 2.0), status.clone(), c.muted);
            // Always the same space, so that the title is not wrapped anew whenever the note is saved.
            let widest = one_line(ui, "Edited 59 minutes ago", text(13.0), c.muted, 200.0);
            end -= status.size().x.max(if is_narrow { 0.0 } else { widest.size().x }) + 16.0;
        }

        let line = ui.fonts_mut(|fonts| fonts.row_height(&bold(24.0)));
        let max_title = line * 3.0 + 1.0;
        let start = pos2(row.left() + GUTTER, row.top() + (HEIGHT - line) / 2.0);
        let place = Rect::from_min_max(start, pos2(end.max(start.x + 80.0), start.y + max_title));
        let mut middle = ui.new_child(UiBuilder::new().max_rect(place));
        ScrollArea::vertical().id_salt("title").max_height(max_title).show(&mut middle, |ui| self.title(ui));
        let bottom = middle.min_rect().bottom().max(row.bottom());
        ui.allocate_space(vec2(full.width(), bottom - full.top()));
        ui.add_space(4.0);
    }

    fn title(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let id = Id::new("note title");
        if self.focus == Some(Focus::Title) {
            self.focus = None;
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        // Enter and arrow down lead to the text below.
        if ui.memory(|memory| memory.has_focus(id)) {
            let is_at_end = caret(ui.ctx(), id) >= self.note.title.chars().count();
            let leaves = ui.input_mut(|input| {
                input.consume_key(Modifiers::NONE, Key::Enter)
                    || (is_at_end && input.consume_key(Modifiers::NONE, Key::ArrowDown))
            });
            if leaves {
                self.focus = Some(Focus::Body(0));
                ui.ctx().request_repaint();
            }
        }
        let edit = TextEdit::multiline(&mut self.note.title)
            .id(id)
            .font(bold(24.0))
            .text_color(c.text)
            .hint_text("Title")
            .char_limit(500)
            .desired_rows(1)
            .desired_width(f32::INFINITY)
            .margin(Margin::ZERO)
            .frame(Frame::NONE);
        if ui.add(edit).changed() {
            if self.note.title.contains(['\n', '\r']) {
                self.note.title = self.note.title.lines().map(str::trim).collect::<Vec<_>>().join(" ");
            }
            self.touch();
        }
    }

    fn pills(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>) {
        let c = colors(ui);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(8.0);
            for tag in self.note.tag_ids.clone().iter().filter_map(|id| data.tag(id)) {
                menu(&pill(ui, Mark::tag(tag), &tag.name, "Tags", Some(c.text)), |ui| self.tag_menu(ui, data, actions));
            }
            let label = if self.note.tag_ids.is_empty() { "Add tags" } else { "Edit tags" };
            menu(&pill(ui, Mark::Symbol(icon::TAG), label, "Choose tags", None), |ui| self.tag_menu(ui, data, actions));

            let priority = self.note.priority;
            let (label, color) = match priority {
                Priority::None => ("Priority", None),
                _ => (priority_name(priority), Some(priority_color(&c, priority))),
            };
            menu(&pill(ui, Mark::Symbol(icon::FLAG), label, "Priority", color), |ui| {
                for (value, label) in PRIORITIES.into_iter().chain([(Priority::None, "No priority")]) {
                    if menu_choice(ui, None, label, value == priority, true) {
                        self.note.priority = value;
                        self.touch();
                    }
                }
            });

            let deadline = self.note.deadline;
            let label = deadline.map_or("Deadline".into(), |time| format!("Due {}", due(time)));
            let color = deadline.map(|time| if time < now() { c.danger } else { c.text });
            let response = pill(ui, Mark::Symbol(icon::CLOCK), &label, "Deadline", color);
            self.date_menu(&response, DateField::Deadline);

            let reminder = self.note.reminder;
            let label = reminder.map_or("Remind me".into(), |time| format!("Remind {}", due(time)));
            let response = pill(ui, Mark::Symbol(icon::BELL), &label, "Reminder", reminder.map(|_| c.text));
            self.date_menu(&response, DateField::Reminder);
        });
    }

    fn tag_menu(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>) {
        if let Some(tags) = cards::tag_choices(ui, &data.tags, &self.note.tag_ids) {
            self.note.tag_ids = tags;
            self.touch();
        }
        if menu_item(ui, icon::ADD, "New tag") {
            actions.push(Action::EditTag(None, NewFor::OpenNote));
        }
    }

    fn date_menu(&mut self, response: &egui::Response, field: DateField) {
        if response.clicked() {
            self.picker = None; // opens with the current value
        }
        menu(response, |ui| {
            let value = match field {
                DateField::Deadline => self.note.deadline,
                DateField::Reminder => self.note.reminder,
            };
            let presets = match field {
                DateField::Deadline => vec![("Today", at(0, 23)), ("Tomorrow", at(1, 17)), ("Next week", at(7, 17))],
                DateField::Reminder => vec![
                    ("In 10 minutes", now() + 10 * MINUTE),
                    ("In 1 hour", now() + HOUR),
                    ("This evening", at(0, 19)),
                    ("Tomorrow morning", at(1, 9)),
                    ("Next week", at(7, 9)),
                ],
            };
            let mut chosen = None;
            for (label, time) in presets.into_iter().filter(|(_, time)| *time > now()) {
                if menu_hint(ui, label, &due(time)) {
                    chosen = Some(Some(time));
                }
            }
            ui.separator();
            let picker = self.picker.get_or_insert_with(|| Picker::new(value.unwrap_or_else(|| at(1, 9))));
            if let Some(time) = picker.show(ui, field == DateField::Reminder) {
                chosen = Some(Some(time));
            }
            if value.is_some() {
                ui.separator();
                if menu_danger(ui, icon::CLOSE, "Remove") {
                    chosen = Some(None);
                }
            }
            if let Some(time) = chosen {
                match field {
                    DateField::Deadline => self.note.deadline = time,
                    DateField::Reminder => self.note.reminder = time,
                }
                self.touch();
                close_menu(ui);
            }
        });
    }

    fn attachments(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        if self.files.is_empty() {
            return;
        }
        let c = colors(ui);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(8.0);
            for file in &self.files {
                let name = one_line(ui, &file.name, text(13.5), c.text, 220.0);
                let size = one_line(ui, &file_size(file.size), text(13.0), c.muted, 80.0);
                let width = 34.0 + name.size().x + 8.0 + size.size().x + 38.0;
                let (rect, response) = ui.allocate_exact_size(vec2(width, 36.0), Sense::click());
                describe(&response, WidgetType::Button, &format!("Open {}", file.name));
                let fill = if response.hovered() || response.has_focus() { c.hovered(c.card) } else { c.card };
                ui.painter().rect(rect, 8, fill, Stroke::new(1.0, c.line), egui::StrokeKind::Inside);
                let middle = rect.center().y;
                ui.painter().text(pos2(rect.left() + 18.0, middle), Align2::CENTER_CENTER, icon::CLIP, symbols(15.0), c.muted);
                let size_left = rect.left() + 34.0 + name.size().x + 8.0;
                ui.painter().galley(pos2(rect.left() + 34.0, middle - name.size().y / 2.0), name, c.text);
                ui.painter().galley(pos2(size_left, middle - size.size().y / 2.0), size, c.muted);
                let remove = Rect::from_center_size(pos2(rect.right() - 19.0, middle), Vec2::splat(28.0));
                if icon_button_at(ui, remove, Id::new(("remove", &file.id)), icon::CLOSE, "Remove file").clicked() {
                    actions.push(Action::Ask(Box::new(Confirm {
                        title: "Remove this file?".into(),
                        text: format!("\"{}\" will be deleted from this note.", file.name),
                        button: "Remove",
                        action: Action::RemoveFile(file.id.clone()),
                    })));
                }
                if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    actions.push(Action::OpenFile(file.id.clone()));
                }
            }
        });
    }

    // ---------------------------------------------------------------- body

    /// All lines are one text field, so the mouse selects across them like in any other text.
    fn body(&mut self, ui: &mut Ui, min_height: f32) {
        let c = colors(ui);
        let id = body_id();
        let ctx = ui.ctx().clone();
        if let Some(Focus::Body(caret)) = self.focus {
            self.focus = None;
            self.set_caret(&ctx, caret);
        }
        if ctx.memory(|memory| memory.has_focus(id)) {
            self.keys(&ctx);
        }

        let full = ui.available_rect_before_wrap();
        let place = Rect::from_min_size(
            pos2(full.left() + GUTTER, full.top()),
            vec2((full.width() - GUTTER - TRAIL).max(80.0), 0.0),
        );
        // Filled in later, but behind the text.
        let behind = ui.painter().add(Shape::Noop);

        let before = self.doc.text.clone();
        let caret_before = caret(&ctx, id);
        let selection_before = selection(&ctx, id);
        let is_right_click = ui.input(|input| input.pointer.secondary_pressed());
        let mut content = std::mem::take(&mut self.doc.text);
        let lines = &self.doc.lines;
        let format = |line: Line| {
            let mut format = TextFormat::simple(text(16.0), c.text);
            format.line_height = Some(LINE_HEIGHT);
            format.valign = Align::Center;
            if line == (Line::Task { checked: true }) {
                format.color = c.muted;
                format.strikethrough = Stroke::new(1.0, c.muted);
            }
            format
        };
        let mut layouter = |ui: &Ui, buffer: &dyn TextBuffer, width: f32| {
            let current = buffer.as_str();
            let changed;
            let lines = if current == before {
                lines
            } else {
                changed = lines_after(&before, lines, current, None);
                &changed
            };
            let mut job = LayoutJob::default();
            let mut above = Line::Text;
            for (line, kind) in current.split_inclusive('\n').zip(lines) {
                // Further lines of a task look like the task.
                above = if *kind == Line::More { above } else { *kind };
                job.append(line, 0.0, format(above));
            }
            if job.sections.is_empty() {
                job.append("", 0.0, format(Line::Text));
            }
            job.wrap.max_width = width;
            ui.fonts_mut(|fonts| fonts.layout_job(job))
        };
        let output = ui
            .scope_builder(UiBuilder::new().max_rect(place), |ui| {
                TextEdit::multiline(&mut content)
                    .id(id)
                    .hint_text("Write something…")
                    .frame(Frame::NONE.inner_margin(Margin { bottom: BELOW as i8, ..Margin::ZERO }))
                    .desired_width(place.width())
                    .min_size(vec2(place.width(), min_height - BELOW))
                    .lock_focus(true)
                    .layouter(&mut layouter)
                    .show(ui)
            })
            .inner;
        self.doc.text = content;

        if is_right_click && selection_before.0 != selection_before.1 {
            // A right click opens the menu for what is selected, it does not select something else.
            select(&ctx, selection_before);
        }
        // The text field only brings the caret itself into view. With the mouse, nothing may move below it.
        let caret_now = output.cursor_range.map(|range| range.primary);
        let is_moved = caret_now.is_some_and(|caret| caret.index != caret_before) || self.doc.text != before;
        if let Some(caret) = caret_now.filter(|_| is_moved && !ui.input(|input| input.pointer.any_down())) {
            let line = output.galley.pos_from_cursor(caret).translate(output.galley_pos.to_vec2());
            ui.scroll_to_rect(line.with_max_y(line.bottom() + BELOW), None);
        }
        if self.doc.text != before {
            self.typed(&ctx, before, caret_before);
        }
        output.response.context_menu(|ui| self.context_menu(ui));

        // The galley is still the old one in the frame of a change that moves lines. The next follows at once.
        let rows = line_rects(&output.galley, output.galley_pos, full);
        if rows.len() == self.doc.lines.len() {
            self.gutter(ui, &rows, full, behind);
        } else {
            ctx.request_repaint();
        }
    }

    /// Everything around the text: handles, check boxes and convert buttons.
    fn gutter(&mut self, ui: &mut Ui, rows: &[Rect], full: Rect, behind: egui::layers::ShapeIdx) {
        let c = colors(ui);
        let ctx = ui.ctx().clone();
        let pointer = ui.input(|input| input.pointer.hover_pos()).filter(|pos| ui.clip_rect().contains(*pos));
        let is_menu_open = Popup::is_any_open(&ctx);
        let mut convert = None;

        for (index, row) in rows.iter().enumerate() {
            if !ui.is_rect_visible(*row) {
                continue;
            }
            let line = self.doc.lines[index];
            let id = body_id().with(index);
            let is_over = !is_menu_open && self.dragged.is_none() && pointer.is_some_and(|pos| row.y_range().contains(pos.y) && full.x_range().contains(pos.x));
            let middle = row.top() + LINE_HEIGHT / 2.0 - 1.5; // where the eye sees the middle of the letters

            let handle = Rect::from_center_size(pos2(full.left() + 12.0, middle), vec2(20.0, LINE_HEIGHT));
            let response = ui.interact(handle, id.with("move"), Sense::drag()).on_hover_cursor(CursorIcon::Grab);
            describe(&response, WidgetType::Button, "Move line");
            if is_over || response.dragged() {
                let color = if response.hovered() { c.text } else { c.muted };
                for x in [-2.5, 2.5] {
                    for y in [-5.0, 0.0, 5.0] {
                        ui.painter().circle_filled(handle.center() + vec2(x, y), 1.4, color);
                    }
                }
            }
            if response.drag_started() {
                self.dragged = Some(self.block_at(&ctx, index));
            }
            response.on_hover_text("Drag to move (Alt+↑ / Alt+↓)");

            let slot = Rect::from_center_size(pos2(full.left() + 35.0, middle), Vec2::splat(18.0));
            match line {
                Line::Task { checked } => {
                    if check_at(ui, slot, id.with("check"), checked, self.doc.line_text(index)).clicked() {
                        self.remember(&ctx);
                        self.doc.lines[index] = Line::Task { checked: !checked };
                        self.touch();
                    }
                }
                Line::Text if is_over => {
                    // Where the check box would be is a quick way to get one.
                    let response = ui.interact(slot.expand(3.0), id.with("make task"), Sense::click());
                    describe(&response, WidgetType::Button, "Make a task");
                    let color = if response.hovered() { c.primary } else { c.line };
                    let dashes = Shape::dashed_line(&corners(slot.shrink(1.0)), Stroke::new(1.4, color), 3.0, 2.5);
                    ui.painter().extend(dashes);
                    if response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Make this a task").clicked() {
                        convert = Some(index);
                    }
                }
                _ => {}
            }

            if is_over && line != Line::More {
                let place = Rect::from_center_size(pos2(full.right() - 18.0, middle), Vec2::splat(28.0));
                let (symbol, tip) = if line.is_task() { (icon::TEXT, "Turn into text") } else { (icon::TASK, "Turn into a task") };
                if icon_button_at(ui, place, id.with("convert"), symbol, tip).clicked() {
                    convert = Some(index);
                }
            }
        }

        if let Some(index) = convert {
            let lines = self.block_at(&ctx, index);
            self.convert(&ctx, lines);
        }
        if let Some(lines) = self.dragged.clone() {
            self.drag_lines(ui, rows, full, lines, behind);
        }
    }

    fn drag_lines(&mut self, ui: &mut Ui, rows: &[Rect], full: Rect, lines: RangeInclusive<usize>, behind: egui::layers::ShapeIdx) {
        let c = colors(ui);
        let ctx = ui.ctx().clone();
        let (pointer, is_down) = ui.input(|input| (input.pointer.interact_pos(), input.pointer.primary_down()));
        let (Some(pointer), Some(last)) = (pointer, rows.last()) else {
            self.dragged = None;
            return;
        };
        ctx.set_cursor_icon(CursorIcon::Grabbing);
        let moved = Rect::from_min_max(rows[*lines.start()].min, rows[*lines.end()].max);
        let moved = moved.with_min_x(full.left()).with_max_x(full.right());
        ui.painter().set(behind, Shape::rect_filled(moved, c.round(6), c.soft));

        // Lines can go between any two others, except into the middle of a task.
        let top = |index: usize| rows.get(index).map_or(last.bottom(), Rect::top);
        let target = (0..=rows.len())
            .filter(|index| self.doc.lines.get(*index) != Some(&Line::More))
            .min_by(|a, b| (top(*a) - pointer.y).abs().total_cmp(&(top(*b) - pointer.y).abs()))
            .unwrap_or(0);
        ui.painter().hline(full.left() + 4.0..=full.right() - 4.0, top(target), Stroke::new(2.5, c.primary));

        // Near the edge the page scrolls along.
        let view = ui.clip_rect();
        let step = if pointer.y < view.top() + 30.0 { 10.0 } else if pointer.y > view.bottom() - 30.0 { -10.0 } else { 0.0 };
        if step != 0.0 {
            ui.scroll_with_delta(vec2(0.0, step));
            ctx.request_repaint();
        }
        if ui.input(|input| input.key_pressed(Key::Escape)) {
            self.dragged = None;
        } else if !is_down {
            self.dragged = None;
            self.move_lines(&ctx, lines, target);
        }
    }

    fn context_menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(210.0);
        let ctx = ui.ctx().clone();
        let has_selection = { let (from, to) = selection(&ctx, body_id()); from != to };
        let send = |command| {
            ctx.memory_mut(|memory| memory.request_focus(body_id()));
            ctx.send_viewport_cmd(command);
        };
        if has_selection && menu_hint(ui, "Cut", "Ctrl+X") {
            send(ViewportCommand::RequestCut);
        }
        if has_selection && menu_hint(ui, "Copy", "Ctrl+C") {
            send(ViewportCommand::RequestCopy);
        }
        if menu_hint(ui, "Paste", "Ctrl+V") {
            send(ViewportCommand::RequestPaste);
        }
        if menu_hint(ui, "Select all", "Ctrl+A") {
            ctx.memory_mut(|memory| memory.request_focus(body_id()));
            select(&ctx, (0, self.doc.text.chars().count()));
        }
        ui.separator();
        if menu_hint(ui, "Task or text", "Ctrl+L") {
            let lines = self.selected_lines(&ctx);
            self.convert(&ctx, lines);
        }
        if menu_hint(ui, "Move up", "Alt+↑") {
            self.step_lines(&ctx, true);
        }
        if menu_hint(ui, "Move down", "Alt+↓") {
            self.step_lines(&ctx, false);
        }
    }

    // ------------------------------------------------------------- editing

    /// Keys that mean something else here than in a plain text field.
    fn keys(&mut self, ctx: &Context) {
        let pressed = |modifiers, key| ctx.input_mut(|input| input.consume_key(modifiers, key));
        if pressed(Modifiers::CTRL, Key::L) {
            let lines = self.selected_lines(ctx);
            self.convert(ctx, lines);
        }
        if pressed(Modifiers::ALT, Key::ArrowUp) {
            self.step_lines(ctx, true);
        }
        if pressed(Modifiers::ALT, Key::ArrowDown) {
            self.step_lines(ctx, false);
        }
        // The more special one first, because Ctrl+Z also matches Ctrl+Shift+Z.
        if pressed(Modifiers::CTRL | Modifiers::SHIFT, Key::Z) || pressed(Modifiers::CTRL, Key::Y) {
            self.time_travel(ctx, false);
        }
        if pressed(Modifiers::CTRL, Key::Z) {
            self.time_travel(ctx, true);
        }

        // Only if it is the first thing typed since the last frame. Otherwise the caret is not where it was.
        let first = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                Event::Key { key, pressed: true, modifiers, .. } => Some((*key, modifiers.is_none())),
                Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Ime(_) => Some((Key::F35, false)),
                _ => None,
            })
        });
        let (from, to) = selection(ctx, body_id());
        let line = self.doc.line_at(from);
        if from != to || !self.doc.lines[line].is_task() {
            return;
        }
        let ends_list = match first {
            Some((Key::Enter, true)) => self.doc.line_text(line).is_empty(),
            Some((Key::Backspace, true)) => from == self.doc.start_of(line),
            _ => false,
        };
        if ends_list && self.doc.lines[line] != Line::More {
            let (key, _) = first.unwrap_or((Key::Enter, true));
            pressed(Modifiers::NONE, key);
            let lines = self.group_of(line);
            self.convert(ctx, lines);
        }
    }

    /// The text field changed the text. The kinds of the lines follow.
    fn typed(&mut self, ctx: &Context, before: String, caret_before: usize) {
        let (time, is_shift_enter) = ctx.input(|input| {
            let is_shift_enter = input.events.iter().any(|event| {
                matches!(event, Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if modifiers.shift)
            });
            (input.time, is_shift_enter)
        });
        if time - self.last_typed > TYPING_PAUSE || self.undo.is_empty() {
            let doc = Doc { text: before.clone(), lines: self.doc.lines.clone() };
            self.push_undo(Snapshot { doc, caret: caret_before });
        }
        self.last_typed = time;
        self.redo.clear();

        let caret = caret(ctx, body_id());
        self.doc.follow_edit(&before, Some(caret));
        let line = self.doc.line_at(caret);
        if is_shift_enter && line > 0 && self.doc.lines[line - 1].is_task() {
            self.doc.lines[line] = Line::More;
        }
        // Undo is done here, where it knows about tasks. The copy inside the text field is not needed.
        if let Some(mut state) = TextEditState::load(ctx, body_id()) {
            state.clear_undoer();
            state.store(ctx, body_id());
        }
        self.touch();
    }

    fn convert(&mut self, ctx: &Context, lines: RangeInclusive<usize>) {
        self.remember(ctx);
        self.doc.toggle_tasks(lines);
        ctx.memory_mut(|memory| memory.request_focus(body_id()));
        self.touch();
    }

    /// Moves the current lines past the block above or below.
    fn step_lines(&mut self, ctx: &Context, up: bool) {
        let lines = self.selected_lines(ctx);
        let lines = *self.group_of(*lines.start()).start()..=*self.group_of(*lines.end()).end();
        let target = if up {
            match lines.start().checked_sub(1) {
                Some(above) => *self.group_of(above).start(),
                None => return,
            }
        } else {
            match lines.end() + 1 {
                below if below < self.doc.lines.len() => self.group_of(below).end() + 1,
                _ => return,
            }
        };
        self.move_lines(ctx, lines, target);
    }

    /// The selection moves along.
    fn move_lines(&mut self, ctx: &Context, lines: RangeInclusive<usize>, target: usize) {
        let old_start = self.doc.start_of(*lines.start());
        let (from, to) = selection(ctx, body_id());
        let is_inside = lines.contains(&self.doc.line_at(from)) && lines.contains(&self.doc.line_at(to));
        let snapshot = Snapshot { doc: self.doc.clone(), caret: from };
        let new_start = self.doc.move_lines(lines, target);
        if self.doc == snapshot.doc {
            return;
        }
        self.push_undo(snapshot);
        self.redo.clear();
        self.last_typed = f64::NEG_INFINITY;
        let new_start = self.doc.start_of(new_start);
        if is_inside {
            select(ctx, (from - old_start + new_start, to - old_start + new_start));
        } else {
            select(ctx, (new_start, new_start));
        }
        ctx.memory_mut(|memory| memory.request_focus(body_id()));
        ctx.request_repaint();
        self.touch();
    }

    fn remember(&mut self, ctx: &Context) {
        self.push_undo(Snapshot { doc: self.doc.clone(), caret: caret(ctx, body_id()) });
        self.redo.clear();
        self.last_typed = f64::NEG_INFINITY; // typing afterwards is a step of its own
    }

    fn push_undo(&mut self, snapshot: Snapshot) {
        self.undo.push(snapshot);
        // Long texts keep fewer steps, so that memory stays small.
        let limit = MAX_UNDO.min(4_000_000 / (self.doc.text.len() + 1)).max(5);
        if self.undo.len() > limit {
            self.undo.drain(..self.undo.len() - limit);
        }
    }

    fn time_travel(&mut self, ctx: &Context, back: bool) {
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some(snapshot) = from.pop() else { return };
        to.push(Snapshot { doc: self.doc.clone(), caret: caret(ctx, body_id()) });
        self.doc = snapshot.doc;
        self.last_typed = f64::NEG_INFINITY;
        self.set_caret(ctx, snapshot.caret);
        self.touch();
    }

    fn set_caret(&self, ctx: &Context, caret: usize) {
        let caret = caret.min(self.doc.text.chars().count());
        select(ctx, (caret, caret));
        ctx.memory_mut(|memory| memory.request_focus(body_id()));
    }

    fn selected_lines(&self, ctx: &Context) -> RangeInclusive<usize> {
        let (from, to) = selection(ctx, body_id());
        self.doc.line_at(from)..=self.doc.line_at(to)
    }

    /// The task a line belongs to, with all its lines. A line of text is on its own.
    fn group_of(&self, line: usize) -> RangeInclusive<usize> {
        let lines = &self.doc.lines;
        let start = (0..=line).rev().find(|index| lines[*index] != Line::More).unwrap_or(0);
        let end = (line + 1..lines.len()).find(|index| lines[*index] != Line::More).unwrap_or(lines.len()) - 1;
        start..=end
    }

    /// What a button next to a line works on: everything selected if that includes the line.
    fn block_at(&self, ctx: &Context, line: usize) -> RangeInclusive<usize> {
        let selected = self.selected_lines(ctx);
        let has_focus = ctx.memory(|memory| memory.has_focus(body_id()));
        if has_focus && selected.contains(&line) && selected.start() != selected.end() {
            *self.group_of(*selected.start()).start()..=*self.group_of(*selected.end()).end()
        } else {
            self.group_of(line)
        }
    }

    #[cfg(test)]
    pub fn doc(&self) -> &Doc {
        &self.doc
    }
}

/// Selected characters, the smaller position first.
fn selection(ctx: &Context, id: Id) -> (usize, usize) {
    let range = TextEditState::load(ctx, id).and_then(|state| state.cursor.char_range());
    range.map_or((0, 0), |range| {
        let (a, b) = (range.primary.index, range.secondary.index);
        (a.min(b), a.max(b))
    })
}

fn caret(ctx: &Context, id: Id) -> usize {
    let range = TextEditState::load(ctx, id).and_then(|state| state.cursor.char_range());
    range.map_or(0, |range| range.primary.index)
}

fn select(ctx: &Context, (from, to): (usize, usize)) {
    let mut state = TextEditState::load(ctx, body_id()).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(from), CCursor::new(to))));
    state.store(ctx, body_id());
}

/// Where every line is on the screen. Long lines are several rows high.
fn line_rects(galley: &egui::Galley, offset: egui::Pos2, full: Rect) -> Vec<Rect> {
    let mut rects = Vec::new();
    let mut top = None;
    for row in &galley.rows {
        let rect = row.rect().translate(offset.to_vec2());
        let first = *top.get_or_insert(rect.top());
        if row.ends_with_newline {
            rects.push(Rect::from_x_y_ranges(full.x_range(), first..=rect.bottom()));
            top = None;
        }
    }
    if let (Some(first), Some(last)) = (top, galley.rows.last()) {
        rects.push(Rect::from_x_y_ranges(full.x_range(), first..=last.rect().bottom() + offset.y));
    }
    rects
}

fn corners(rect: Rect) -> [egui::Pos2; 5] {
    [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom(), rect.left_top()]
}

fn file_size(bytes: i64) -> String {
    match bytes {
        ..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes / 1024),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

impl Picker {
    fn new(ms: task_core::Millis) -> Self {
        let time = local(ms);
        let day = time.date_naive();
        Self { month: day.with_day(1).unwrap_or(day), day, hour: time.hour(), minute: time.minute(), error: "" }
    }

    /// A calendar with a time. Returns what was chosen.
    fn show(&mut self, ui: &mut Ui, must_be_future: bool) -> Option<task_core::Millis> {
        const CELL: Vec2 = vec2(35.0, 30.0);
        let c = colors(ui);
        ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
        ui.spacing_mut().interact_size.y = 18.0;
        ui.horizontal(|ui| {
            if icon_button(ui, icon::LEFT, "Previous month", false).clicked() {
                self.month = self.month - Months::new(1);
            }
            let label = RichText::new(self.month.format("%B %Y").to_string()).font(bold(14.0));
            ui.add_sized([CELL.x * 7.0 - 72.0, 34.0], egui::Label::new(label));
            if icon_button(ui, icon::RIGHT, "Next month", false).clicked() {
                self.month = self.month + Months::new(1);
            }
        });
        ui.horizontal(|ui| {
            for name in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] {
                let (rect, _) = ui.allocate_exact_size(vec2(CELL.x, 18.0), Sense::hover());
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, name, text(12.5), c.muted);
            }
        });
        let first = self.month - Days::new(self.month.weekday().num_days_from_monday().into());
        for week in 0..6 {
            ui.horizontal(|ui| {
                for weekday in 0..7 {
                    let day = first + Days::new(week * 7 + weekday);
                    let (rect, response) = ui.allocate_exact_size(CELL, Sense::click());
                    describe(&response, WidgetType::Button, &day.format("%-d %B %Y").to_string());
                    let is_chosen = day == self.day;
                    if is_chosen {
                        ui.painter().rect_filled(rect.shrink(1.0), c.round(8), c.primary);
                    } else if response.hovered() || response.has_focus() {
                        ui.painter().rect_filled(rect.shrink(1.0), c.round(8), c.hover_strong);
                    }
                    let color = match () {
                        _ if is_chosen => c.on_primary,
                        _ if day == today() => c.primary,
                        _ if day.month() != self.month.month() || day < today() => c.muted,
                        _ => c.text,
                    };
                    let font = if day == today() { bold(13.5) } else { text(13.5) };
                    ui.painter().text(rect.center(), Align2::CENTER_CENTER, day.day().to_string(), font, color);
                    if response.clicked() {
                        self.day = day;
                        self.error = "";
                    }
                }
            });
        }
        ui.add_space(4.0);
        ui.spacing_mut().interact_size.y = 36.0;
        ui.visuals_mut().widgets.inactive.weak_bg_fill = c.hover_strong;
        let mut chosen = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            let two_digits = |value: f64, _: RangeInclusive<usize>| format!("{value:02}");
            ui.add(DragValue::new(&mut self.hour).range(0..=23).speed(0.1).custom_formatter(two_digits)).on_hover_text("Hour");
            ui.label(":");
            ui.add(DragValue::new(&mut self.minute).range(0..=59).speed(0.2).custom_formatter(two_digits)).on_hover_text("Minute");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, Kind::Primary, None, "Set").clicked() {
                    match self.day.and_hms_opt(self.hour, self.minute, 0).and_then(millis) {
                        Some(time) if must_be_future && time <= now() => self.error = "A reminder has to be in the future.",
                        Some(time) => chosen = Some(time),
                        None => self.error = "This time does not exist on that day.",
                    }
                }
            });
        });
        if !self.error.is_empty() {
            ui.label(RichText::new(self.error).font(text(13.0)).color(c.danger));
        }
        chosen
    }
}
