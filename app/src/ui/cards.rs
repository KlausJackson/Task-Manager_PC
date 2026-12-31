//! The pages made of cards: notes, groups and the trash.

use std::collections::HashMap;

use egui::scroll_area::ScrollSource;
use egui::text::TextFormat;
use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, DragAndDrop, Galley, Id, LayerId, Layout, Order, Rect,
    PointerButton, Pos2, Response, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetType,
};
use std::sync::Arc;
use serde_json::{json, Value};
use task_core::{BlockKind, Group, Note, Priority, Query, Result, SortField, Store, Tag};

use super::dialogs::Confirm;
use super::theme::{bold, colors, icon, mix, symbols, tag_color, text, Colors};
use super::time::{ago, at, due, now};
use super::widgets::*;
use super::{Action, Data, Many, NewFor};

const PAGE_SIZE: usize = 60;
const GAP: f32 = 16.0;
/// The space on the right that belongs to the scroll bar.
pub const SCROLL_BAR: f32 = 14.0;
const PADDING: f32 = 18.0;
const MAX_BLOCKS: usize = 7;
const GROUP_HEIGHT: f32 = 188.0;
/// How many notes a group card lists.
const SHEETS: usize = 3;

const SORTS: [(SortField, &str, &str, bool); 5] = [
    (SortField::EditedAt, "editedAt", "Last edited", false),
    (SortField::CreatedAt, "createdAt", "Created", false),
    (SortField::Title, "title", "Title", true),
    (SortField::Priority, "priority", "Priority", false),
    (SortField::Deadline, "deadline", "Deadline", true),
];
/// Groups have neither a priority nor a deadline.
const GROUP_SORTS: usize = 3;

pub fn sort_key(field: SortField) -> &'static str {
    SORTS.iter().find(|sort| sort.0 == field).map_or("editedAt", |sort| sort.1)
}

fn current_sort(data: &Data) -> (SortField, bool) {
    let key = data.setting("sortBy");
    let sort = SORTS.iter().find(|sort| Some(sort.1) == key).unwrap_or(&SORTS[0]);
    (sort.0, data.setting("sortAscending").map_or(sort.3, |value| value == "true"))
}

#[derive(Clone, Copy, PartialEq)]
enum Due {
    Overdue,
    Today,
    Tomorrow,
    Week,
    Later,
    Never,
}

const DUE: [(Due, &str); 6] = [
    (Due::Overdue, "Overdue"),
    (Due::Today, "Today"),
    (Due::Tomorrow, "Tomorrow"),
    (Due::Week, "Next 7 days"),
    (Due::Later, "Later"),
    (Due::Never, "No deadline"),
];

/// What is being dragged onto a tag.
#[derive(Clone, Debug)]
pub enum Dragged {
    Notes { ids: Vec<String>, label: String },
    Group { id: String, label: String },
}

/// Which notes and groups to show, and the ones that were found.
#[derive(Default)]
pub struct List {
    pub tag: Option<String>,
    pub group: Option<String>,
    keywords: String,
    group_keywords: String,
    priority: Option<Priority>,
    due: Option<Due>,
    pub limit: usize,
    notes: Vec<Note>,
    /// Notes to do something with at once.
    pub selected: Vec<String>,
    /// Where a selection with Shift starts.
    anchor: Option<String>,
    groups: Vec<Group>,
    previews: HashMap<String, Vec<String>>,
    /// Changes whenever the notes do. Heights of cards are measured once per version and width.
    version: u64,
    heights: Vec<f32>,
    measured: (u64, u32),
    scroll: f32,
    scroll_to: Option<f32>,
    /// Where the page begins, next to the sidebar.
    pub left: f32,
    /// The mouse went down here, and this frame is being pulled.
    pressed: Option<Pressed>,
    frame: Option<Selecting>,
}

struct Pressed {
    at: Pos2,
    /// The note under the mouse. Next to the page it is carried, to drop it on a tag.
    note: Option<(String, String)>,
}

/// A frame that selects what it touches. Its corner stays with the notes when they scroll.
struct Selecting {
    from: Vec2,
    note: Option<(String, String)>,
    /// What was selected before, and whether that stays.
    before: Vec<String>,
    is_more: bool,
}

impl List {
    /// The mouse holds a note that may be on its way to a tag.
    pub fn is_carrying(&self) -> bool {
        self.frame.as_ref().is_some_and(|frame| frame.note.is_some())
    }

    pub fn load(&mut self, store: &Store, data: &Data, is_groups: bool) -> Result<()> {
        self.version += 1;
        self.limit = self.limit.max(PAGE_SIZE);
        // The tag or group may have been deleted in the meantime.
        self.tag.take_if(|id| data.tag(id).is_none());
        self.group.take_if(|id| data.group(id).is_none());
        let (sort_by, ascending) = current_sort(data);

        self.groups.clear();
        self.previews.clear();
        if is_groups && self.group.is_none() {
            self.notes.clear();
            let keywords = self.group_keywords.trim().to_lowercase();
            self.groups = data.groups.iter().filter(|group| group.name.to_lowercase().contains(&keywords)).cloned().collect();
        } else {
            let mut query = Query {
                keywords: self.keywords.clone(),
                priority: self.priority,
                sort_by,
                ascending,
                ..Query::default()
            };
            match self.due {
                Some(Due::Overdue) => query.deadline_to = Some(now()),
                Some(Due::Today) => (query.deadline_from, query.deadline_to) = (Some(now()), Some(at(1, 0))),
                Some(Due::Tomorrow) => (query.deadline_from, query.deadline_to) = (Some(at(1, 0)), Some(at(2, 0))),
                Some(Due::Week) => (query.deadline_from, query.deadline_to) = (Some(at(2, 0)), Some(at(8, 0))),
                Some(Due::Later) => query.deadline_from = Some(at(8, 0)),
                Some(Due::Never) => query.deadline_none = true,
                None => {}
            }
            if is_groups {
                query.group_id = self.group.clone();
            } else {
                query.tag_ids = self.tag.iter().cloned().collect();
                // Notes in groups are out of the way, but whoever looks for one finds it.
                query.ungrouped_only = self.tag.is_none() && !self.is_filtered();
            }
            self.notes = store.search(&query)?;
            let notes = &self.notes;
            self.selected.retain(|id| notes.iter().any(|note| note.id == *id));
            if let Some(tag) = self.tag.as_ref().filter(|_| !is_groups && self.priority.is_none() && self.due.is_none()) {
                let keywords = self.keywords.trim().to_lowercase();
                let has_tag = |group: &&Group| group.tag_ids.contains(tag) && group.name.to_lowercase().contains(&keywords);
                self.groups = data.groups.iter().filter(has_tag).cloned().collect();
            }
        }
        if !self.groups.is_empty() {
            self.previews = store.group_previews(SHEETS)?;
            self.groups.sort_by(|a, b| {
                let order = match sort_by {
                    SortField::Title => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                    SortField::CreatedAt => a.created_at.cmp(&b.created_at),
                    _ => a.edited_at.cmp(&b.edited_at),
                };
                if ascending { order } else { order.reverse() }
            });
        }
        Ok(())
    }

