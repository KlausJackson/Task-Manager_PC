//! One note: title, text and tasks, tags, dates and files. Saves by itself.

use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};
use std::rc::Rc;
use std::time::Duration;

use chrono::{Datelike, NaiveDate, Timelike};
use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use egui::{
    pos2, vec2, Align, Align2, Color32, Context, CursorIcon, DragValue, Event, Frame, Id, Key, Layout, Margin, Modifiers, Popup,
    Rect, RichText, ScrollArea, Sense, Shape, Stroke, TextBuffer, TextEdit, Ui, UiBuilder, Vec2, ViewportCommand,
    WidgetType,
};
use task_core::{Attachment, Drawing, Grid, MindMap, Note, NoteInput, Picture, Priority, Result, Store};

use super::canvas::Canvas;
use super::dialogs::Confirm;
use super::doc::{lines_after, Doc, Line, Object, Thing};
use super::markdown::{self, Decor, Target, LINE_HEIGHT};
use super::theme::{bold, colors, icon, mix, symbols, text, Colors};
use super::time::{ago, at, due, local, millis, now, HOUR, MINUTE};
use super::widgets::*;
use super::{cards, details, objects, table, Action, Data, NewFor};

const SAVE_DELAY: f64 = 0.4;
/// Typing without a longer pause is undone at once.
const TYPING_PAUSE: f64 = 0.8;
const NOT_SAVED: &str = "Not saved";
const MAX_UNDO: usize = 200;

/// The handle and the check box in front of every line.
const GUTTER: f32 = 54.0;
/// Where the frame around a task begins. The handle is outside.
const FRAME: f32 = 22.0;
/// The convert button behind every line.
const TRAIL: f32 = 40.0;
/// The space that stays free below the last line.
const BELOW: f32 = LINE_HEIGHT * 3.0;
/// egui puts text at the top of a high line. So much lower, it is in the middle of what is next to it.
fn sink(ui: &Ui) -> f32 {
    // Every font has its letters at another height, so this measures where the small ones have their middle.
    let galley = ui.painter().layout_no_wrap("x".into(), text(16.0), Color32::WHITE);
    let middle = galley.rows.first().and_then(|row| row.glyphs.first()).map_or(13.0, |glyph| glyph.pos.y - 16.0 * 0.27);
    (markdown::LINE_HEIGHT / 2.0 - middle).clamp(0.0, 8.0)
}
/// A second click within this time edits a drawing instead of opening its preview.
const DOUBLE_CLICK: f64 = 0.3;
/// How long a preview takes to open.
const OPENING: f64 = 0.12;
const DETAILS: f32 = 272.0;
/// Without this much space next to them, the details are a dialog.
const DETAILS_FROM: f32 = 780.0;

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
    find: Option<Find>,
    /// The lines whose Markdown signs are visible, because the caret is there.
    active: Option<Range<usize>>,
    /// The open cell of a table.
    writing: Option<(u32, table::Editing)>,
    /// The open column behind a task.
    amount: Option<Amount>,
    /// How wide the columns behind tasks are.
    columns: Vec<f32>,
    /// The open drawing or mind map.
    canvas: Option<Canvas>,
    /// A drawing that was clicked once, and when that counts as a single click.
    clicked: Option<(u32, f64)>,
    /// Previews that are opening or closing: the height before, and since when.
    moving: HashMap<u32, (f32, f64)>,
    /// Where a name of a note is typed after `[[`, and which suggestion is chosen.
    suggest: Option<(usize, usize)>,
    /// The character to bring into view.
    reveal: Option<usize>,
    scroll: f32,
    restore_scroll: Option<f32>,
    /// What other notes call this one.
    known_as: String,
}

struct Amount {
    line: usize,
    column: usize,
    is_new: bool,
    is_changed: bool,
}

#[derive(Default)]
struct Find {
    words: String,
    current: usize,
    is_new: bool,
}

