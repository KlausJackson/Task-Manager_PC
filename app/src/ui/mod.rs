//! Everything inside the window.
//!
//! The parts of a page only draw, and put what the user did into a list of [`Action`]s. Those run
//! after drawing, in [`View::run`], which is the only place that changes data.

mod cards;
mod dialogs;
mod doc;
mod editor;
mod pages;
#[cfg(test)]
mod tests;
pub mod theme;
mod time;
mod widgets;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use egui::{
    pos2, vec2, Align2, CentralPanel, Color32, Context, CursorIcon, Frame, Id, Key, Margin, Modifiers, Order, Panel,
    Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, ThemePreference, Ui, WidgetType,
};
use task_core::{Group, Note, Notification, Result, SortField, Store, Tag};

use crate::look::{Look, Material, Themes};
use crate::raster::Backdrop;
use crate::system;
use cards::{Dragged, List};
use dialogs::{Confirm, Dialog, GroupForm, TagForm};
use editor::Editor;
use theme::{bold, colors, icon, symbols, text};
use widgets::{button_sized, describe, icon_button_at, Kind, Mark};

pub use time::now;

const SNACK_TIME: f64 = 5.0;
/// How often "5 minutes ago" and "overdue" are brought up to date.
const REFRESH: f64 = 60.0;

/// Something the window should show when it opens.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Note(String),
    NewNote,
    Notifications,
}

/// What only the window itself can do, and what must not block it.
#[derive(Debug, PartialEq)]
pub enum Host {
    PickFiles { note: String },
    PickThemes,
    CopyFiles { note: String, paths: Vec<PathBuf> },
    /// The colors or the size of everything.
    ThemeChanged,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Page {
    Notes,
    Groups,
    Editor,
    Notifications,
    Trash,
    Settings,
}

#[derive(Clone, Debug)]
enum Action {
    Go(Page),
    ShowTag(String),
    ShowGroup(Option<String>),
    Edit(String),
    NewNote,
    Back,
    /// Search, filter or sorting changed.
    Search,
    Sort(SortField, bool),
    ToggleTask { note: String, index: usize, checked: bool },
    Pin(String, bool),
    TrashNote(String),
    Restore(String),
    DeleteNote(String),
    EmptyTrash,
    NoteTags(String, Vec<String>),
    GroupTags(String, Vec<String>),
    DropOnTag(Dragged, Tag),
    MoveToGroup(String, Option<Group>),
    Ask(Box<Confirm>),
    EditTag(Option<Tag>, NewFor),
    EditGroup(Option<Group>, Option<String>),
    TagNote { tag: String, note: String, on: bool },
    SaveTag,
    SaveGroup,
    DeleteTag(String),
    DeleteGroup(String),
    CloseDialog,
    OpenNotification(Notification),
    MarkRead(Option<i64>),
    DeleteNotification(i64),
    Set(&'static str, String),
    Autostart(bool),
    PickThemes,
    /// The name of an imported theme, or nothing for the usual look.
    Wear(String),
    RemoveTheme(String),
    PickFiles,
    OpenFile(String),
    RemoveFile(String),
    /// Moves the open note to the trash.
    Discard,
}

/// What gets the tag that is about to be created.
#[derive(Clone, Debug, PartialEq)]
enum NewFor {
    Nothing,
    OpenNote,
    Note(String),
    Group(String),
}

/// What every page needs to know.
#[derive(Default)]
struct Data {
    tags: Vec<Tag>,
    groups: Vec<Group>,
    unread: usize,
    settings: HashMap<String, String>,
    /// Names of the imported themes. Only the settings need them.
    themes: Vec<String>,
    /// The theme in use only works in light or in dark.
    forced_dark: Option<bool>,
}

impl Data {
    fn tag(&self, id: &str) -> Option<&Tag> {
        self.tags.iter().find(|tag| tag.id == id)
    }

    fn group(&self, id: &str) -> Option<&Group> {
        self.groups.iter().find(|group| group.id == id)
    }

    fn setting(&self, key: &str) -> Option<&str> {
        self.settings.get(key).map(String::as_str)
    }