    pub fn show_notes(&mut self, notes: Vec<Note>) {
        self.version += 1;
        self.limit = self.limit.max(PAGE_SIZE);
        self.notes = notes;
    }

    /// Back to the top with the first notes.
    pub fn reset_view(&mut self) {
        self.limit = PAGE_SIZE;
        self.scroll_to = Some(0.0);
        self.select_all(false);
    }

    pub fn scroll(&self) -> f32 {
        self.scroll_to.unwrap_or(self.scroll)
    }

    pub fn scroll_to(&mut self, offset: f32) {
        self.scroll_to = Some(offset);
    }

    pub fn select_all(&mut self, all: bool) {
        self.anchor = None;
        self.selected = if all { self.notes.iter().map(|note| note.id.clone()).collect() } else { Vec::new() };
    }

    pub fn select(&mut self, id: String, to_there: bool) {
        let place = |id: &str| self.notes.iter().position(|note| note.id == id);
        if let (true, Some(from), Some(to)) = (to_there, self.anchor.as_deref().and_then(place), place(&id)) {
            for note in &self.notes[from.min(to)..=from.max(to)] {
                if !self.selected.contains(&note.id) {
                    self.selected.push(note.id.clone());
                }
            }
            return;
        }
        match self.selected.iter().position(|other| *other == id) {
            Some(index) => drop(self.selected.remove(index)),
            None => self.selected.push(id.clone()),
        }
        self.anchor = Some(id);
    }

    pub fn session(&self) -> Value {
        json!({
            "tag": self.tag, "group": self.group, "keywords": self.keywords, "groupKeywords": self.group_keywords,
            "priority": self.priority, "due": self.due.and_then(|due| DUE.iter().position(|other| other.0 == due)),
            "limit": self.limit, "scroll": self.scroll(),
        })
    }

    /// Shows all notes with these words.
    pub fn search(&mut self, words: String) {
        (self.tag, self.group, self.keywords) = (None, None, words);
    }

    pub fn restore(&mut self, session: &Value) {
        let text = |key: &str| session[key].as_str().map(str::to_owned);
        (self.tag, self.group) = (text("tag"), text("group"));
        self.keywords = text("keywords").unwrap_or_default();
        self.group_keywords = text("groupKeywords").unwrap_or_default();
        self.priority = serde_json::from_value(session["priority"].clone()).ok().flatten();
        self.due = session["due"].as_u64().and_then(|index| DUE.get(index as usize)).map(|due| due.0);
        self.scroll_to = session["scroll"].as_f64().map(|offset| offset as f32);
    }

    pub fn set_checked(&mut self, note: &str, index: usize, checked: bool) {
        let note = self.notes.iter_mut().find(|other| other.id == note);
        if let Some(block) = note.and_then(|note| note.body.get_mut(index)) {
            block.checked = checked;
        }
    }

    fn is_filtered(&self) -> bool {
        !self.keywords.trim().is_empty() || self.priority.is_some() || self.due.is_some()
    }
}

// ------------------------------------------------------------------- pages

pub fn search_id() -> Id {
    Id::new("search")
}

pub fn notes_page(ui: &mut Ui, list: &mut List, data: &Data, actions: &mut Vec<Action>) {
    let title = list.tag.as_ref().and_then(|id| data.tag(id)).map_or("Notes", |tag| &tag.name).to_owned();
    header(ui, list, data, &title, list.notes.len() + list.groups.len(), Tools::Notes, actions);
    results(ui, list, |ui, list| {
        if list.notes.is_empty() && list.groups.is_empty() {
            let title = if list.tag.is_some() { "No notes or groups with this tag" } else { "No notes yet" };
            return nothing(ui, list.is_filtered(), title, "Write something down, or make a list of tasks.", actions);
        }
        if !list.groups.is_empty() {
            section_title(ui, "Groups", list.groups.len());
            group_grid(ui, list, data, actions);
            ui.add_space(8.0);
        }
        notes_grid(ui, list, data, false, actions);
    });
}

pub fn groups_page(ui: &mut Ui, list: &mut List, data: &Data, actions: &mut Vec<Action>) {
    if let Some(group) = list.group.as_ref().and_then(|id| data.group(id)) {
        header(ui, list, data, &group.name, list.notes.len(), Tools::OpenGroup(group), actions);
        return results(ui, list, |ui, list| {
            if list.notes.is_empty() {
                let hint = "Create a note here, or use \"Group\" in the menu of any note.";
                return nothing(ui, list.is_filtered(), "This group is empty", hint, actions);
            }
            notes_grid(ui, list, data, false, actions);
        });
    }
    header(ui, list, data, "Groups", list.groups.len(), Tools::Groups, actions);
    results(ui, list, |ui, list| {
        if !list.groups.is_empty() {
            return group_grid(ui, list, data, actions);
        }
        if !list.group_keywords.trim().is_empty() {
            return empty(ui, icon::SEARCH, "Nothing found", "Try other words.");
        }
        empty(ui, icon::FOLDER, "No groups yet", "Groups organize related notes together.");
        ui.vertical_centered(|ui| {
            if button(ui, Kind::Primary, Some(icon::ADD), "New group").clicked() {
                actions.push(Action::EditGroup(None, Vec::new()));
            }
        });
    });
}