/// A line on the screen.
struct Row {
    rect: Rect,
    /// Height of its first row, which has the handle and the check box.
    first: f32,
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
        let known_as = input.title.clone();
        Self { known_as, ..Self::new(input, doc, note.attachments, status) }
    }

    /// Takes over what another program changed. Undo brings the old text back.
    pub fn follow(&mut self, ctx: &Context, note: Note) {
        if note.body != self.doc.blocks() {
            self.remember(ctx);
            self.doc = Doc::new(&note.body);
            (self.canvas, self.writing, self.amount) = (None, None, None);
        }
        let new = Self::open(note);
        (self.note, self.files, self.known_as, self.status) = (new.note, new.files, new.known_as, new.status);
        self.save_at = None;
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

    pub fn titled(mut self, title: String) -> Self {
        self.note.title = title;
        self.focus = Some(Focus::Body(0));
        self.touch();
        self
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
            find: None,
            active: None,
            writing: None,
            amount: None,
            columns: Vec::new(),
            canvas: None,
            clicked: None,
            moving: HashMap::new(),
            suggest: None,
            reveal: None,
            scroll: 0.0,
            restore_scroll: None,
            known_as: String::new(),
        }
    }

    /// Where the note is scrolled to, and the caret.
    pub fn position(&self, ctx: &Context) -> (f32, usize) {
        (self.scroll, caret(ctx, body_id()))
    }

    pub fn restore(&mut self, ctx: &Context, (scroll, caret): (f32, usize)) {
        self.restore_scroll = Some(scroll);
        let caret = caret.min(self.doc.text.chars().count());
        select(ctx, (caret, caret));
    }

    /// Escape closes something in here first.
    pub fn takes_escape(&self) -> bool {
        self.writing.is_some() || self.amount.is_some() || self.canvas.is_some() || self.find.is_some() || self.suggest.is_some()
    }

    pub fn open_find(&mut self, ctx: &Context) {
        if self.canvas.is_none() {
            let (from, to) = selection(ctx, body_id());
            let selected: String = self.doc.text.chars().skip(from).take((to - from).min(100)).take_while(|c| *c != '\n').collect();
            let words = if selected.is_empty() { self.find.take().map_or(String::new(), |find| find.words) } else { selected };
            self.find = Some(Find { words, current: 0, is_new: true });
            self.next_from(from);
        }
    }

    /// The headings with their level and line, and which one the caret is below.
    pub fn headings(&self, ctx: &Context) -> (Vec<(usize, usize, String)>, Option<usize>) {
        let headings = markdown::headings(&self.doc.text);
        let line = self.doc.line_at(caret(ctx, body_id()));
        let current = headings.iter().rposition(|(_, start, _)| *start <= line);
        (headings, current)
    }

    pub fn jump_to(&mut self, line: usize) {
        self.canvas = None;
        let caret = self.doc.start_of(line);
        self.focus = Some(Focus::Body(caret));
        self.reveal = Some(caret);
    }

    /// The notes that are shown inside this one.
    pub fn embeds(&self) -> impl Iterator<Item = &str> {
        self.doc.objects.values().filter_map(|object| if let Thing::Embed(id) = &object.thing { Some(id.as_str()) } else { None })
    }

    /// The old title, if it changed since the last call.
    pub fn take_renamed(&mut self) -> Option<(String, String)> {
        let title = self.note.title.trim().to_owned();
        let old = std::mem::replace(&mut self.known_as, title.clone());
        (self.is_stored && old != title && !old.is_empty() && !title.is_empty()).then_some((old, title))
    }

    /// Puts a new drawing, mind map or note below the caret.
    pub fn insert(&mut self, ctx: &Context, thing: Thing) {
        self.remember(ctx);
        let line = self.doc.line_at(caret(ctx, body_id()));
        let is_drawn = matches!(thing, Thing::Drawing(_) | Thing::Mindmap(_));
        let id = self.doc.insert_object(line, Object { thing: thing.clone(), is_open: false });
        let below = self.doc.line_of(id).map_or(0, |line| self.doc.start_of(line + 1));
        self.focus = Some(Focus::Body(below));
        self.reveal = Some(below);
        if matches!(thing, Thing::Table(_)) {
            self.focus = None;
            self.writing = Some((id, table::Editing::new((0, 0))));
        }
        self.canvas = is_drawn.then(|| Canvas::new(id, thing));
        self.touch();
    }

    /// A picture to draw on, which is a file of this note.
    pub fn insert_picture(&mut self, ctx: &Context, picture: Picture) {
        self.insert(ctx, Thing::Drawing(Drawing { picture: Some(picture), ..Default::default() }));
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

    /// Returns whether something was stored just now.
    pub fn autosave(&mut self, ctx: &Context, store: &mut Store) -> Result<bool> {
        let time = ctx.input(|input| input.time);
        match self.save_at {
            // Just changed: the wait starts now.
            Some(f64::MAX) => self.save_at = Some(time + SAVE_DELAY),
            Some(at) if at <= time => {
                ctx.request_repaint(); // shows "Saved"
                return self.save(store, false).map(|()| true);
            }
            Some(_) => {}
            None => return Ok(false),
        }
        ctx.request_repaint_after(Duration::from_secs_f64(self.save_at.map_or(SAVE_DELAY, |at| at - time).max(0.01)));
        Ok(false)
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
        if self.show_canvas(ui, data, actions) {
            return;
        }
        let has_details = data.setting("details") == Some("true") && ui.available_width() >= DETAILS_FROM;
        if let Some(details) = data.details.as_ref().filter(|details| has_details && details.id == self.note.id) {
            let c = colors(ui);
            let frame = Frame::new().inner_margin(Margin { left: 16, right: 10, top: 4, bottom: 10 });
            let panel = egui::Panel::right("details").resizable(false).exact_size(DETAILS).show_separator_line(true).frame(frame);
            panel.show_inside(ui, |ui| {
                ui.painter().vline(ui.max_rect().left() - 16.0, ui.max_rect().y_range(), Stroke::new(1.0, c.line));
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_max_width(ui.available_width() - 8.0);
                    details::show(ui, details, data, actions);
                });
            });
        }
        self.toolbar(ui, data, actions);
        self.find_bar(ui);
        let height = ui.available_height();
        let mut area = ScrollArea::vertical().auto_shrink([false, false]);
        if let Some(scroll) = self.restore_scroll.take() {
            area = area.vertical_scroll_offset(scroll);
        }
        let output = area.show(ui, |ui| {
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
            self.body(ui, rest.max(LINE_HEIGHT + BELOW), data, actions);
        });
        self.scroll = output.state.offset.y;
    }

    /// The page of a drawing. Every change goes into the note at once, so nothing can get lost.
    fn show_canvas(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>) -> bool {
        let Some(mut canvas) = self.canvas.take() else { return false };
        let outcome = canvas.show(ui, data, actions);
        if outcome.is_changed {
            if let Some(object) = self.doc.objects.get(&canvas.object) {
                let object = Object { thing: canvas.thing().clone(), is_open: object.is_open };
                self.doc.objects.insert(canvas.object, Rc::new(object));
                self.touch();
            }
        }
        if outcome.is_deleted {
            self.doc.remove_object(canvas.object); // the step of undo is from before it was opened
            self.touch();
        }
        if outcome.is_done || outcome.is_deleted {
            // Back to where the drawing is.
            self.restore_scroll = Some(self.scroll);
            ui.ctx().request_repaint();
        } else {
            self.canvas = Some(canvas);
        }
        true
    }

    fn edit_object(&mut self, ctx: &Context, id: u32, actions: &mut Vec<Action>) {
        let Some(object) = self.doc.objects.get(&id).cloned() else { return };
        match &object.thing {
            Thing::Embed(note) => actions.push(Action::Edit(note.clone())),
            Thing::Unreadable(..) | Thing::Table(_) => {}
            thing => {
                // One step of undo in the note takes back all that is about to be drawn.
                self.remember(ctx);
                self.canvas = Some(Canvas::new(id, thing.clone()));
            }
        }
        ctx.request_repaint();
    }

    // ---------------------------------------------------------------- find

    fn find_bar(&mut self, ui: &mut Ui) {
        let Some(find) = &mut self.find else { return };
        let c = colors(ui);
        let found = markdown::find(&self.doc.text, &find.words);
        let mut step = 0_isize;
        let mut is_done = false;
        let id = Id::new("find in note");
        let before = find.words.clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_space(GUTTER - 4.0);
            // Before the field sees them: Enter would take the keyboard away from it.
            if ui.memory(|memory| memory.has_focus(id)) || find.is_new {
                ui.input_mut(|input| {
                    if input.consume_key(Modifiers::SHIFT, Key::Enter) || input.consume_key(Modifiers::NONE, Key::ArrowUp) {
                        step = -1;
                    } else if input.consume_key(Modifiers::NONE, Key::Enter) || input.consume_key(Modifiers::NONE, Key::ArrowDown) {
                        step = 1;
                    }
                });
            }
            search_field(ui, id, &mut find.words, "Find in this note", (ui.available_width() - 230.0).clamp(120.0, 360.0));
            if step != 0 || std::mem::take(&mut find.is_new) {
                ui.memory_mut(|memory| memory.request_focus(id));
            }
            let label = match found.len() {
                _ if find.words.is_empty() => String::new(),
                0 => "Not found".into(),
                all => format!("{} of {all}", find.current.min(all - 1) + 1),
            };
            let (rect, _) = ui.allocate_exact_size(vec2(84.0, 36.0), Sense::hover());
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, text(13.5), c.muted);
            if icon_button(ui, icon::UP, "Previous (Shift+Enter)", false).clicked() {
                step = -1;
            }
            if icon_button(ui, icon::DOWN, "Next (Enter)", false).clicked() {
                step = 1;
            }
            is_done = icon_button(ui, icon::CLOSE, "Close (Esc)", false).clicked();
        });
        is_done |= self.suggest.is_none() && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        ui.add_space(4.0);
        let Some(find) = &mut self.find else { return };
        if find.words != before {
            find.current = 0;
            self.next_from(caret(ui.ctx(), body_id()));
        } else if step != 0 && !found.is_empty() {
            find.current = (find.current.min(found.len() - 1) as isize + step).rem_euclid(found.len() as isize) as usize;
            self.reveal = Some(found[find.current].start);
        }
        if is_done {
            // The caret goes to what was found.
            let at = found.get(self.find.take().map_or(0, |find| find.current)).cloned();
            if let Some(at) = at {
                select(ui.ctx(), (at.start, at.end));
            }
            ui.memory_mut(|memory| memory.request_focus(body_id()));
            ui.ctx().request_repaint();
        }
    }

    /// The first find that is not before the caret.
    fn next_from(&mut self, caret: usize) {
        let Some(find) = &mut self.find else { return };
        let found = markdown::find(&self.doc.text, &find.words);
        find.current = found.iter().position(|range| range.start >= caret).unwrap_or(0);
        if let Some(range) = found.get(find.current) {
            self.reveal = Some(range.start);
        }
    }

    /// Back, the title, when it was saved, and what can be done with the note. All in one row.
    fn toolbar(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>) {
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
        right.spacing_mut().item_spacing.x = if row.width() < 600.0 { 0.0 } else { 4.0 };
        let more = icon_button(&mut right, icon::MORE, "More", false);
        menu(&more, |ui| {
            if menu_hint(ui, "Find in this note", "Ctrl+F") {
                self.open_find(ui.ctx());
            }
            if menu_item(ui, icon::CLIP, "Attach files") {
                actions.push(Action::PickFiles);
            }
            if menu_item(ui, icon::AI, "Ask about this note") {
                actions.push(Action::AskAbout(self.note.id.clone()));
            }
            ui.separator();
            if menu_danger(ui, icon::TRASH, "Move to trash") {
                actions.push(Action::Discard);
            }
        });
        let has_details = data.setting("details") == Some("true") && full.width() >= DETAILS_FROM - DETAILS;
        if icon_button(&mut right, icon::INFO, "Details", has_details).clicked() {
            if full.width() + if has_details { DETAILS } else { 0.0 } >= DETAILS_FROM {
                actions.push(Action::Set("details", (!has_details).to_string()));
            } else {
                actions.push(Action::ShowDetails(self.note.id.clone()));
            }
        }
        let is_markdown = data.setting("markdown") == Some("true");
        let tip = if is_markdown { "Show plain text" } else { "Show Markdown as it is meant (you can still edit)" };
        if icon_button(&mut right, icon::PREVIEW, tip, is_markdown).clicked() {
            actions.push(Action::Set("markdown", (!is_markdown).to_string()));
        }
        let insert = icon_button(&mut right, icon::ADD, "Insert", false);
        menu(&insert, |ui| {
            self.insert_made(ui);
            self.insert_other(ui, data, actions);
        });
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

    /// What can be put into a note and is empty at first.
    fn insert_made(&mut self, ui: &mut Ui) {
        if menu_item(ui, icon::GRAPH, "Mind map") {
            self.insert(ui.ctx(), Thing::Mindmap(MindMap::new()));
        }
        if menu_item(ui, icon::DRAW, "Drawing") {
            self.insert(ui.ctx(), Thing::Drawing(Drawing::default()));
        }
        if menu_item(ui, icon::GRID, "Table") {
            self.insert(ui.ctx(), Thing::Table(Grid::new(3, 3)));
        }
    }

    fn insert_other(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>) {
        if menu_item(ui, icon::PHOTO, "Screenshot to draw on") {
            actions.push(Action::Capture);
        }
        if menu_item(ui, icon::PASTE, "Picture from the clipboard") {
            actions.push(Action::PastePicture);
        }
        submenu(ui, icon::NOTE, "Another note", |ui| {
            if let Some((id, _)) = details::choose_note(ui, data, &self.note.id) {
                self.insert(ui.ctx(), Thing::Embed(id));
                actions.push(Action::Refresh);
            }
        });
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
                        other: None,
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
    fn body(&mut self, ui: &mut Ui, min_height: f32, data: &Data, actions: &mut Vec<Action>) {
        let c = colors(ui);
        let id = body_id();
        let ctx = ui.ctx().clone();
        if let Some(Focus::Body(caret)) = self.focus {
            self.focus = None;
            self.set_caret(&ctx, caret);
        }
        let has_focus = ctx.memory(|memory| memory.has_focus(id));
        let names = self.suggestions(data);
        if has_focus {
            ctx.input_mut(|input| input.events.iter_mut().for_each(|event| {
                if let Event::Paste(text) = event {
                    *text = self.doc.take_things(text);
                }
            }));
            self.keys(&ctx, &names);
        } else if self.writing.is_some() || self.amount.is_some() || ctx.memory(|memory| memory.focused().is_none()) {
            // What was done in a table can also be undone from there.
            let pressed = |modifiers, key| ctx.input_mut(|input| input.consume_key(modifiers, key));
            if pressed(Modifiers::CTRL | Modifiers::SHIFT, Key::Z) || pressed(Modifiers::CTRL, Key::Y) {
                self.time_travel(&ctx, false);
            } else if pressed(Modifiers::CTRL, Key::Z) {
                self.time_travel(&ctx, true);
            }
        }

        let full = ui.available_rect_before_wrap();
        let place = Rect::from_min_size(
            pos2(full.left() + GUTTER, full.top()),
            vec2((full.width() - GUTTER - TRAIL).max(80.0), 0.0),
        );
        self.columns = self.column_widths(ui);
        let sink = sink(ui);
        // Tasks have their columns behind the text, so all text is that much narrower.
        let text_width = (place.width() - self.columns.iter().sum::<f32>()).max(80.0);
        // Filled in later, but behind the text.
        let paper = ui.painter().add(Shape::Noop);
        let behind = ui.painter().add(Shape::Noop);

        let before = self.doc.text.clone();
        let caret_before = caret(&ctx, id);
        let selection_before = selection(&ctx, id);
        let (is_right_click, is_down, time) = ui.input(|input| (input.pointer.secondary_pressed(), input.pointer.any_down(), input.time));
        // While the mouse is down nothing may move below it.
        if !is_down || self.active.as_ref().is_some_and(|active| active.end > self.doc.lines.len()) {
            let lines = self.selected_lines(&ctx);
            self.active = has_focus.then(|| *lines.start()..lines.end() + 1);
        }
        let options = markdown::Options {
            is_markdown: data.setting("markdown") == Some("true"),
            active: self.active.clone(),
            found: self.find.as_ref().map(|find| markdown::find(&self.doc.text, &find.words)).unwrap_or_default(),
            current: self.find.as_ref().map_or(0, |find| find.current),
            width: text_width,
            heights: self.object_heights(ui, place.width(), time, data),
        };
        let mut content = std::mem::take(&mut self.doc.text);
        let lines = &self.doc.lines;
        let mut decor = Vec::new();
        let mut layouter = |ui: &Ui, buffer: &dyn TextBuffer, _: f32| {
            let current = buffer.as_str();
            let changed;
            let lines = if current == before {
                lines
            } else {
                changed = lines_after(&before, lines, current, None);
                &changed
            };
            let (job, around) = markdown::layout(current, lines, &options, &c);
            decor = around;
            ui.fonts_mut(|fonts| fonts.layout_job(job))
        };
        let output = ui
            .scope_builder(UiBuilder::new().max_rect(place.translate(vec2(0.0, sink))), |ui| {
                TextEdit::multiline(&mut content)
                    .id(id)
                    .hint_text("Write something…")
                    .frame(Frame::NONE.inner_margin(Margin { bottom: BELOW as i8, ..Margin::ZERO }))
                    .desired_width(text_width)
                    .min_size(vec2(text_width, min_height - BELOW))
                    .lock_focus(true)
                    .layouter(&mut layouter)
                    .show(ui)
            })
            .inner;
        self.doc.text = content;
        // The characters that stand for drawings mean nothing outside of this note.
        ctx.output_mut(|output| output.commands.iter_mut().for_each(|command| {
            if let egui::OutputCommand::CopyText(text) = command {
                *text = self.doc.give_things(text);
            }
        }));
        if ctx.dragged_id() == Some(id) {
            self.scroll_along(ui);
        }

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
        if let Some(at) = self.reveal.take() {
            let line = output.galley.pos_from_cursor(CCursor::new(at)).translate(output.galley_pos.to_vec2());
            ui.scroll_to_rect(line.expand2(vec2(0.0, 40.0)), Some(Align::Center));
        }
        let is_changed = self.doc.text != before;
        if is_changed {
            self.typed(&ctx, before, caret_before);
        }
        if options.is_markdown && !is_down && self.active != has_focus.then(|| self.selected_lines(&ctx)).map(|lines| *lines.start()..lines.end() + 1) {
            ctx.request_repaint(); // other lines show their signs now
        }
        self.follow_links(ui, &output, &options, data, actions);
        output.response.context_menu(|ui| self.context_menu(ui, data, actions));

        // Also in the frame of a change, or everything around the text would flicker with every letter.
        let rows = line_rects(&output.galley, output.galley_pos - vec2(0.0, sink), full);
        if is_changed {
            ctx.request_repaint();
        }
        if rows.len() == self.doc.lines.len() {
            let screen = |at: usize| output.galley.pos_from_cursor(CCursor::new(at)).translate(output.galley_pos.to_vec2());
            let frames = self.frames(ui, &rows, full, place.right(), &c);
            ui.painter().set(paper, Shape::Vec(vec![frames, paint_decor(&decor, &rows, place, &c, sink, screen)]));
            let (corner, view) = (output.galley_pos, ui.clip_rect());
            for (x, y, color) in markdown::struck(&output.galley, view.top() - corner.y, view.bottom() - corner.y) {
                ui.painter().hline(corner.x + x.start..=corner.x + x.end, corner.y + y, Stroke::new(1.0, color));
            }
            self.gutter(ui, &rows, full, behind);
            self.amounts(ui, &rows, place.right());
            self.objects(ui, &rows, place, data, actions);
        } else {
            ctx.request_repaint();
        }
        if has_focus || is_changed {
            self.follow_name(&ctx, is_changed);
            let line = output.galley.pos_from_cursor(CCursor::new(caret(&ctx, id))).translate(output.galley_pos.to_vec2());
            self.show_suggestions(ui, line, data);
        }
    }

    /// Selecting with the mouse goes on beyond the edge, and the wheel works meanwhile.
    fn scroll_along(&self, ui: &mut Ui) {
        let (pointer, wheel, is_down) = ui.input(|input| (input.pointer.latest_pos(), input.smooth_scroll_delta(), input.pointer.primary_down()));
        let Some(pointer) = pointer.filter(|_| is_down) else { return };
        let view = ui.clip_rect();
        // Faster the farther away it is.
        let beyond = (view.top() + 24.0 - pointer.y).max(0.0) - (pointer.y - view.bottom() + 24.0).max(0.0);
        let step = wheel.y + (beyond * 0.35).clamp(-40.0, 40.0);
        if step != 0.0 {
            ui.scroll_with_delta(vec2(0.0, step));
            ui.ctx().request_repaint();
        }
    }

    // ------------------------------------------------------------- objects

    fn object_heights(&mut self, ui: &Ui, width: f32, time: f64, data: &Data) -> Vec<(u32, f32)> {
        let moving = &mut self.moving;
        self.doc.objects.iter().map(|(id, object)| {
            let to = objects::height(ui, body_id().with(("object", id)), object, object.is_open, width, data);
            let Some((from, since)) = moving.get(id).copied() else { return (*id, to) };
            let part = ((time - since) / OPENING).clamp(0.0, 1.0) as f32;
            if part >= 1.0 {
                moving.remove(id);
                return (*id, to);
            }
            ui.ctx().request_repaint();
            // Slower towards the end.
            (*id, from + (to - from) * (1.0 - (1.0 - part).powi(2)))
        }).collect()
    }

    fn objects(&mut self, ui: &mut Ui, rows: &[Row], place: Rect, data: &Data, actions: &mut Vec<Action>) {
        let ctx = ui.ctx().clone();
        let time = ui.input(|input| input.time);
        let has_focus = ctx.memory(|memory| memory.has_focus(body_id()));
        let selected = self.selected_lines(&ctx);
        let mut event = None;
        let mut in_table = Vec::new();
        for (index, line) in self.doc.lines.iter().enumerate() {
            let Line::Object(id) = line else { continue };
            let Some(object) = self.doc.objects.get(id) else { continue };
            let row = rows[index].rect.with_min_x(place.left()).with_max_x(place.right());
            let is_selected = has_focus && selected.contains(&index);
            let place = body_id().with(("object", id));
            if let Thing::Table(table) = &object.thing {
                let editing = self.writing.as_mut().filter(|(of, _)| of == id).map(|(_, editing)| editing);
                in_table.extend(table::show(ui, row, place, table, editing, is_selected).into_iter().map(|event| (*id, event)));
                continue;
            }
            let happened = objects::show(ui, row, place, object, is_selected, data);
            event = event.or(happened.map(|happened| (*id, happened)));
        }
        for (id, event) in in_table {
            match event {
                table::Event::Edit(at) => {
                    if at.is_some() || self.writing.as_ref().is_some_and(|(of, _)| *of == id) {
                        self.writing = at.map(|at| (id, table::Editing::new(at)));
                    }
                }
                table::Event::Change { table, is_step } => {
                    if is_step {
                        self.remember(&ctx);
                    }
                    self.doc.objects.insert(id, Rc::new(Object { thing: Thing::Table(table), is_open: true }));
                    self.touch();
                }
                table::Event::Object(event) => self.change_object(&ctx, id, event),
            }
            ctx.request_repaint();
        }
        match event {
            Some((id, objects::Event::Edit)) => {
                self.clicked = None;
                self.edit_object(&ctx, id, actions);
            }
            Some((id, objects::Event::Toggle)) => self.clicked = Some((id, time + DOUBLE_CLICK)),
            Some((id, event)) => self.change_object(&ctx, id, event),
            None => {}
        }
        match self.clicked {
            Some((id, at)) if at <= time => {
                self.clicked = None;
                if let Some(object) = self.doc.objects.get_mut(&id) {
                    self.moving.insert(id, (objects::height(ui, body_id().with(("object", id)), object, object.is_open, place.width(), data), time));
                    let object = Rc::make_mut(object);
                    object.is_open = !object.is_open;
                    self.touch();
                }
                ctx.request_repaint();
            }
            Some((_, at)) => ctx.request_repaint_after(Duration::from_secs_f64(at - time)),
            None => {}
        }
    }

    /// What its menu offers.
    fn change_object(&mut self, ctx: &Context, id: u32, event: objects::Event) {
        let (Some(object), Some(line)) = (self.doc.objects.get(&id).cloned(), self.doc.line_of(id)) else { return };
        if matches!(event, objects::Event::Copy | objects::Event::Cut) {
            ctx.copy_text(object.thing.to_text());
        }
        match event {
            objects::Event::Cut | objects::Event::Delete => {
                self.remember(ctx);
                self.doc.remove_object(id);
                self.set_caret(ctx, self.doc.start_of(line.min(self.doc.lines.len() - 1)));
                self.touch();
            }
            objects::Event::Duplicate => {
                self.remember(ctx);
                self.doc.insert_object(line, (*object).clone());
                self.touch();
            }
            objects::Event::Move { up } => {
                let caret = self.doc.start_of(line);
                select(ctx, (caret, caret));
                self.step_lines(ctx, up);
            }
            _ => {}
        }
        ctx.request_repaint();
    }

    // --------------------------------------------------------------- links

    /// Ctrl and a click open a link. A click alone sets the caret, or links could not be edited.
    fn follow_links(&self, ui: &Ui, output: &egui::text_edit::TextEditOutput, options: &markdown::Options, data: &Data, actions: &mut Vec<Action>) {
        let Some(pos) = output.response.hover_pos().filter(|_| self.doc.text.contains("[[") || self.doc.text.contains("://")) else { return };
        let at = output.galley.cursor_from_pos(pos - output.galley_pos);
        // Behind the end of a line is not on it.
        if (output.galley.pos_from_cursor(at).center() - (pos - output.galley_pos).to_pos2()).length() > 24.0 {
            return;
        }
        let line = self.doc.line_at(at.index);
        let column = at.index - self.doc.start_of(line);
        let content = self.doc.line_text(line);
        let byte = content.char_indices().nth(column).map_or(content.len(), |(byte, _)| byte);
        let Some((.., target)) = markdown::links(content).into_iter().find(|(whole, ..)| whole.contains(&byte)) else { return };
        let (is_ctrl, is_clicked) = ui.input(|input| (input.modifiers.command, input.pointer.primary_clicked()));
        // In a finished text a link is there to be followed.
        let is_active = options.active.as_ref().is_some_and(|active| active.contains(&line));
        if is_ctrl {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if is_ctrl && is_clicked {
            actions.push(match target {
                Target::Note(title) => Action::OpenTitle(title),
                Target::Web(url) => Action::OpenLink(url),
            });
        } else if !is_ctrl && !is_active {
            let tip = match &target {
                Target::Note(title) if !data.names.iter().any(|name| name.title.trim().eq_ignore_ascii_case(title)) => format!("Ctrl+click to create \"{title}\""),
                _ => "Ctrl+click to open".into(),
            };
            output.response.response.clone().on_hover_text_at_pointer(tip);
        }
    }

    /// Notices that the name of a note is being typed.
    fn follow_name(&mut self, ctx: &Context, is_changed: bool) {
        let caret = caret(ctx, body_id());
        let line = self.doc.line_at(caret);
        let start = self.doc.start_of(line);
        let typed: String = self.doc.line_text(line).chars().take(caret - start).collect();
        let from = typed.rfind("[[").filter(|at| !typed[*at..].contains("]]") && typed.len() - at < 80);
        let from = from.map(|at| start + typed[..at].chars().count() + 2);
        self.suggest = match (from, self.suggest) {
            (Some(from), Some((old, chosen))) if from == old => Some((from, if is_changed { 0 } else { chosen })),
            (Some(from), _) if is_changed => Some((from, 0)),
            _ => None,
        };
    }

    fn suggestions(&self, data: &Data) -> Vec<String> {
        let Some((from, _)) = self.suggest else { return Vec::new() };
        let typed: String = self.doc.text.chars().skip(from).take_while(|c| !matches!(c, '\n' | ']')).collect();
        let typed = typed.trim().to_lowercase();
        let names = data.names.iter().filter(|name| name.id != self.note.id && !name.title.trim().is_empty() && !name.title.contains(['[', ']', '|']));
        let mut names: Vec<&str> = names.map(|name| name.title.trim()).filter(|title| title.to_lowercase().contains(&typed)).collect();
        names.sort_by_key(|title| !title.to_lowercase().starts_with(&typed));
        names.into_iter().take(7).map(str::to_owned).collect()
    }

    fn show_suggestions(&mut self, ui: &Ui, caret: Rect, data: &Data) {
        let names = self.suggestions(data);
        let Some((_, chosen)) = self.suggest.filter(|_| !names.is_empty()) else { return };
        let c = colors(ui);
        let mut picked = None;
        let area = egui::Area::new(Id::new("suggested notes")).order(egui::Order::Foreground).constrain(true);
        area.fixed_pos(caret.left_bottom() + vec2(-8.0, 4.0)).show(ui.ctx(), |ui| {
            Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(260.0);
                ui.spacing_mut().item_spacing.y = 1.0;
                for (index, name) in names.iter().enumerate() {
                    let below = ui.painter().add(Shape::Noop);
                    let row = flat(ui, icon::NOTE, name, 260.0);
                    if index == chosen.min(names.len() - 1) {
                        ui.painter().set(below, Shape::rect_filled(row.rect, c.round(7), c.soft));
                    }
                    if row.clicked() {
                        picked = Some(name.clone());
                    }
                }
            });
        });
        if let Some(name) = picked {
            self.complete(ui.ctx(), &name);
        }
    }

    fn complete(&mut self, ctx: &Context, name: &str) {
        let Some((from, _)) = self.suggest.take() else { return };
        self.remember(ctx);
        let rest: String = self.doc.text.chars().skip(from).collect();
        let typed = rest.find(['\n', ']']).unwrap_or(rest.len()).min(self.doc.byte(caret(ctx, body_id())).saturating_sub(self.doc.byte(from)));
        let start = self.doc.byte(from);
        let end = start + typed;
        let end = if self.doc.text[end..].starts_with("]]") { end + 2 } else { end };
        self.doc.text.replace_range(start..end, &format!("{name}]]"));
        self.set_caret(ctx, from + name.chars().count() + 2);
        self.touch();
        ctx.request_repaint();
    }

    /// Everything around the text: handles, check boxes and convert buttons.
    fn gutter(&mut self, ui: &mut Ui, rows: &[Row], full: Rect, behind: egui::layers::ShapeIdx) {
        let c = colors(ui);
        let ctx = ui.ctx().clone();
        let pointer = ui.input(|input| input.pointer.hover_pos()).filter(|pos| ui.clip_rect().contains(*pos));
        let is_menu_open = Popup::is_any_open(&ctx);
        let mut convert = None;

        for (index, Row { rect: row, first }) in rows.iter().enumerate() {
            if !ui.is_rect_visible(*row) {
                continue;
            }
            let line = self.doc.lines[index];
            let id = body_id().with(index);
            let is_over = !is_menu_open && self.dragged.is_none() && pointer.is_some_and(|pos| row.y_range().contains(pos.y) && full.x_range().contains(pos.x));
            // Where the eye sees the middle of the letters. The handle of a table is at its first row.
            let middle = row.top() + if matches!(line, Line::Object(_)) { first.min(44.0) } else { *first } / 2.0 - 1.5;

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
                Line::Task { checked, cells } => {
                    if check_at(ui, slot, id.with("check"), checked, self.doc.line_text(index)).clicked() {
                        self.remember(&ctx);
                        self.doc.lines[index] = Line::Task { checked: !checked, cells };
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

            if is_over && line != Line::More && !matches!(line, Line::Object(_)) {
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

    /// How wide the columns behind tasks have to be. None without tasks.
    fn column_widths(&self, ui: &Ui) -> Vec<f32> {
        if !self.doc.lines.iter().any(|line| matches!(line, Line::Task { .. })) {
            return Vec::new();
        }
        let mut widths = vec![52.0_f32; self.doc.columns()];
        let used = self.doc.lines.iter().filter_map(|line| if let Line::Task { cells, .. } = line { self.doc.cells.get(cells) } else { None });
        for cells in used {
            for (width, cell) in widths.iter_mut().zip(cells).filter(|(_, cell)| !cell.is_empty()) {
                *width = width.max(one_line(ui, cell, text(14.5), Color32::WHITE, 170.0).size().x + 24.0);
            }
        }
        widths.iter().map(|width| width.round()).collect()
    }

    /// A quiet frame around every task, with a line in front of each column.
    fn frames(&self, ui: &Ui, rows: &[Row], full: Rect, right: f32, c: &Colors) -> Shape {
        let mut shapes = Vec::new();
        let has_focus = ui.memory(|memory| memory.has_focus(body_id()));
        let caret = has_focus.then(|| self.doc.line_at(caret(ui.ctx(), body_id())));
        for (index, line) in self.doc.lines.iter().enumerate() {
            let Line::Task { checked, .. } = line else { continue };
            let group = self.group_of(index);
            let rect = Rect::from_min_max(pos2(full.left() + FRAME, rows[index].rect.top() + 1.0), pos2(right, rows[*group.end()].rect.bottom() - 3.0));
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let is_current = caret.is_some_and(|caret| group.contains(&caret));
            let fill = if *checked { Color32::TRANSPARENT } else { c.card };
            let line = Stroke::new(1.0, if is_current { mix(c.line, c.primary, 0.55) } else { c.line });
            shapes.push(egui::epaint::RectShape::new(rect, c.round(8), fill, line, egui::StrokeKind::Inside).into());
            let mut x = right;
            for (column, width) in self.columns.iter().enumerate().rev() {
                x -= width;
                // An empty column is only there when somebody looks for it.
                if !self.doc.cell(index, column).is_empty() || self.columns.len() > 1 {
                    shapes.push(Shape::vline(x, rect.y_range().shrink(6.0), Stroke::new(1.0, c.line)));
                }
            }
        }
        Shape::Vec(shapes)
    }

    /// The columns behind tasks: how many of it, and whatever else somebody added.
    fn amounts(&mut self, ui: &mut Ui, rows: &[Row], right: f32) {
        let c = colors(ui);
        let ctx = ui.ctx().clone();
        let field = Id::new("task column");
        let left = right - self.columns.iter().sum::<f32>();
        let is_free = self.dragged.is_none() && !Popup::is_any_open(&ctx) && !ui.input(|input| input.pointer.primary_down());
        let pointer = ui.input(|input| input.pointer.hover_pos()).filter(|pos| is_free && ui.clip_rect().contains(*pos));
        let mut open = None;
        let mut change = None;
        let mut columns = None;
        for index in 0..rows.len() {
            if !matches!(self.doc.lines[index], Line::Task { .. }) || !ui.is_rect_visible(rows[index].rect) {
                continue;
            }
            let row = rows[index].rect;
            let height = rows[index].first;
            let mut x = left;
            for (column, width) in self.columns.clone().into_iter().enumerate() {
                let rect = Rect::from_min_size(pos2(x, row.top() + 1.0), vec2(width, height - 4.0)).shrink2(vec2(4.0, 4.0));
                x += width;
                let label = if column == 0 { "Amount".to_owned() } else { format!("Column {}", column + 1) };
                if self.amount.as_ref().is_some_and(|at| (at.line, at.column) == (index, column)) {
                    continue;
                }
                let content = self.doc.cell(index, column);
                let response = ui.interact(rect, body_id().with(("column", index, column)), Sense::click());
                describe(&response, WidgetType::Button, &format!("{label}: {}", self.doc.line_text(index)));
                let is_over = pointer.is_some_and(|pos| row.y_range().contains(pos.y));
                if response.hovered() {
                    ui.painter().rect_filled(rect, c.round(5), c.hover);
                }
                if !content.is_empty() {
                    let color = if matches!(self.doc.lines[index], Line::Task { checked: true, .. }) { c.muted } else { c.text };
                    let galley = one_line(ui, content, text(14.5), color, width - 12.0);
                    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
                } else if is_over {
                    ui.painter().text(rect.center(), Align2::CENTER_CENTER, if column == 0 { "×" } else { "+" }, text(14.5), c.muted.gamma_multiply(0.7));
                }
                context_menu(&response, |ui| {
                    if let Some(count) = column_menu(ui, self.doc.columns()) {
                        columns = Some(count);
                    }
                });
                let tip = if column == 0 { "How many. Right-click for more columns" } else { "Right-click to add or remove columns" };
                if response.on_hover_cursor(CursorIcon::Text).on_hover_text(tip).clicked() {
                    open = Some((index, column));
                }
            }
        }

        if let Some(at) = &mut self.amount {
            let (index, column) = (at.line, at.column);
            let is_there = index < rows.len() && column < self.columns.len() && matches!(self.doc.lines[index], Line::Task { .. });
            let next = |line: usize| (line + 1..self.doc.lines.len()).find(|line| matches!(self.doc.lines[*line], Line::Task { .. }));
            if !is_there || (!at.is_new && !ctx.memory(|memory| memory.has_focus(field))) {
                self.amount = None;
            } else {
                if std::mem::take(&mut at.is_new) {
                    let mut state = TextEditState::default();
                    let count = self.doc.cell(index, column).chars().count();
                    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(count))));
                    state.store(&ctx, field);
                    ctx.memory_mut(|memory| memory.request_focus(field));
                }
                let pressed = |modifiers, key| ctx.input_mut(|input| input.consume_key(modifiers, key));
                let mut is_done = pressed(Modifiers::NONE, Key::Escape);
                if pressed(Modifiers::NONE, Key::Enter) || pressed(Modifiers::NONE, Key::ArrowDown) {
                    open = next(index).map(|line| (line, column));
                    is_done = true;
                } else if pressed(Modifiers::NONE, Key::ArrowUp) {
                    open = (0..index).rev().find(|line| matches!(self.doc.lines[*line], Line::Task { .. })).map(|line| (line, column));
                    is_done = true;
                } else if pressed(Modifiers::NONE, Key::Tab) {
                    open = if column + 1 < self.columns.len() { Some((index, column + 1)) } else { next(index).map(|line| (line, 0)) };
                    is_done = true;
                }
                if is_done {
                    self.amount = None;
                    ctx.memory_mut(|memory| memory.surrender_focus(field));
                } else {
                    let x = left + self.columns[..column].iter().sum::<f32>();
                    let rect = Rect::from_min_size(pos2(x, rows[index].rect.top() + 1.0), vec2(self.columns[column], rows[index].first - 4.0)).shrink2(vec2(3.0, 3.0));
                    ui.painter().rect(rect, c.round(5), c.raised, Stroke::new(1.5, c.primary), egui::StrokeKind::Inside);
                    let mut content = self.doc.cell(index, column).to_owned();
                    let edit = TextEdit::singleline(&mut content).id(field).font(text(14.5)).frame(Frame::NONE).margin(Margin::ZERO).char_limit(60).horizontal_align(Align::Center).vertical_align(Align::Center);
                    ui.put(rect.shrink2(vec2(4.0, 2.0)), edit);
                    if content != self.doc.cell(index, column) {
                        change = Some((index, column, content));
                    }
                }
            }
        }
        if let Some((line, column, content)) = change {
            if self.amount.as_mut().is_some_and(|at| !std::mem::replace(&mut at.is_changed, true)) {
                self.remember(&ctx);
            }
            self.doc.set_cell(line, column, content);
            self.touch();
            ctx.request_repaint();
        }
        if let Some((line, column)) = open {
            self.amount = Some(Amount { line, column, is_new: true, is_changed: false });
            ctx.request_repaint();
        }
        if let Some(count) = columns {
            self.remember(&ctx);
            self.doc.set_columns(count);
            self.touch();
        }
    }

    fn drag_lines(&mut self, ui: &mut Ui, rows: &[Row], full: Rect, lines: RangeInclusive<usize>, behind: egui::layers::ShapeIdx) {
        let c = colors(ui);
        let ctx = ui.ctx().clone();
        let (pointer, is_down) = ui.input(|input| (input.pointer.interact_pos(), input.pointer.primary_down()));
        let (Some(pointer), Some(last)) = (pointer, rows.last()) else {
            self.dragged = None;
            return;
        };
        ctx.set_cursor_icon(CursorIcon::Grabbing);
        let moved = Rect::from_min_max(rows[*lines.start()].rect.min, rows[*lines.end()].rect.max);
        let moved = moved.with_min_x(full.left()).with_max_x(full.right());
        ui.painter().set(behind, Shape::rect_filled(moved, c.round(6), c.soft));

        // Lines can go between any two others, except into the middle of a task.
        let top = |index: usize| rows.get(index).map_or(last.rect.bottom(), |row| row.rect.top());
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

    fn context_menu(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>) {
        ui.set_width(270.0);
        let ctx = ui.ctx().clone();
        let has_selection = { let (from, to) = selection(&ctx, body_id()); from != to };
        let send = |command| {
            ctx.memory_mut(|memory| memory.request_focus(body_id()));
            ctx.send_viewport_cmd(command);
        };
        if menu_hint(ui, "Find in this note", "Ctrl+F") {
            self.open_find(&ctx);
        }
        ui.separator();
        self.insert_made(ui);
        submenu(ui, icon::ADD, "Insert something else", |ui| self.insert_other(ui, data, actions));
        ui.separator();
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
        if let Some(word) = self.word_at_caret(&ctx) {
            ui.separator();
            submenu(ui, icon::TAG, &format!("Add \"{}\" to topics", shortened(&word, 14)), |ui| {
                if let Some(kind) = details::choose_kind(ui) {
                    actions.push(Action::AddTopic(word.clone(), kind));
                }
                for topic in data.topics.iter().take(30) {
                    if menu_choice(ui, None, &format!("Same as {}", topic.name), topic.aliases.contains(&word), true) {
                        actions.push(Action::AddAlias(topic.id.clone(), word.clone()));
                    }
                }
            });
            if menu_item(ui, icon::LINK, "Link to a note of this name") {
                self.link_word(&ctx, &word);
            }
        }
        ui.separator();
        if menu_hint(ui, "Task or text", "Ctrl+L") {
            let lines = self.selected_lines(&ctx);
            self.convert(&ctx, lines);
        }
        let lines = self.selected_lines(&ctx);
        let lines = *self.group_of(*lines.start()).start()..=*self.group_of(*lines.end()).end();
        if self.doc.lines[lines.clone()].iter().all(|line| line.is_task()) {
            submenu(ui, icon::GRID, "Columns of the tasks", |ui| {
                if let Some(count) = column_menu(ui, self.doc.columns()) {
                    self.remember(&ctx);
                    self.doc.set_columns(count);
                    self.touch();
                }
                let is_one = lines.start() == lines.end();
                if menu_item(ui, icon::GRID, if is_one { "Make a table of the list" } else { "Make a table of the selected tasks" }) {
                    // One line stands for the list it is in.
                    let is_task = |line: &Line| line.is_task();
                    let start = if is_one { self.doc.lines[..*lines.start()].iter().rposition(|line| !is_task(line)).map_or(0, |at| at + 1) } else { *lines.start() };
                    let end = if is_one { self.doc.lines[*lines.end()..].iter().position(|line| !is_task(line)).map_or(self.doc.lines.len(), |at| lines.end() + at) - 1 } else { *lines.end() };
                    self.remember(&ctx);
                    self.doc.tasks_to_table(start..=end);
                    self.touch();
                }
            });
        }
        if menu_hint(ui, "Move up", "Alt+↑") {
            self.step_lines(&ctx, true);
        }
        if menu_hint(ui, "Move down", "Alt+↓") {
            self.step_lines(&ctx, false);
        }
    }

    /// What is selected, or the word around the caret.
    fn word_at_caret(&self, ctx: &Context) -> Option<String> {
        let (from, to) = self.word_range(ctx);
        let word: String = self.doc.text.chars().skip(from).take(to - from).collect();
        let word = word.trim();
        let is_word = word.chars().any(char::is_alphanumeric) && word.chars().count() <= 60 && !word.contains(['\n', '[', ']', '|']);
        is_word.then(|| word.to_owned())
    }

    fn word_range(&self, ctx: &Context) -> (usize, usize) {
        let (from, to) = selection(ctx, body_id());
        if from != to {
            return (from, to);
        }
        let line = self.doc.start_of(self.doc.line_at(from));
        let content: Vec<char> = self.doc.line_text(self.doc.line_at(from)).chars().collect();
        let at = (from - line).min(content.len());
        let start = content[..at].iter().rposition(|c| !c.is_alphanumeric()).map_or(0, |index| index + 1);
        let end = content[at..].iter().position(|c| !c.is_alphanumeric()).map_or(content.len(), |index| at + index);
        (line + start, line + end)
    }

    fn link_word(&mut self, ctx: &Context, word: &str) {
        let (from, to) = self.word_range(ctx);
        self.remember(ctx);
        let range = self.doc.byte(from)..self.doc.byte(to);
        self.doc.text.replace_range(range, &format!("[[{word}]]"));
        self.set_caret(ctx, from + word.chars().count() + 4);
        self.touch();
    }

    // ------------------------------------------------------------- editing

    /// Keys that mean something else here than in a plain text field.
    fn keys(&mut self, ctx: &Context, names: &[String]) {
        let pressed = |modifiers, key| ctx.input_mut(|input| input.consume_key(modifiers, key));
        if let Some((from, chosen)) = self.suggest {
            if pressed(Modifiers::NONE, Key::Escape) {
                self.suggest = None;
            } else if !names.is_empty() {
                let step = usize::from(pressed(Modifiers::NONE, Key::ArrowDown)) + (names.len() - 1) * usize::from(pressed(Modifiers::NONE, Key::ArrowUp));
                self.suggest = Some((from, (chosen + step) % names.len()));
                if pressed(Modifiers::NONE, Key::Enter) || pressed(Modifiers::NONE, Key::Tab) {
                    self.complete(ctx, &names[chosen % names.len()]);
                    return;
                }
            }
        }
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
            let doc = Doc { text: before.clone(), lines: self.doc.lines.clone(), objects: self.doc.objects.clone(), cells: self.doc.cells.clone() };
            self.push_undo(Snapshot { doc, caret: caret_before });
        }
        self.last_typed = time;
        self.redo.clear();

        let old_caret = caret(ctx, body_id());
        let caret = self.doc.follow_edit(&before, old_caret);
        if caret != old_caret {
            select(ctx, (caret, caret));
        }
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
        (self.writing, self.amount) = (None, None);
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

    #[cfg(test)]
    pub fn canvas(&self) -> Option<&Canvas> {
        self.canvas.as_ref()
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
fn line_rects(galley: &egui::Galley, offset: egui::Pos2, full: Rect) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut start: Option<(f32, f32)> = None;
    for (index, row) in galley.rows.iter().enumerate() {
        let rect = row.rect().translate(offset.to_vec2());
        let (top, first) = *start.get_or_insert((rect.top(), rect.height()));
        if row.ends_with_newline || index + 1 == galley.rows.len() {
            rows.push(Row { rect: Rect::from_x_y_ranges(full.x_range(), top..=rect.bottom()), first });
            start = None;
        }
    }
    rows
}

/// Bars next to quotes, bullets, lines and the boxes behind code.
fn paint_decor(decor: &[(usize, Decor)], rows: &[Row], place: Rect, c: &Colors, sink: f32, screen: impl Fn(usize) -> Rect) -> Shape {
    let mut shapes = Vec::new();
    for (line, what) in decor {
        let Some(row) = rows.get(*line).map(|row| row.rect.with_min_x(place.left()).with_max_x(place.right())) else { continue };
        shapes.push(match what {
            Decor::Bullet(at) => {
                let at = screen(*at);
                Shape::circle_filled(pos2(at.left() + 4.0, at.center().y - sink), 3.0, c.text)
            }
            Decor::Quote => Shape::rect_filled(Rect::from_min_max(row.min - vec2(12.0, 0.0), pos2(row.left() - 9.0, row.bottom())), 1, c.primary),
            Decor::Rule => Shape::hline(row.x_range(), row.center().y, Stroke::new(1.5, c.line)),
            Decor::Code => Shape::rect_filled(row.expand2(vec2(8.0, 0.0)), 0, c.hover),
        });
    }
    Shape::Vec(shapes)
}

/// Returns how many columns there should be.
fn column_menu(ui: &mut Ui, count: usize) -> Option<usize> {
    let mut wanted = None;
    if count < 5 && menu_item(ui, icon::ADD, "Add a column") {
        wanted = Some(count + 1);
    }
    if count > 1 && menu_danger(ui, icon::TRASH, "Remove the last column") {
        wanted = Some(count - 1);
    }
    wanted
}

/// The start of a text for a label.
fn shortened(content: &str, count: usize) -> String {
    if content.chars().count() <= count { content.into() } else { content.chars().take(count - 1).collect::<String>() + "…" }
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
        let c = colors(ui);
        if let Some(day) = calendar(ui, &mut self.month, self.day) {
            self.day = day;
            self.error = "";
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