    fn font_size(&self) -> u8 {
        let size = self.setting("fontSize").and_then(|size| size.parse().ok());
        size.filter(|size| theme::FONT_SIZES.contains(size)).unwrap_or(theme::FONT_SIZE)
    }

    fn load(&mut self, store: &Store) -> Result<()> {
        self.tags = store.tags()?;
        self.groups = store.groups()?;
        self.unread = store.notifications()?.iter().filter(|item| !item.is_read).count();
        self.settings = store.settings()?;
        Ok(())
    }
}

struct Snack {
    text: String,
    undo: Option<Action>,
    until: f64,
}

/// The picture behind everything, and what it was painted for.
#[derive(Default)]
struct Picture {
    key: Option<((u32, u32), u32, bool, bool)>,
    pixels: Vec<u32>,
    /// The same in another size, while the size of the window still changes.
    stretched: Vec<u32>,
    stretched_to: (u32, u32),
    id: u64,
}

impl Picture {
    fn stretch(&mut self, to: (u32, u32)) {
        let Some((from, ..)) = self.key else { return };
        let ((from_w, from_h), (to_w, to_h)) = ((from.0 as usize, from.1 as usize), (to.0 as usize, to.1 as usize));
        self.stretched.clear();
        for y in 0..to_h {
            let row = &self.pixels[y * from_h / to_h * from_w..][..from_w];
            self.stretched.extend((0..to_w).map(|x| row[x * from_w / to_w]));
        }
        self.stretched_to = to;
        self.id += 1;
    }
}

pub struct View {
    ctx: Context,
    data: Data,
    page: Page,
    /// Where "back" leads from the editor.
    return_to: Page,
    list: List,
    trash: List,
    editor: Option<Editor>,
    notifications: Vec<Notification>,
    is_autostart: bool,
    dialog: Option<Dialog>,
    snack: Option<Snack>,
    look: Option<Look>,
    /// The window lets something show through.
    is_see_through: bool,
    picture: Picture,
    refresh_at: f64,
    /// Taken by the window after every frame.
    pub host: Vec<Host>,
    /// Data was changed. Reset by the window.
    pub has_changed: bool,
}

impl View {
    pub fn new(ctx: &Context, store: &mut Store) -> Self {
        theme::install(ctx);
        let mut view = Self {
            ctx: ctx.clone(),
            data: Data::default(),
            page: Page::Notes,
            return_to: Page::Notes,
            list: List::default(),
            trash: List::default(),
            editor: None,
            notifications: Vec::new(),
            is_autostart: false,
            dialog: None,
            snack: None,
            look: None,
            is_see_through: false,
            picture: Picture::default(),
            refresh_at: 0.0,
            host: vec![Host::ThemeChanged],
            has_changed: false,
        };
        view.reload(store);
        view.apply_theme();
        view.wear(store);
        view
    }

    /// `None` follows Windows.
    pub fn is_dark(&self) -> Option<bool> {
        if self.data.forced_dark.is_some() {
            return self.data.forced_dark;
        }
        match self.data.setting("theme") {
            Some("light") => Some(false),
            Some("dark") => Some(true),
            _ => None,
        }
    }

    fn apply_theme(&self) {
        theme::set_font_size(&self.ctx, self.data.font_size());
        self.ctx.set_theme(match self.is_dark() {
            Some(false) => ThemePreference::Light,
            Some(true) => ThemePreference::Dark,
            None => ThemePreference::System,
        });
    }

    /// Puts on the theme from the settings.
    fn wear(&mut self, store: &Store) {
        let name = self.data.setting("themeFile").filter(|name| !name.is_empty());
        let look = name.map(|name| Themes::new(store.folder()).load(name)).transpose().unwrap_or_else(|error| {
            self.say(error, None);
            None
        });
        let fonts = |look: &Option<Look>| look.as_ref().map(|look| look.fonts.clone()).unwrap_or_default();
        // Fonts are slow to change, because every letter has to be drawn again.
        if fonts(&look) != fonts(&self.look) {
            theme::set_fonts(&self.ctx, &fonts(&look));
        }
        theme::set_look(&self.ctx, look.as_ref());
        self.data.forced_dark = look.as_ref().and_then(|look| look.is_dark);
        self.look = look;
        self.picture = Picture { id: self.picture.id + 1, ..Default::default() };
        self.apply_theme();
        self.host.push(Host::ThemeChanged);
    }