pub fn trash_page(ui: &mut Ui, list: &mut List, data: &Data, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        page_title(ui, "Trash", list.notes.len());
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(SCROLL_BAR);
            if !list.notes.is_empty() && button(ui, Kind::Danger, Some(icon::TRASH), "Empty trash").clicked() {
                actions.push(Action::Ask(Box::new(Confirm {
                    title: "Empty the trash?".into(),
                    text: format!("{} and all their files will be gone for good.", count(list.notes.len(), "note")),
                    button: "Empty trash",
                    action: Action::EmptyTrash,
                    other: None,
                })));
            }
        });
    });
    ui.add_space(10.0);
    results(ui, list, |ui, list| {
        if list.notes.is_empty() {
            return empty(ui, icon::TRASH, "The trash is empty", "Notes you delete can be restored from here.");
        }
        notes_grid(ui, list, data, true, actions);
    });
}

/// Title and count on one line.
fn page_title(ui: &mut Ui, title: &str, count: usize) {
    let c = colors(ui);
    let title = one_line(ui, title, bold(24.0), c.text, (ui.available_width() * 0.4).max(120.0));
    let count = one_line(ui, &count.to_string(), bold(13.0), c.muted, 60.0);
    let chip = vec2(count.size().x + 18.0, 24.0);
    let (rect, _) = ui.allocate_exact_size(vec2(title.size().x + 12.0 + chip.x, 38.0), Sense::hover());
    ui.painter().galley(pos2(rect.left(), rect.center().y - title.size().y / 2.0), title, c.text);
    let chip = Rect::from_center_size(pos2(rect.right() - chip.x / 2.0, rect.center().y + 1.5), chip);
    ui.painter().rect_filled(chip, c.round(12), c.hover_strong);
    ui.painter().galley(chip.center() - count.size() / 2.0, count, c.muted);
}

enum Tools<'a> {
    Notes,
    Groups,
    OpenGroup(&'a Group),
}

/// Title, search and buttons share one row, which leaves the rest of the page to the cards.
fn header(ui: &mut Ui, list: &mut List, data: &Data, title: &str, count: usize, tools: Tools, actions: &mut Vec<Action>) {
    if !list.selected.is_empty() {
        return selection_bar(ui, list, data, actions);
    }
    let is_groups = matches!(tools, Tools::Groups);
    // Then the search gets a row of its own.
    let is_narrow = ui.available_width() < 580.0;
    ui.horizontal(|ui| {
        if matches!(tools, Tools::OpenGroup(_)) && icon_button(ui, icon::BACK, "All groups", false).clicked() {
            actions.push(Action::ShowGroup(None));
        }
        page_title(ui, title, count);
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(SCROLL_BAR);
            match tools {
                Tools::Groups => {
                    if button(ui, Kind::Plain, Some(icon::ADD), "New group").clicked() {
                        actions.push(Action::EditGroup(None, Vec::new()));
                    }
                }
                Tools::OpenGroup(group) => {
                    if icon_button(ui, icon::EDIT, "Edit group", false).clicked() {
                        actions.push(Action::EditGroup(Some(group.clone()), Vec::new()));
                    }
                }
                Tools::Notes => {}
            }
            sort_button(ui, data, is_groups, actions);
            if !is_groups {
                filter_button(ui, list, actions);
            }
            if !is_narrow {
                search(ui, list, is_groups, (ui.available_width() - 16.0).clamp(120.0, 480.0), actions);
            }
        });
    });
    if is_narrow {
        search(ui, list, is_groups, ui.available_width() - SCROLL_BAR, actions);
    }
    ui.add_space(10.0);
}

/// In place of the title while notes are selected.
fn selection_bar(ui: &mut Ui, list: &List, data: &Data, actions: &mut Vec<Action>) {
    let c = colors(ui);
    let ids = || list.selected.clone();
    let chosen: Vec<&Note> = list.notes.iter().filter(|note| list.selected.contains(&note.id)).collect();
    let is_narrow = ui.available_width() < 640.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if icon_button(ui, icon::CLOSE, "Select nothing (Esc)", false).clicked() {
            actions.push(Action::SelectAll(false));
        }
        let title = one_line(ui, &format!("{} selected", list.selected.len()), bold(18.0), c.text, 220.0);
        let (rect, _) = ui.allocate_exact_size(vec2(title.size().x + 8.0, 38.0), Sense::hover());
        ui.painter().galley(pos2(rect.left(), rect.center().y - title.size().y / 2.0), title, c.text);
        if list.selected.len() < list.notes.len() && button(ui, Kind::Plain, None, "Select all").on_hover_text("Ctrl+A").clicked() {
            actions.push(Action::SelectAll(true));
        }
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(SCROLL_BAR);
            let label = |label| if is_narrow { "" } else { label };
            let tool = |ui: &mut Ui, kind, symbol, name| {
                if is_narrow { icon_button(ui, symbol, name, false) } else { button(ui, kind, Some(symbol), label(name)) }
            };
            if tool(ui, Kind::Danger, icon::TRASH, "Delete").clicked() {
                actions.push(Action::Many(ids(), Many::Trash));
            }
            let is_pinned = chosen.iter().all(|note| note.is_pinned);
            if tool(ui, Kind::Plain, icon::PIN, if is_pinned { "Unpin" } else { "Pin" }).clicked() {
                actions.push(Action::Many(ids(), Many::Pin(!is_pinned)));
            }
            menu(&tool(ui, Kind::Plain, icon::TAG, "Tags"), |ui| {
                for tag in &data.tags {
                    let is_on = chosen.iter().all(|note| note.tag_ids.contains(&tag.id));
                    if menu_choice(ui, Some(Mark::tag(tag)), &tag.name, is_on, false) {
                        actions.push(Action::Many(ids(), Many::Tag(tag.clone(), !is_on)));
                    }
                }
                if menu_item(ui, icon::ADD, "New tag") {
                    actions.push(Action::EditTag(None, NewFor::Notes(ids())));
                }
            });
            menu(&tool(ui, Kind::Plain, icon::FOLDER, "Group"), |ui| {
                group_choices(ui, data, &chosen, actions);
            });
        });
    });
    ui.add_space(10.0);
}