    pub fn import_themes(&mut self, files: Vec<PathBuf>, store: &mut Store) {
        let themes = Themes::new(store.folder());
        let mut last = None;
        let mut problem = None;
        for file in files {
            match themes.import(&file) {
                Ok(name) => last = Some(name),
                Err(error) => {
                    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    problem = Some(format!("{name}: {error}."));
                }
            }
        }
        if let Some(name) = last {
            let result = self.run(Action::Wear(name), store);
            self.report(result);
        }
        if let Some(problem) = problem {
            self.say(problem, None);
        }
        self.ctx.request_repaint();
    }

    pub fn material(&self) -> Material {
        self.look.as_ref().map_or_else(Material::default, |look| look.material)
    }

    /// Whether the window can do what [`View::material`] asks for. Otherwise it is made solid.
    pub fn set_see_through(&mut self, is_see_through: bool) {
        self.is_see_through = is_see_through;
    }

    /// What is behind everything, for a window of this many pixels. Painting takes too long to do it
    /// for every step of a window that `is_resizing`.
    pub fn backdrop(&mut self, size: (u32, u32), scale: f32, is_resizing: bool) -> Backdrop<'_> {
        let is_dark = self.ctx.theme() == egui::Theme::Dark;
        let paper = theme::of(is_dark).paper;
        let Some(look) = &self.look else { return paper.into() };
        if !look.has_picture(is_dark) {
            let window = look.color("window", is_dark).unwrap_or(paper);
            return if self.is_see_through { window } else { paper.blend(window) }.into();
        }
        let key = Some((size, scale.to_bits(), is_dark, self.is_see_through));
        let only_size_differs = self.picture.key.is_some_and(|(_, a, b, c)| (a, b, c) == (scale.to_bits(), is_dark, self.is_see_through));
        if is_resizing && self.picture.key != key && only_size_differs {
            let picture = &mut self.picture;
            if picture.stretched_to != size {
                picture.stretch(size);
            }
            return Backdrop { color: paper, picture: Some(&picture.stretched), id: picture.id };
        }
        if self.picture.key != key {
            let below = (!self.is_see_through).then_some(paper);
            // The old one goes first, so there are never two of them.
            self.picture.pixels = Vec::new();
            self.picture = Picture { key, pixels: look.paint(is_dark, size, scale, paper, below), id: self.picture.id + 1, ..Default::default() };
        }
        Backdrop { color: paper, picture: Some(&self.picture.pixels), id: self.picture.id }
    }

    pub fn open(&mut self, request: Request, store: &mut Store) {
        self.dialog = None;
        let result = match request {
            Request::NewNote => self.run(Action::NewNote, store),
            Request::Notifications => self.run(Action::Go(Page::Notifications), store),
            Request::Note(id) => self.open_note(&id, store),
        };
        self.report(result);
    }

    /// Saves the open note. Without this, the last half second of typing would be lost.
    pub fn save(&mut self, store: &mut Store) {
        if let Some(editor) = &mut self.editor {
            let result = editor.save(store, false);
            self.report(result);
        }
    }

    /// Something changed from outside, like a reminder that became due.
    pub fn reload(&mut self, store: &mut Store) {
        let result = self.load(store);
        self.report(result);
        self.ctx.request_repaint();
    }

    /// Copying files has finished.
    pub fn files_added(&mut self, note: &str, error: Option<String>, store: &mut Store) {
        if let Some(editor) = self.editor.as_mut().filter(|editor| editor.id() == note) {
            let result = editor.reload_files(store);
            self.report(result);
        }
        if let Some(error) = error {
            self.say(error, None);
        }
        self.ctx.request_repaint();
    }

    fn report(&mut self, result: Result<()>) {
        if let Err(error) = result {
            self.say(error.to_string(), None);
        }
    }

    fn say(&mut self, text: impl Into<String>, undo: Option<Action>) {
        let until = self.ctx.input(|input| input.time) + SNACK_TIME;
        self.snack = Some(Snack { text: text.into(), undo, until });
        self.ctx.request_repaint();
    }

    fn load(&mut self, store: &Store) -> Result<()> {
        self.data.load(store)?;
        self.refresh_at = self.ctx.input(|input| input.time) + REFRESH;
        match self.page {
            Page::Notes | Page::Groups => self.list.load(store, &self.data, self.page == Page::Groups)?,
            Page::Trash => self.trash.show_notes(store.trash()?),
            Page::Notifications => self.notifications = store.notifications()?,
            Page::Settings => {
                self.is_autostart = system::is_autostart();
                self.data.themes = Themes::new(store.folder()).list();
            }
            Page::Editor => {}
        }
        Ok(())
    }

    /// Leaves the open page. A note that cannot be saved stays open, so nothing gets lost.
    fn go(&mut self, page: Page, store: &mut Store) -> Result<()> {
        if let Some(editor) = &mut self.editor {
            editor.save(store, false)?;
        }
        self.editor = None;
        match page {
            Page::Notes | Page::Groups => self.return_to = page,
            Page::Editor => {}
            _ => self.return_to = Page::Notes,
        }
        self.page = page;
        self.list.reset_view();
        // Nothing of another page needs to stay in memory.
        self.notifications = Vec::new();
        self.trash = List::default();
        self.load(store)
    }

    fn open_note(&mut self, id: &str, store: &mut Store) -> Result<()> {
        if self.editor.as_ref().is_some_and(|editor| editor.id() == id) {
            return Ok(());
        }
        let note = store.note(id)?;
        if note.is_deleted {
            self.say("This note is in the trash.", None);
            return self.go(Page::Trash, store);
        }
        self.go(Page::Editor, store)?;
        self.editor = Some(Editor::open(note));
        Ok(())
    }

    // ------------------------------------------------------------- drawing

    pub fn frame(&mut self, ui: &mut Ui, store: &mut Store) {
        let time = ui.input(|input| input.time);
        if time >= self.refresh_at {
            let result = self.load(store);
            self.report(result);
        }
        ui.ctx().request_repaint_after(Duration::from_secs_f64((self.refresh_at - time).max(1.0)));

        let mut actions = Vec::new();
        self.shortcuts(ui, &mut actions);
        self.sidebar(ui, &mut actions);
        let c = colors(ui);
        let margin = if self.page == Page::Editor { Margin { left: 16, right: 8, top: 12, bottom: 0 } } else { Margin { left: 26, right: 12, top: 18, bottom: 0 } };
        CentralPanel::default().frame(Frame::new().fill(c.page).inner_margin(margin)).show_inside(ui, |ui| {
            match self.page {
                Page::Notes => cards::notes_page(ui, &mut self.list, &self.data, &mut actions),
                Page::Groups => cards::groups_page(ui, &mut self.list, &self.data, &mut actions),
                Page::Trash => cards::trash_page(ui, &mut self.trash, &self.data, &mut actions),
                Page::Notifications => pages::notifications(ui, &self.notifications, &mut actions),
                Page::Settings => pages::settings(ui, &self.data, self.is_autostart, &mut actions),
                Page::Editor => {
                    if let Some(editor) = &mut self.editor {
                        editor.show(ui, &self.data, &mut actions);
                    }
                }
            }
        });
        self.files_from_outside(ui);
        if let Some(dialog) = &mut self.dialog {
            dialogs::show(ui.ctx(), dialog, &self.data, &mut actions);
        }
        self.draw_snack(ui, &mut actions);
        cards::draw_dragged(ui);

        if let Some(editor) = &mut self.editor {
            let result = editor.autosave(ui.ctx(), store);
            self.has_changed = true;
            self.report(result);
        }
        if !actions.is_empty() {
            // What was drawn is out of date now.
            ui.ctx().request_repaint();
        }
        self.has_changed |= !actions.is_empty();
        for action in actions {
            let result = self.run(action, store);
            self.report(result);
        }
    }