/// The rows of a menu that puts notes into a group.
fn group_choices(ui: &mut Ui, data: &Data, notes: &[&Note], actions: &mut Vec<Action>) {
    let ids = || notes.iter().map(|note| note.id.clone()).collect::<Vec<_>>();
    for group in &data.groups {
        let is_in = notes.iter().all(|note| note.group_id.as_ref() == Some(&group.id));
        if menu_choice(ui, Some(Mark::Symbol(icon::FOLDER)), &group.name, is_in, true) {
            actions.push(Action::MoveToGroup(ids(), (!is_in).then(|| group.clone())));
        }
    }
    if !data.groups.is_empty() {
        ui.separator();
    }
    if notes.iter().any(|note| note.group_id.is_some()) && menu_danger(ui, icon::CLOSE, "Remove from group") {
        actions.push(Action::MoveToGroup(ids(), None));
    }
    if menu_item(ui, icon::ADD, "New group") {
        actions.push(Action::EditGroup(None, ids()));
    }
}

fn search(ui: &mut Ui, list: &mut List, is_groups: bool, width: f32, actions: &mut Vec<Action>) {
    let (value, hint) = if is_groups {
        (&mut list.group_keywords, "Search groups")
    } else {
        (&mut list.keywords, "Search notes and tasks")
    };
    if search_field(ui, search_id(), value, hint, width).changed() {
        actions.push(Action::Search);
    }
}

fn sort_button(ui: &mut Ui, data: &Data, is_groups: bool, actions: &mut Vec<Action>) {
    let options = &SORTS[..if is_groups { GROUP_SORTS } else { SORTS.len() }];
    let (field, ascending) = current_sort(data);
    let current = options.iter().find(|sort| sort.0 == field).unwrap_or(&options[0]);
    menu(&button(ui, Kind::Plain, Some(icon::SORT), current.2), |ui| {
        for (field, _, label, preset) in options {
            if menu_choice(ui, None, label, *field == current.0, true) {
                actions.push(Action::Sort(*field, *preset));
            }
        }
        ui.separator();
        for (symbol, label, value) in [(icon::UP, "Ascending", true), (icon::DOWN, "Descending", false)] {
            if menu_choice(ui, Some(Mark::Symbol(symbol)), label, ascending == value, true) {
                actions.push(Action::Sort(current.0, value));
            }
        }
    });
}

fn filter_button(ui: &mut Ui, list: &mut List, actions: &mut Vec<Action>) {
    let active = usize::from(list.priority.is_some()) + usize::from(list.due.is_some());
    let label = if active > 0 { format!("Filter ({active})") } else { "Filter".into() };
    let kind = if active > 0 { Kind::On } else { Kind::Plain };
    menu(&button(ui, kind, Some(icon::FILTER), &label), |ui| {
        let before = (list.priority, list.due);
        if active > 0 {
            if menu_danger(ui, icon::CLOSE, "Clear filters") {
                (list.priority, list.due) = (None, None);
            }
            ui.separator();
        }
        menu_label(ui, "Priority");
        for (priority, label) in PRIORITIES {
            let is_chosen = list.priority == Some(priority);
            if menu_choice(ui, None, label, is_chosen, true) {
                list.priority = (!is_chosen).then_some(priority);
            }
        }
        ui.separator();
        menu_label(ui, "Deadline");
        for (due, label) in DUE {
            let is_chosen = list.due == Some(due);
            if menu_choice(ui, None, label, is_chosen, true) {
                list.due = (!is_chosen).then_some(due);
            }
        }
        if before != (list.priority, list.due) {
            actions.push(Action::Search);
        }
    });
}

fn results(ui: &mut Ui, list: &mut List, content: impl FnOnce(&mut Ui, &mut List)) {
    // The free space between and around the cards, down to the edges of the page.
    let mut free = ui.available_rect_before_wrap();
    free.min.x -= 26.0;
    let back = ui.interact(free, Id::new("between the notes"), Sense::click_and_drag());
    if back.clicked() && !ui.input(|input| input.modifiers.command || input.modifiers.shift) {
        list.selected.clear();
    }
    if back.drag_started_by(PointerButton::Primary) {
        list.pressed = ui.input(|input| input.pointer.press_origin()).map(|at| Pressed { at, note: None });
    }
    // Pulling the page selects, so only the wheel and the bar scroll.
    let source = ScrollSource { drag: false, ..ScrollSource::ALL };
    let mut area = ScrollArea::vertical().auto_shrink([false, false]).scroll_source(source);
    if let Some(offset) = list.scroll_to.take() {
        area = area.vertical_scroll_offset(offset);
    }
    let output = area.show(ui, |ui| {
        ui.set_max_width(ui.available_width() - SCROLL_BAR);
        content(ui, list);
        ui.add_space(20.0);
    });
    list.scroll = output.state.offset.y;
}

fn nothing(ui: &mut Ui, is_filtered: bool, title: &str, hint: &str, actions: &mut Vec<Action>) {
    if is_filtered {
        return empty(ui, icon::SEARCH, "Nothing found", "Try other words or clear filters.");
    }
    empty(ui, icon::NOTE, title, hint);
    ui.vertical_centered(|ui| {
        if button(ui, Kind::Primary, Some(icon::ADD), "Write a note").clicked() {
            actions.push(Action::NewNote);
        }
    });
}

fn section_title(ui: &mut Ui, title: &str, count: usize) {
    let c = colors(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = 26.0;
        ui.label(RichText::new(title).font(bold(13.5)).color(c.muted));
        ui.label(RichText::new(count.to_string()).font(text(13.0)).color(c.muted));
    });
}

// -------------------------------------------------------------- note cards

fn notes_grid(ui: &mut Ui, list: &mut List, data: &Data, in_trash: bool, actions: &mut Vec<Action>) {
    let width = ui.available_width();
    let columns = (((width + GAP) / (260.0 + GAP)) as usize).clamp(1, 5);
    let card_width = (width - GAP * (columns - 1) as f32) / columns as f32;
    let top = ui.min_rect().min;
    let mut places: Vec<(usize, Rect)> = Vec::new();
    let selected = std::mem::take(&mut list.selected);
    let card = |note, is_in_group| Card { note, data, in_trash, is_in_group, selected: &selected };
    let is_in_group = list.group.is_some();
    let shown = list.notes.len().min(list.limit);

    if list.measured != (list.version, card_width.to_bits()) || list.heights.len() != shown {
        list.heights = list.notes[..shown].iter().map(|note| card(note, is_in_group).layout(ui, card_width).height).collect();
        list.measured = (list.version, card_width.to_bits());
    }

    let pinned = list.notes[..shown].iter().filter(|note| note.is_pinned).count();
    // Pinned notes come first in every order, so both sections are one range.
    let sections = if in_trash || pinned == 0 || pinned == shown {
        vec![(if list.groups.is_empty() { "" } else { "Notes" }, 0..shown)]
    } else {
        vec![("Pinned", 0..pinned), ("Others", pinned..shown)]
    };
    for (title, range) in sections {
        if range.is_empty() {
            continue;
        }
        if !title.is_empty() {
            section_title(ui, title, range.len());
        }
        // Every card goes into the column that is shortest so far.
        let origin = ui.cursor().min;
        let mut bottoms = vec![0.0_f32; columns];
        for index in range {
            let column = (0..columns).min_by(|a, b| bottoms[*a].total_cmp(&bottoms[*b])).unwrap_or(0);
            let corner = origin + vec2(column as f32 * (card_width + GAP), bottoms[column]);
            let rect = Rect::from_min_size(corner, vec2(card_width, list.heights[index]));
            bottoms[column] += rect.height() + GAP;
            places.push((index, rect));
            if ui.is_rect_visible(rect) {
                let is_pulled = card(&list.notes[index], is_in_group).show(ui, rect, actions);
                if let Some(at) = ui.input(|input| input.pointer.press_origin()).filter(|_| is_pulled) {
                    let note = &list.notes[index];
                    list.pressed = Some(Pressed { at, note: Some((note.id.clone(), title_or_untitled(&note.title).to_owned())) });
                }
            }
        }
        ui.allocate_space(vec2(width, bottoms.into_iter().fold(0.0, f32::max)));
    }
    list.selected = selected;
    if !in_trash {
        select_in_frame(ui, list, top, &places);
    }
    if shown < list.notes.len() {
        ui.vertical_centered(|ui| {
            if button(ui, Kind::Plain, None, &format!("Show more ({})", list.notes.len() - shown)).clicked() {
                list.limit += PAGE_SIZE;
            }
        });
    }
}

fn select_in_frame(ui: &mut Ui, list: &mut List, top: Pos2, places: &[(usize, Rect)]) {
    if let Some(Pressed { at, note }) = list.pressed.take() {
        let is_more = ui.input(|input| input.modifiers.command || input.modifiers.shift);
        list.frame = Some(Selecting { from: at - top, note, before: list.selected.clone(), is_more });
    }
    let Some(frame) = &list.frame else { return };
    let (pointer, is_down, step) = ui.input(|input| (input.pointer.interact_pos(), input.pointer.primary_down(), input.stable_dt.min(0.05)));
    let Some(pointer) = pointer else { return };
    // Over the sidebar the note is on its way to a tag.
    let carried = frame.note.as_ref().filter(|_| pointer.x < list.left);
    if let Some((id, label)) = carried {
        DragAndDrop::set_payload(ui.ctx(), Dragged::Notes { ids: vec![id.clone()], label: label.clone() });
        list.selected.clone_from(&frame.before);
    } else if is_down {
        if frame.note.is_some() {
            DragAndDrop::clear_payload(ui.ctx());
        }
        let c = colors(ui);
        let rect = Rect::from_two_pos(top + frame.from, pointer);
        list.selected = if frame.is_more { frame.before.clone() } else { Vec::new() };
        for (index, _) in places.iter().filter(|(_, place)| place.intersects(rect)) {
            let id = &list.notes[*index].id;
            if !list.selected.contains(id) {
                list.selected.push(id.clone());
            }
        }
        let painter = ui.ctx().layer_painter(LayerId::new(Order::Middle, Id::new("selecting frame"))).with_clip_rect(ui.clip_rect().with_min_x(list.left));
        painter.rect(rect, 3, c.primary.gamma_multiply(0.12), Stroke::new(1.0, c.primary), StrokeKind::Inside);
        // Near the edges the page moves along.
        let view = ui.clip_rect();
        let over = (pointer.y - view.bottom() + 30.0).max(0.0) - (view.top() + 30.0 - pointer.y).max(0.0);
        if over != 0.0 {
            ui.scroll_with_delta_animation(vec2(0.0, -over.clamp(-60.0, 60.0) * 16.0 * step), egui::style::ScrollAnimation::none());
            ui.ctx().request_repaint();
        }
    }
    if !is_down {
        list.anchor = list.selected.last().cloned();
        list.frame = None;
    }
}

struct Card<'a> {
    note: &'a Note,
    data: &'a Data,
    in_trash: bool,
    /// The page already says which group it is.
    is_in_group: bool,
    selected: &'a [String],
}

struct CardLayout {
    title: Arc<Galley>,
    /// Text or a task, the latter with its place in the note.
    rows: Vec<(Option<(usize, bool)>, Arc<Galley>)>,
    hidden: usize,
    chips: Vec<(Rect, Mark, Color32, Arc<Galley>)>,
    chips_height: f32,
    height: f32,
}