    fn shortcuts(&mut self, ui: &Ui, actions: &mut Vec<Action>) {
        if self.dialog.is_some() || egui::Popup::is_any_open(ui.ctx()) {
            return;
        }
        let pressed = |modifiers, key| ui.input_mut(|input| input.consume_key(modifiers, key));
        if pressed(Modifiers::CTRL, Key::N) {
            actions.push(Action::NewNote);
        }
        if pressed(Modifiers::CTRL, Key::F) {
            if !matches!(self.page, Page::Notes | Page::Groups) {
                actions.push(Action::Go(Page::Notes));
            }
            ui.memory_mut(|memory| memory.request_focus(cards::search_id()));
        }
        let sizes = theme::FONT_SIZES;
        let current = sizes.iter().position(|size| *size == self.data.font_size()).unwrap_or(0);
        let mut size = None;
        if pressed(Modifiers::CTRL, Key::Plus) || pressed(Modifiers::CTRL, Key::Equals) {
            size = sizes.get(current + 1).copied();
        }
        if pressed(Modifiers::CTRL, Key::Minus) {
            size = current.checked_sub(1).map(|index| sizes[index]);
        }
        if pressed(Modifiers::CTRL, Key::Num0) {
            size = Some(theme::FONT_SIZE);
        }
        if let Some(size) = size {
            actions.push(Action::Set("fontSize", size.to_string()));
        }
        if self.page == Page::Editor && pressed(Modifiers::NONE, Key::Escape) {
            actions.push(Action::Back);
        }
    }