impl Card<'_> {
    fn layout(&self, ui: &Ui, width: f32) -> CardLayout {
        let c = colors(ui);
        let note = self.note;
        let inner = width - 2.0 * PADDING;
        let title_color = if note.title.is_empty() { c.muted } else { c.text };
        let title_width = inner - if note.is_pinned { 26.0 } else { 0.0 };
        let title = lines(ui, title_or_untitled(&note.title), TextFormat::simple(bold(16.0), title_color), title_width, 3);

        let filled = || note.body.iter().enumerate().filter(|(_, block)| !block.text.trim().is_empty());
        let rows: Vec<_> = filled()
            .take(MAX_BLOCKS)
            .map(|(index, block)| {
                if !block.is_written() {
                    let name = match block.kind {
                        BlockKind::Drawing => "Drawing".to_owned(),
                        BlockKind::Mindmap => format!("Mind map: {}", block.plain().lines().next().unwrap_or_default()),
                        BlockKind::Table => format!("Table: {}", block.plain().lines().next().unwrap_or_default()),
                        _ => "Another note".to_owned(),
                    };
                    return (None, lines(ui, &name, TextFormat::simple(text(13.5), c.muted), inner, 1));
                }
                let mut start: String = block.text.trim_end().chars().take(600).collect();
                if let Some(amount) = block.cells.first().filter(|amount| !amount.is_empty()) {
                    start += &format!("  ×  {amount}");
                }
                let mut format = TextFormat::simple(text(14.0), c.text);
                if block.kind == BlockKind::Text {
                    return (None, lines(ui, &start, format, inner, 7));
                }
                if block.checked {
                    format.color = c.muted;
                    format.strikethrough = Stroke::new(1.0, c.muted);
                }
                (Some((index, block.checked)), lines(ui, &start, format, inner - 28.0, 3))
            })
            .collect();
        let hidden = filled().count() - rows.len();

        let (chips, chips_height) = self.chips(ui, inner);
        let mut height = PADDING + title.size().y;
        if !rows.is_empty() {
            height += 9.0 + rows.iter().map(|(_, galley)| galley.size().y + 6.0).sum::<f32>();
        }
        if hidden > 0 {
            height += 21.0;
        }
        if chips_height > 0.0 {
            height += 10.0 + chips_height;
        }
        height += 10.0 + 30.0 + 8.0;
        CardLayout { title, rows, hidden, chips, chips_height, height }
    }

    /// Places are relative to the first chip.
    fn chips(&self, ui: &Ui, width: f32) -> (Vec<(Rect, Mark, Color32, Arc<Galley>)>, f32) {
        let c = colors(ui);
        let note = self.note;
        let mut labels: Vec<(Mark, Color32, String)> = Vec::new();
        if let Some(group) = note.group_id.as_ref().filter(|_| !self.is_in_group).and_then(|id| self.data.group(id)) {
            labels.push((Mark::Symbol(icon::FOLDER), c.muted, group.name.clone()));
        }
        for tag in note.tag_ids.iter().filter_map(|id| self.data.tag(id)) {
            labels.push((Mark::tag(tag), c.text, tag.name.clone()));
        }
        if note.priority != Priority::None {
            let color = priority_color(&c, note.priority);
            labels.push((Mark::Symbol(icon::FLAG), color, priority_name(note.priority).into()));
        }
        if let Some(deadline) = note.deadline {
            let color = if deadline < now() { c.danger } else { c.muted };
            labels.push((Mark::Symbol(icon::CLOCK), color, due(deadline)));
        }
        if let Some(reminder) = note.reminder.filter(|time| *time > now()) {
            labels.push((Mark::Symbol(icon::BELL), c.muted, due(reminder)));
        }
        if !note.attachments.is_empty() {
            labels.push((Mark::Symbol(icon::CLIP), c.muted, note.attachments.len().to_string()));
        }

        let mut corner = Vec2::ZERO;
        let chips: Vec<_> = labels
            .into_iter()
            .map(|(mark, color, label)| {
                let galley = one_line(ui, &label, text(13.0), color, width - 40.0);
                let size = vec2(galley.size().x + 37.0, 26.0);
                if corner.x > 0.0 && corner.x + size.x > width {
                    corner = vec2(0.0, corner.y + 32.0);
                }
                let rect = Rect::from_min_size(corner.to_pos2(), size);
                corner.x += size.x + 6.0;
                (rect, mark, color, galley)
            })
            .collect();
        let height = if chips.is_empty() { 0.0 } else { corner.y + 26.0 };
        (chips, height)
    }

    /// Returns whether somebody began to pull it, and it is not one of the selected notes.
    fn show(&self, ui: &mut Ui, rect: Rect, actions: &mut Vec<Action>) -> bool {
        let c = colors(ui);
        let note = self.note;
        let id = Id::new(("note", &note.id));
        let layout = self.layout(ui, rect.width());
        let sense = if self.in_trash { Sense::hover() } else { Sense::click_and_drag() };
        let response = ui.interact(rect, id, sense);
        describe(&response, WidgetType::Button, title_or_untitled(&note.title));
        let is_selected = self.selected.contains(&note.id);
        paint_card(ui, rect, &response, if is_selected { mix(c.raised, c.primary, 0.12) } else { c.card }, &c);
        if is_selected {
            ui.painter().rect_stroke(rect, c.round(12), Stroke::new(2.0, c.primary), StrokeKind::Inside);
        }

        let left = rect.left() + PADDING;
        let mut y = rect.top() + PADDING;
        let title_height = layout.title.size().y;
        ui.painter().galley(pos2(left, y), layout.title, c.text);
        if note.is_pinned {
            ui.painter().text(pos2(rect.right() - 24.0, y + 11.0), Align2::CENTER_CENTER, icon::PIN, symbols(15.0), c.primary);
        }
        y += title_height;

        if !layout.rows.is_empty() {
            y += 9.0;
        }
        for (task, galley) in layout.rows {
            let height = galley.size().y;
            let indent = if task.is_some() { 28.0 } else { 0.0 };
            if let Some((index, checked)) = task {
                let place = Rect::from_min_size(pos2(left, y + 1.5), Vec2::splat(17.0));
                if self.in_trash {
                    paint_check(ui.painter(), &c, place, checked, false);
                } else if check_at(ui, place, id.with(index), checked, galley.text()).clicked() {
                    actions.push(Action::ToggleTask { note: note.id.clone(), index, checked: !checked });
                }
            }
            ui.painter().galley(pos2(left + indent, y), galley, c.text);
            y += height + 6.0;
        }
        if layout.hidden > 0 {
            ui.painter().text(pos2(left, y), Align2::LEFT_TOP, format!("+ {} more", layout.hidden), text(13.0), c.muted);
            y += 21.0;
        }
        if layout.chips_height > 0.0 {
            y += 10.0;
            paint_chips(ui, layout.chips, vec2(left, y), &c);
        }

        // The last row: when it was edited, finished tasks and the menu.
        let middle = rect.bottom() - 8.0 - 15.0;
        let (done, tasks) = note.body.iter().map(|block| block.checks()).fold((0, 0), |all, one| (all.0 + one.0, all.1 + one.1));
        let mut foot = ago(note.edited_at);
        if tasks > 0 {
            foot += &format!("  ·  {done}/{tasks} done");
        }
        ui.painter().text(pos2(left, middle), Align2::LEFT_CENTER, foot, text(13.0), c.muted);

        let place = |from_right: f32| Rect::from_center_size(pos2(rect.right() - from_right, middle), Vec2::splat(30.0));
        if self.in_trash {
            if icon_button_at(ui, place(58.0), id.with("restore"), icon::RESTORE, "Restore").clicked() {
                actions.push(Action::Restore(note.id.clone()));
            }
            if icon_button_at(ui, place(26.0), id.with("delete"), icon::TRASH, "Delete permanently").clicked() {
                let name = if note.title.is_empty() { "This note".into() } else { format!("\"{}\"", note.title) };
                actions.push(Action::Ask(Box::new(Confirm {
                    title: "Delete permanently?".into(),
                    text: format!("{name} and its files will be gone for good."),
                    button: "Delete",
                    action: Action::DeleteNote(note.id.clone()),
                    other: None,
                })));
            }
            return false;
        }
        let more = icon_button_at(ui, place(26.0), id.with("more"), icon::MORE, "More");
        menu(&more, |ui| self.menu(ui, actions));
        context_menu(&response, |ui| self.menu(ui, actions));
        // The check box sits on the corner, where it is in the way of nothing.
        let is_over = ui.rect_contains_pointer(rect.expand(12.0)) && DragAndDrop::payload::<Dragged>(ui.ctx()).is_none();
        if is_over || !self.selected.is_empty() {
            let place = Rect::from_center_size(rect.min + Vec2::splat(4.0), Vec2::splat(20.0));
            ui.painter().rect_filled(place, c.round(5).min(5), c.raised);
            let check = check_at(ui, place, id.with("select"), is_selected, &format!("Select {}", title_or_untitled(&note.title)));
            if check.clicked() {
                actions.push(Action::Select(note.id.clone(), ui.input(|input| input.modifiers.shift)));
            }
        }
        if response.clicked() {
            let modifiers = ui.input(|input| input.modifiers);
            if modifiers.command || modifiers.shift || !self.selected.is_empty() {
                actions.push(Action::Select(note.id.clone(), modifiers.shift));
            } else {
                actions.push(Action::Edit(note.id.clone()));
            }
        }
        // A selected card takes the others along.
        if is_selected {
            let label = if self.selected.len() > 1 { count(self.selected.len(), "note") } else { title_or_untitled(&note.title).to_owned() };
            response.dnd_set_drag_payload(Dragged::Notes { ids: self.selected.to_vec(), label });
        }
        !is_selected && response.drag_started_by(PointerButton::Primary)
    }

    fn menu(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let id = &self.note.id;
        if menu_item(ui, icon::EDIT, "Open") {
            actions.push(Action::Edit(id.clone()));
        }
        if menu_item(ui, icon::INFO, "Details") {
            actions.push(Action::ShowDetails(id.clone()));
        }
        if menu_item(ui, icon::CHECK, "Select") {
            actions.push(Action::Select(id.clone(), false));
        }
        submenu(ui, icon::TAG, "Tags", |ui| {
            if let Some(tags) = tag_choices(ui, &self.data.tags, &self.note.tag_ids) {
                actions.push(Action::NoteTags(id.clone(), tags));
            }
            if menu_item(ui, icon::ADD, "New tag") {
                actions.push(Action::EditTag(None, NewFor::Notes(vec![id.clone()])));
            }
        });
        submenu(ui, icon::FOLDER, "Group", |ui| {
            group_choices(ui, self.data, &[self.note], actions);
        });
        if menu_item(ui, icon::PIN, if self.note.is_pinned { "Unpin" } else { "Pin to top" }) {
            actions.push(Action::Pin(id.clone(), !self.note.is_pinned));
        }
        ui.separator();
        if menu_danger(ui, icon::TRASH, "Move to trash") {
            actions.push(Action::TrashNote(id.clone()));
        }
    }
}