    fn sidebar(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors(ui);
        let frame = Frame::new().fill(c.side).inner_margin(Margin { left: 12, right: 12, top: 18, bottom: 14 });
        let panel = Panel::left("sidebar").resizable(false).exact_size(228.0).show_separator_line(true).frame(frame);
        panel.show_inside(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            let width = ui.available_width();
            if button_sized(ui, Kind::Primary, Some(icon::ADD), "New note", Some(width)).clicked() {
                actions.push(Action::NewNote);
            }
            ui.add_space(12.0);
            let page = self.page;
            let is_notes = page == Page::Notes && self.list.tag.is_none();
            let unread = match self.data.unread {
                0 => String::new(),
                1..=99 => self.data.unread.to_string(),
                _ => "99+".into(),
            };
            for (symbol, label, target, is_current, badge) in [
                (icon::NOTE, "Notes", Page::Notes, is_notes, ""),
                (icon::FOLDER, "Groups", Page::Groups, page == Page::Groups, ""),
                (icon::BELL, "Notifications", Page::Notifications, page == Page::Notifications, &unread),
                (icon::TRASH, "Trash", Page::Trash, page == Page::Trash, ""),
            ] {
                if nav(ui, Mark::Symbol(symbol), label, is_current, badge, true).clicked() {
                    actions.push(Action::Go(target));
                }
            }

            ui.add_space(16.0);
            let (rect, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
            ui.painter().text(rect.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, "Tags", bold(13.0), c.muted);
            let add = Rect::from_center_size(rect.right_center() - vec2(16.0, 0.0), egui::Vec2::splat(30.0));
            if icon_button_at(ui, add, Id::new("new tag"), icon::ADD, "New tag").clicked() {
                actions.push(Action::EditTag(None, NewFor::Nothing));
            }

            let list_height = ui.available_height() - 50.0;
            ScrollArea::vertical().max_height(list_height).auto_shrink([false, false]).show(ui, |ui| {
                if self.data.tags.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new("Tags group your notes and tasks, for example Work or Home.").font(text(13.0)).color(c.muted));
                }
                for tag in &self.data.tags {
                    let is_current = page == Page::Notes && self.list.tag.as_ref() == Some(&tag.id);
                    let row = nav(ui, Mark::tag(tag), &tag.name, is_current, &tag.note_count.to_string(), false);
                    if row.dnd_hover_payload::<Dragged>().is_some() {
                        ui.painter().rect_stroke(row.rect, 8, Stroke::new(2.0, c.primary), StrokeKind::Inside);
                    }
                    if let Some(dragged) = row.dnd_release_payload::<Dragged>() {
                        actions.push(Action::DropOnTag((*dragged).clone(), tag.clone()));
                    }
                    if row.clicked() {
                        actions.push(Action::ShowTag(tag.id.clone()));
                    }
                    if row.secondary_clicked() {
                        actions.push(Action::EditTag(Some(tag.clone()), NewFor::Nothing));
                    }
                    row.on_hover_text("Right-click to edit");
                }
            });
            ui.add_space(6.0);
            if nav(ui, Mark::Symbol(icon::SETTINGS), "Settings", page == Page::Settings, "", false).clicked() {
                actions.push(Action::Go(Page::Settings));
            }
        });
    }

    /// Files can be dropped anywhere on an open note.
    fn files_from_outside(&mut self, ui: &Ui) {
        let Some(editor) = &self.editor else { return };
        let (is_hovering, dropped) = ui.input(|input| {
            let paths: Vec<PathBuf> = input.raw.dropped_files.iter().filter_map(|file| file.path.clone()).collect();
            (!input.raw.hovered_files.is_empty(), paths)
        });
        if is_hovering {
            let c = colors(ui);
            let painter = ui.ctx().layer_painter(egui::LayerId::new(Order::Foreground, Id::new("drop files")));
            let rect = ui.ctx().content_rect().shrink(8.0);
            painter.rect(rect, 12, c.soft.gamma_multiply(0.85), Stroke::new(2.0, c.primary), StrokeKind::Inside);
            painter.text(rect.center(), Align2::CENTER_CENTER, "Drop files to attach them", bold(18.0), c.on_soft);
        }
        if !dropped.is_empty() {
            self.host.push(Host::CopyFiles { note: editor.id().into(), paths: dropped });
        }
    }

    fn draw_snack(&mut self, ui: &Ui, actions: &mut Vec<Action>) {
        let time = ui.input(|input| input.time);
        let Some(snack) = self.snack.take_if(|snack| snack.until <= time).map_or(self.snack.as_ref(), |_| None) else { return };
        ui.ctx().request_repaint_after(Duration::from_secs_f64(snack.until - time));
        let c = colors(ui);
        let mut is_done = false;
        egui::Area::new(Id::new("snack")).order(Order::Tooltip).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -20.0)).show(ui.ctx(), |ui| {
            Frame::new().fill(c.text).corner_radius(c.round(10)).inner_margin(Margin::symmetric(16, 10)).show(ui, |ui| {
                ui.set_max_width(520.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&snack.text).color(c.raised));
                    if let Some(undo) = &snack.undo {
                        let label = RichText::new("Undo").font(bold(14.0)).color(theme::mix(c.raised, Color32::from_rgb(0x4f, 0xa8, 0x88), 0.6));
                        if ui.add(egui::Button::new(label).frame(false)).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            actions.push(undo.clone());
                            is_done = true;
                        }
                    }
                });
            });
        });
        if is_done {
            self.snack = None;
        }
    }

    // ------------------------------------------------------------- actions

    fn run(&mut self, action: Action, store: &mut Store) -> Result<()> {
        match action {
            Action::Go(page) => {
                self.list.tag = None;
                self.list.group = None;
                return self.go(page, store);
            }
            Action::ShowTag(id) => {
                self.list.tag = Some(id);
                self.list.group = None;
                return self.go(Page::Notes, store);
            }
            Action::ShowGroup(id) => {
                self.list.tag = None;
                self.list.group = id;
                return self.go(Page::Groups, store);
            }
            Action::Edit(id) => return self.open_note(&id, store),
            Action::NewNote => {
                self.go(Page::Editor, store)?;
                self.editor = Some(Editor::create(self.list.group.clone(), self.list.tag.clone()));
                return Ok(());
            }
            Action::Back => return self.go(self.return_to, store),
            Action::Search => self.list.reset_view(),
            Action::Sort(field, ascending) => {
                store.set_setting("sortBy", cards::sort_key(field))?;
                store.set_setting("sortAscending", &ascending.to_string())?;
            }
            Action::ToggleTask { note, index, checked } => {
                store.set_task_checked(&note, index, checked, now())?;
                // Not reloaded: sorted by "last edited", the card would jump away from under the mouse.
                self.list.set_checked(&note, index, checked);
                return Ok(());
            }
            Action::Pin(id, pinned) => store.set_pinned(&id, pinned, now())?,
            Action::TrashNote(id) => {
                store.move_to_trash(&id, now())?;
                self.say("Moved to the trash.", Some(Action::Restore(id)));
            }
            Action::Restore(id) => {
                store.restore(&id, now())?;
                if self.page == Page::Trash {
                    self.say("Restored.", None);
                }
            }
            Action::DeleteNote(id) => store.delete_permanently(&id)?,
            Action::EmptyTrash => store.empty_trash()?,
            Action::NoteTags(id, tags) => store.set_note_tags(&id, tags)?,
            Action::GroupTags(id, tags) => store.set_group_tags(&id, tags)?,
            Action::DropOnTag(dragged, tag) => {
                match dragged {
                    Dragged::Note { id, .. } => store.toggle_tag_note(&tag.id, &id, true)?,
                    Dragged::Group { id, .. } => store.toggle_tag_group(&tag.id, &id, true)?,
                }
                self.say(format!("Added tag \"{}\".", tag.name), None);
            }
            Action::MoveToGroup(note, group) => {
                store.set_note_group(&note, group.as_ref().map(|group| group.id.as_str()), now())?;
                self.say(group.map_or("Removed from group.".into(), |group| format!("Added to \"{}\".", group.name)), None);
            }
            Action::Ask(confirm) => {
                let below = self.dialog.take().map(Box::new);
                self.dialog = Some(Dialog::Confirm { confirm: *confirm, below });
                return Ok(());
            }
            Action::EditTag(tag, new_for) => {
                let notes = if tag.is_some() { store.search(&Default::default())? } else { Vec::new() };
                self.dialog = Some(Dialog::Tag(TagForm::new(tag, new_for, notes, self.data.tags.len())));
                return Ok(());
            }
            Action::EditGroup(group, note) => {
                self.dialog = Some(Dialog::Group(GroupForm::new(group, note, self.list.tag.clone())));
                return Ok(());
            }
            Action::TagNote { tag, note, on } => {
                store.toggle_tag_note(&tag, &note, on)?;
                if let Some(editor) = self.editor.as_mut().filter(|editor| editor.id() == note) {
                    editor.set_tag(&tag, on);
                }
            }
            Action::SaveTag => self.save_tag(store)?,
            Action::SaveGroup => self.save_group(store)?,
            Action::DeleteTag(id) => {
                store.delete_tag(&id)?;
                self.dialog = None;
                if self.list.tag.as_ref() == Some(&id) {
                    self.list.tag = None;
                }
            }
            Action::DeleteGroup(id) => {
                store.delete_group(&id)?;
                self.dialog = None;
                if self.list.group.as_ref() == Some(&id) {
                    self.list.group = None;
                }
            }
            Action::CloseDialog => {
                self.dialog = match self.dialog.take() {
                    Some(Dialog::Confirm { below: Some(below), .. }) => Some(*below),
                    _ => None,
                };
                return Ok(());
            }
            Action::OpenNotification(item) => {
                store.mark_read(Some(item.id))?;
                match item.note_id {
                    Some(id) => return self.open_note(&id, store),
                    None => self.say("This note was deleted.", None),
                }
            }
            Action::MarkRead(id) => store.mark_read(id)?,
            Action::DeleteNotification(id) => store.delete_notification(id)?,
            Action::Set(key, value) => {
                store.set_setting(key, &value)?;
                self.data.settings.insert(key.into(), value);
                if matches!(key, "theme" | "fontSize") {
                    self.apply_theme();
                    self.host.push(Host::ThemeChanged);
                }
            }
            Action::Autostart(enabled) => system::set_autostart(enabled)?,
            Action::PickThemes => {
                self.host.push(Host::PickThemes);
                return Ok(());
            }
            Action::Wear(name) => {
                store.set_setting("themeFile", &name)?;
                self.data.settings.insert("themeFile".into(), name);
                self.wear(store);
            }
            Action::RemoveTheme(name) => {
                Themes::new(store.folder()).remove(&name)?;
                return self.run(Action::Wear(String::new()), store);
            }
            Action::PickFiles => {
                if let Some(editor) = &mut self.editor {
                    // Files belong to a stored note, so even a blank one is stored first.
                    editor.save(store, true)?;
                    self.host.push(Host::PickFiles { note: editor.id().into() });
                }
                return Ok(());
            }
            Action::OpenFile(id) => return Ok(system::open_file(&store.attachment_path(&id)?)?),
            Action::RemoveFile(id) => {
                store.delete_attachment(&id)?;
                if let Some(editor) = &mut self.editor {
                    editor.reload_files(store)?;
                }
            }
            Action::Discard => {
                let Some(mut editor) = self.editor.take() else { return Ok(()) };
                if editor.save(store, false).is_ok() && editor.is_stored() {
                    store.move_to_trash(editor.id(), now())?;
                    self.say("Moved to the trash.", Some(Action::Restore(editor.id().into())));
                }
                return self.go(self.return_to, store);
            }
        }
        self.load(store)
    }

    fn save_tag(&mut self, store: &mut Store) -> Result<()> {
        let Some(Dialog::Tag(form)) = &mut self.dialog else { return Ok(()) };
        let id = match store.save_tag(form.id.clone(), &form.name, &form.color) {
            Ok(id) => id,
            Err(error) => {
                form.error = error.to_string();
                form.focus = true;
                return Ok(());
            }
        };
        let new_for = form.new_for.clone();
        self.dialog = None;
        match new_for {
            NewFor::Nothing => Ok(()),
            NewFor::Note(note) => store.toggle_tag_note(&id, &note, true),
            NewFor::Group(group) => store.toggle_tag_group(&id, &group, true),
            NewFor::OpenNote => {
                if let Some(editor) = &mut self.editor {
                    editor.set_tag(&id, true);
                    editor.touch();
                }
                Ok(())
            }
        }
    }

    fn save_group(&mut self, store: &mut Store) -> Result<()> {
        let Some(Dialog::Group(form)) = &mut self.dialog else { return Ok(()) };
        let group = match store.save_group(form.id.clone(), &form.name, form.tag_ids.clone(), now()) {
            Ok(group) => group,
            Err(error) => {
                form.error = error.to_string();
                form.focus = true;
                return Ok(());
            }
        };
        let note = form.note.take();
        self.dialog = None;
        match note {
            Some(note) => self.run(Action::MoveToGroup(note, Some(group)), store),
            None => Ok(()),
        }
    }
}