/// Returns the new selection when one was clicked. The menu stays open to choose more.
pub fn tag_choices(ui: &mut Ui, tags: &[Tag], chosen: &[String]) -> Option<Vec<String>> {
    let mut result = None;
    for tag in tags {
        let is_on = chosen.contains(&tag.id);
        if menu_choice(ui, Some(Mark::tag(tag)), &tag.name, is_on, false) {
            let mut all: Vec<String> = chosen.iter().filter(|id| **id != tag.id).cloned().collect();
            if !is_on {
                all.push(tag.id.clone());
            }
            result = Some(all);
        }
    }
    if !tags.is_empty() {
        ui.separator();
    }
    result
}

fn paint_card(ui: &Ui, rect: Rect, response: &Response, fill: Color32, c: &Colors) {
    let border = if response.has_focus() {
        Stroke::new(2.0, c.primary)
    } else if response.hovered() {
        Stroke::new(1.0, mix(c.line, c.muted, 0.6))
    } else {
        Stroke::new(1.0, c.line)
    };
    ui.painter().rect(rect, c.round(12), fill, border, StrokeKind::Inside);
}

fn paint_chips(ui: &Ui, chips: Vec<(Rect, Mark, Color32, Arc<Galley>)>, offset: Vec2, c: &Colors) {
    for (rect, mark, color, galley) in chips {
        let rect = rect.translate(offset);
        ui.painter().rect_filled(rect, c.round(13), c.hover);
        mark.paint(ui.painter(), pos2(rect.left() + 15.0, rect.center().y), color);
        ui.painter().galley(pos2(rect.left() + 27.0, rect.center().y - galley.size().y / 2.0), galley, color);
    }
}

// ------------------------------------------------------------- group cards

fn group_grid(ui: &mut Ui, list: &List, data: &Data, actions: &mut Vec<Action>) {
    let width = ui.available_width();
    let columns = (((width + GAP) / (230.0 + GAP)) as usize).clamp(1, 6);
    let size = vec2((width - GAP * (columns - 1) as f32) / columns as f32, GROUP_HEIGHT);
    let origin = ui.cursor().min;
    for (index, group) in list.groups.iter().enumerate() {
        let corner = origin + (size + Vec2::splat(GAP)) * vec2((index % columns) as f32, (index / columns) as f32);
        let rect = Rect::from_min_size(corner, size);
        if ui.is_rect_visible(rect) {
            let sheets = list.previews.get(&group.id).map_or(&[][..], Vec::as_slice);
            group_card(ui, rect, group, sheets, data, actions);
        }
    }
    let rows = list.groups.len().div_ceil(columns);
    ui.allocate_space(vec2(width, rows as f32 * (size.y + GAP)));
}

/// A folder in the color of its first tag, with the latest notes sticking out on a sheet of paper.
fn group_card(ui: &mut Ui, rect: Rect, group: &Group, sheets: &[String], data: &Data, actions: &mut Vec<Action>) {
    let c = colors(ui);
    let id = Id::new(("group", &group.id));
    let response = ui.interact(rect, id, Sense::click_and_drag());
    describe(&response, WidgetType::Button, &group.name);

    let tags: Vec<&Tag> = group.tag_ids.iter().filter_map(|id| data.tag(id)).collect();
    let tint = tags.first().map_or(c.primary, |tag| tag_color(&tag.color));
    let is_over = response.hovered();
    let back = mix(c.raised, tint, if is_over { 0.52 } else { 0.42 });
    let front = mix(c.raised, tint, if is_over { 0.24 } else { 0.17 });
    let front_top = rect.bottom() - 80.0;

    // The back of the folder with its tab.
    let tab = Rect::from_min_size(rect.min, vec2(rect.width() * 0.4, 24.0));
    ui.painter().rect_filled(tab, c.round(9), back);
    let body = Rect::from_min_max(pos2(rect.left(), rect.top() + 11.0), rect.max);
    ui.painter().rect_filled(body, CornerRadius { nw: 0, ne: c.round(11), sw: c.round(12), se: c.round(12) }, back);

    // The paper.
    let paper = Rect::from_min_max(pos2(rect.left() + 11.0, rect.top() + 20.0), pos2(rect.right() - 11.0, front_top + 10.0));
    ui.painter().rect_filled(paper, c.round(6), c.raised);
    if sheets.is_empty() {
        ui.painter().text(pos2(paper.left() + 11.0, paper.top() + 9.0), Align2::LEFT_TOP, "No notes yet", text(13.0), c.muted);
    }
    for (index, line) in sheets.iter().enumerate() {
        let y = paper.top() + 19.0 + index as f32 * 23.0;
        ui.painter().circle_filled(pos2(paper.left() + 13.0, y), 2.0, tint);
        let line = one_line(ui, line, text(13.0), c.text, paper.width() - 32.0);
        ui.painter().galley(pos2(paper.left() + 22.0, y - line.size().y / 2.0), line, c.text);
    }

    // The front with everything about the group itself.
    let cover = Rect::from_min_max(pos2(rect.left(), front_top), rect.max);
    ui.painter().rect_filled(cover, c.round(12), front);
    if response.has_focus() {
        ui.painter().rect_stroke(rect, c.round(12), Stroke::new(2.0, c.primary), StrokeKind::Inside);
    }
    let left = cover.left() + 18.0;
    let name = one_line(ui, &group.name, bold(16.0), c.text, cover.width() - 68.0);
    ui.painter().galley(pos2(left, cover.top() + 27.0 - name.size().y / 2.0), name, c.text);
    let details = format!("{}  ·  {}", count(group.note_count as usize, "note"), ago(group.edited_at));
    let details = one_line(ui, &details, text(13.0), mix(c.muted, c.text, 0.3), cover.width() - 104.0);
    ui.painter().galley(pos2(left, cover.top() + 55.0 - details.size().y / 2.0), details, c.text);
    for (index, tag) in tags.iter().take(5).enumerate() {
        let center = pos2(cover.right() - 22.0 - index as f32 * 12.0, cover.top() + 55.0);
        ui.painter().circle(center, 5.0, tag_color(&tag.color), Stroke::new(1.5, front));
    }

    let more = Rect::from_center_size(pos2(cover.right() - 27.0, cover.top() + 27.0), Vec2::splat(32.0));
    let more = icon_button_at(ui, more, id.with("more"), icon::MORE, "More");
    menu(&more, |ui| group_menu(ui, group, data, actions));
    context_menu(&response, |ui| group_menu(ui, group, data, actions));
    if response.clicked() {
        actions.push(Action::ShowGroup(Some(group.id.clone())));
    }
    let names: Vec<&str> = tags.iter().map(|tag| tag.name.as_str()).collect();
    response.dnd_set_drag_payload(Dragged::Group { id: group.id.clone(), label: group.name.clone() });
    if !names.is_empty() {
        response.on_hover_text(names.join(", "));
    }
}

fn group_menu(ui: &mut Ui, group: &Group, data: &Data, actions: &mut Vec<Action>) {
    if menu_item(ui, icon::FOLDER, "Open") {
        actions.push(Action::ShowGroup(Some(group.id.clone())));
    }
    submenu(ui, icon::TAG, "Tags", |ui| {
        if let Some(tags) = tag_choices(ui, &data.tags, &group.tag_ids) {
            actions.push(Action::GroupTags(group.id.clone(), tags));
        }
        if menu_item(ui, icon::ADD, "New tag") {
            actions.push(Action::EditTag(None, NewFor::Group(group.id.clone())));
        }
    });
    if menu_item(ui, icon::EDIT, "Rename") {
        actions.push(Action::EditGroup(Some(group.clone()), Vec::new()));
    }
    ui.separator();
    if menu_danger(ui, icon::TRASH, "Delete group") {
        actions.push(Action::Ask(Box::new(Confirm::delete_group(group))));
    }
}

/// The label that follows the mouse while a card is dragged onto a tag.
pub fn draw_dragged(ui: &Ui) {
    let Some(dragged) = DragAndDrop::payload::<Dragged>(ui.ctx()) else { return };
    let Some(pointer) = ui.input(|input| input.pointer.interact_pos()) else { return };
    let c = colors(ui);
    let (symbol, label) = match &*dragged {
        Dragged::Notes { label, .. } => (icon::NOTE, label),
        Dragged::Group { label, .. } => (icon::FOLDER, label),
    };
    let label = one_line(ui, label, text(13.5), c.on_soft, 200.0);
    let rect = Rect::from_min_size(pointer + vec2(12.0, 8.0), vec2(label.size().x + 48.0, 36.0));
    let painter = ui.ctx().layer_painter(LayerId::new(Order::Tooltip, Id::new("dragged")));
    painter.rect(rect, c.round(8), c.soft, Stroke::new(1.0, c.primary), StrokeKind::Inside);
    painter.text(rect.left_center() + vec2(17.0, 0.0), Align2::CENTER_CENTER, symbol, symbols(15.0), c.on_soft);
    painter.galley(pos2(rect.left() + 34.0, rect.center().y - label.size().y / 2.0), label, c.on_soft);
    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
}