fn nav(ui: &mut Ui, mark: Mark, label: &str, is_current: bool, badge: &str, is_loud: bool) -> egui::Response {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    describe(&response, WidgetType::Button, label);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter();
    if is_current {
        painter.rect_filled(rect, c.round(8), c.soft);
    } else if response.hovered() || response.has_focus() {
        painter.rect_filled(rect, c.round(8), c.hover);
    }
    let front = if is_current { c.on_soft } else { c.text };
    match mark {
        Mark::Symbol(symbol) => drop(painter.text(pos2(rect.left() + 22.0, rect.center().y), Align2::CENTER_CENTER, symbol, symbols(16.0), front)),
        dot => dot.paint(painter, pos2(rect.left() + 22.0, rect.center().y), front),
    }
    let mut right = rect.right() - 10.0;
    if !badge.is_empty() {
        let (font, color) = if is_loud { (bold(12.5), c.on_primary) } else { (text(13.0), c.muted) };
        let galley = painter.layout_no_wrap(badge.into(), font, color);
        let size = galley.size();
        let place = Rect::from_min_size(pos2(right - size.x, rect.center().y - size.y / 2.0), size);
        if is_loud {
            painter.rect_filled(place.expand2(vec2(6.0, 1.0)).translate(vec2(-4.0, 0.0)), c.round(9), c.primary);
            painter.galley(place.min - vec2(4.0, 0.0), galley, color);
        } else {
            painter.galley(place.min, galley, color);
        }
        right -= size.x + 12.0;
    }
    let font = if is_current { bold(14.0) } else { text(14.0) };
    let galley = widgets::one_line(ui, label, font, front, right - rect.left() - 44.0);
    ui.painter().galley(pos2(rect.left() + 44.0, rect.center().y - galley.size().y / 2.0), galley, front);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// The notes and tasks a text is found in.
fn matches(note: &Note, keywords: &str) -> bool {
    note.title.to_lowercase().contains(keywords) || note.body.iter().any(|block| block.text.to_lowercase().contains(keywords))
}
