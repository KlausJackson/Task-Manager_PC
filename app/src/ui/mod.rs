//! Everything inside the window.
//!
//! The parts of a page only draw, and put what the user did into a list of [`Action`]s. Those run
//! after drawing, in [`View::run`], which is the only place that changes data.

mod assistant;
mod automation;
mod canvas;
mod cards;
mod chart;
mod details;
mod dialogs;
mod doc;
mod editor;
mod insights;
mod knowledge;
mod markdown;
mod objects;
mod pages;
mod projects;
mod table;
#[cfg(test)]
mod tests;
pub mod theme;
mod time;
mod widgets;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use egui::{
    pos2, vec2, Align2, CentralPanel, Color32, Context, CursorIcon, Frame, Id, Key, Margin, Modifiers, Order, Panel,
    Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, ThemePreference, Ui, WidgetType,
};
use serde_json::{json, Value};
use task_core::{Group, Note, NoteName, Notification, Picture as Sketch, Result, SortField, Store, Tag, Topic};

use crate::look::{Look, Material, Themes};
use crate::raster::Backdrop;
use crate::system;
use canvas::Pictures;
use cards::{Dragged, List};
use details::Details;
use dialogs::{Confirm, Dialog, GroupForm, TagForm};
use editor::Editor;
use knowledge::Mind;
use theme::{bold, colors, icon, symbols, text};
use widgets::{button_sized, describe, icon_button_at, Kind, Mark};

pub use time::{clock, now, offset};

/// The width of the sidebar.
const SIDEBAR: f32 = 228.0;
const SNACK_TIME: f64 = 5.0;
/// How often "5 minutes ago" and "overdue" are brought up to date.
const REFRESH: f64 = 60.0;
/// While somebody writes, what is known about the note is only looked up this often.
const DETAILS_PAUSE: f64 = 5.0;

/// Something the window should show when it opens.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Note(String),
    NewNote,
    Notifications,
    /// Whatever was there last.
    Window,
    Search(String),
}

/// What only the window itself can do, and what must not block it.
#[derive(Debug, PartialEq)]
pub enum Host {
    PickFiles { note: String },
    PickThemes,
    CopyFiles { note: String, paths: Vec<PathBuf> },
    /// A part of the screen that the user chooses becomes a drawing in the note.
    Capture { note: String },
    PastePicture { note: String },
    /// The colors or the size of everything.
    ThemeChanged,
    Work(Work),
}

/// Something slow for another thread. What it finds goes back to the page.
#[derive(Clone)]
pub struct Work(std::sync::Arc<dyn Fn() -> Found + Send + Sync>);

type Then = Box<dyn FnOnce(Option<&mut (dyn Part + 'static)>, &mut Store) -> Result<Option<String>> + Send>;

pub struct Found {
    then: Then,
    is_change: bool,
}

impl Found {
    /// Without a window, only what belongs into the store is kept.
    pub fn keep(self, store: &mut Store) {
        let _ = (self.then)(None, store);
    }
}

impl Work {
    pub fn run(&self) -> Found {
        (self.0)()
    }
}

impl std::fmt::Debug for Work {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Work")
    }
}

impl PartialEq for Work {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Page {
    Notes,
    Groups,
    Editor,
    Knowledge,
    Projects,
    Automation,
    Assistant,
    Insights,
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
    /// Click with Ctrl, or with Shift for all up to there.
    Select(String, bool),
    SelectAll(bool),
    Many(Vec<String>, Many),
    Do(Change),
    Work(Work),
    /// Looks at everything again.
    Refresh,
    /// One after the other.
    Both(Box<Action>, Box<Action>),
    /// Tells something, maybe with a way back.
    Say(String, Option<Box<Action>>),
    ToggleTask { note: String, index: usize, checked: bool },
    Pin(String, bool),
    TrashNote(String),
    Restore(String),
    DeleteNote(String),
    EmptyTrash,
    RestoreMany(Vec<String>),
    ShowDetails(String),
    Connect(String, String, bool),
    OpenTitle(String),
    OpenLink(String),
    AddTopic(String, &'static str),
    AddAlias(String, String),
    ShowTopic(String),
    AddSource(String, String),
    DeleteSource(String),
    AskAbout(String),
    JumpTo(usize),
    Capture,
    PastePicture,
    NoteTags(String, Vec<String>),
    GroupTags(String, Vec<String>),
    DropOnTag(Dragged, Tag),
    MoveToGroup(Vec<String>, Option<Group>),
    Ask(Box<Confirm>),
    EditTag(Option<Tag>, NewFor),
    /// The notes go into the new group.
    EditGroup(Option<Group>, Vec<String>),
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

/// A page that looks after itself.
trait Part {
    fn load(&mut self, store: &Store) -> Result<()>;
    fn show(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>);
    fn as_any(&mut self) -> &mut dyn std::any::Any;
    /// Closes what was opened last. False if there is nothing to close.
    fn back(&mut self) -> bool {
        false
    }
}

impl Page {
    fn part(self) -> Option<Box<dyn Part>> {
        Some(match self {
            Page::Projects => Box::<projects::Projects>::default(),
            Page::Automation => Box::<automation::Automation>::default(),
            Page::Assistant => Box::<assistant::Assistant>::default(),
            Page::Insights => Box::<insights::Insights>::default(),
            _ => return None,
        })
    }
}

fn workspaces(settings: &HashMap<String, String>) -> Vec<String> {
    settings.get("workspaces").and_then(|all| serde_json::from_str(all).ok()).unwrap_or_default()
}

/// Something a page does with the data. It may have something to say afterwards.
#[derive(Clone)]
struct Change(Rc<dyn Fn(&mut Store) -> Result<Option<String>>>);

impl std::fmt::Debug for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Change")
    }
}

impl Action {
    fn change(change: impl Fn(&mut Store) -> Result<()> + 'static) -> Self {
        Action::Do(Change(Rc::new(move |store| change(store).map(|()| None))))
    }

    /// `job` runs on another thread. `then` gets the page, if it is still open, and may say something.
    fn work<P: Part + 'static, T: Send + 'static>(
        job: impl Fn() -> T + Send + Sync + 'static,
        then: impl Fn(Option<&mut P>, T, &mut Store) -> Result<Option<String>> + Send + Sync + 'static,
    ) -> Self {
        let then = std::sync::Arc::new(then);
        Action::Work(Work(std::sync::Arc::new(move || {
            let (found, then) = (job(), then.clone());
            Found { then: Box::new(move |part, store| then(part.and_then(|part| part.as_any().downcast_mut::<P>()), found, store)), is_change: true }
        })))
    }

    /// Only for the page itself. The data does not change.
    fn look<P: Part + 'static, T: Send + 'static>(job: impl Fn() -> T + Send + Sync + 'static, then: impl Fn(&mut P, T) + Send + Sync + 'static) -> Self {
        let then = std::sync::Arc::new(then);
        Action::Work(Work(std::sync::Arc::new(move || {
            let (found, then) = (job(), then.clone());
            Found { then: Box::new(move |part, _| Ok(part.and_then(|part| part.as_any().downcast_mut::<P>()).map(|part| then(part, found)).and(None))), is_change: false }
        })))
    }

    /// Another folder of data, with a window of its own.
    fn pick_workspace() -> Self {
        Action::Work(Work(std::sync::Arc::new(|| {
            let folder = rfd::FileDialog::new().set_title("Folder of the workspace").pick_folder();
            Found {
                then: Box::new(move |_, store| {
                    let Some(folder) = folder else { return Ok(None) };
                    let folder = folder.display().to_string();
                    let mut all = workspaces(&store.settings()?);
                    if !all.contains(&folder) {
                        all.push(folder.clone());
                        store.set_setting("workspaces", &json!(all).to_string())?;
                    }
                    system::open_workspace(std::path::Path::new(&folder))?;
                    Ok(None)
                }),
                is_change: true,
            }
        })))
    }

    fn ask(title: &str, text: &str, button: &'static str, action: Action) -> Self {
        Action::Ask(Box::new(Confirm { title: title.into(), text: text.into(), button, action, other: None }))
    }

    /// The same with something to tell when it is done.
    fn change_and_say(change: impl Fn(&mut Store) -> Result<String> + 'static) -> Self {
        Action::Do(Change(Rc::new(move |store| change(store).map(Some))))
    }
}

/// What can be done with several notes at once.
#[derive(Clone, Debug)]
enum Many {
    Pin(bool),
    Trash,
    Tag(Tag, bool),
}

/// What gets the tag that is about to be created.
#[derive(Clone, Debug, PartialEq)]
enum NewFor {
    Nothing,
    OpenNote,
    Notes(Vec<String>),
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
    /// All notes, and what else the editor needs while it is open.
    names: Vec<NoteName>,
    topics: Vec<Topic>,
    /// Notes that are shown inside the open one.
    embeds: HashMap<String, Note>,
    details: Option<Details>,
    pictures: Pictures,
}

impl Data {
    fn tag(&self, id: &str) -> Option<&Tag> {
        self.tags.iter().find(|tag| tag.id == id)
    }

    fn group(&self, id: &str) -> Option<&Group> {
        self.groups.iter().find(|group| group.id == id)
    }

    fn is_sidebar_hidden(&self) -> bool {
        self.setting("sidebar") == Some("false")
    }

    /// The mouse brings a hidden sidebar back. Else there is a button.
    fn is_sidebar_hovered(&self) -> bool {
        self.setting("sidebarBack") != Some("button")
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
    /// Counts from the first time it is drawn. The last frame before that may be long ago.
    until: Option<f64>,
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
    mind: Option<Mind>,
    part: Option<(Page, Box<dyn Part>)>,
    notifications: Vec<Notification>,
    is_autostart: bool,
    dialog: Option<Dialog>,
    snack: Option<Snack>,
    look: Option<Look>,
    /// The window lets something show through.
    is_see_through: bool,
    picture: Picture,
    refresh_at: f64,
    details_at: f64,
    /// The hidden sidebar is over the page until this time.
    peek: Option<f64>,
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
            mind: None,
            part: None,
            notifications: Vec::new(),
            is_autostart: false,
            dialog: None,
            snack: None,
            look: None,
            is_see_through: false,
            picture: Picture::default(),
            refresh_at: 0.0,
            details_at: 0.0,
            peek: None,
            host: vec![Host::ThemeChanged],
            has_changed: false,
        };
        view.data.pictures = Pictures::new(store.folder());
        view.reload(store);
        view.apply_theme();
        view.wear(store);
        // Whatever cannot be found any more is simply not opened.
        let session = view.data.setting("session").and_then(|session| serde_json::from_str(session).ok());
        if let Some(session) = session {
            let _ = view.restore(&session, store);
        }
        view
    }

    /// What is on the screen, so that the next window shows the same.
    pub fn session(&self) -> String {
        let note = self.editor.as_ref().filter(|editor| editor.is_stored()).map(|editor| {
            let (scroll, caret) = editor.position(&self.ctx);
            json!({ "id": editor.id(), "scroll": scroll, "caret": caret })
        });
        let page = if self.page == Page::Editor { self.return_to } else { self.page };
        json!({ "page": page.name(), "list": self.list.session(), "note": note }).to_string()
    }

    fn restore(&mut self, session: &Value, store: &mut Store) -> Result<()> {
        self.list.restore(&session["list"]);
        let page = PAGES.into_iter().find(|page| Some(page.name()) == session["page"].as_str());
        let scroll = self.list.scroll();
        self.go(page.unwrap_or(Page::Notes), store)?;
        self.list.scroll_to(scroll);
        let note = &session["note"];
        if let Some(id) = note["id"].as_str().filter(|id| store.note(id).is_ok_and(|note| !note.is_deleted)) {
            self.open_note(id, store)?;
            if let Some(editor) = &mut self.editor {
                let place = (note["scroll"].as_f64().unwrap_or(0.0) as f32, note["caret"].as_u64().unwrap_or(0) as usize);
                editor.restore(&self.ctx, place);
            }
        }
        Ok(())
    }

    /// A file that was made for a note is there to be drawn on.
    pub fn add_picture(&mut self, note: &str, result: std::result::Result<Sketch, String>) {
        match (result, self.editor.as_mut().filter(|editor| editor.id() == note)) {
            (Ok(picture), Some(editor)) => editor.insert_picture(&self.ctx, picture),
            (Err(error), _) => self.say(error, None),
            _ => {}
        }
        self.ctx.request_repaint();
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
            Request::Window => Ok(()),
            Request::Search(words) => self.go(Page::Notes, store).and_then(|()| {
                self.list.search(words);
                self.load(store)
            }),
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

    /// The note that somebody writes in.
    pub fn open_id(&self) -> Option<&str> {
        self.editor.as_ref().map(Editor::id)
    }

    /// What another thread found for a page.
    pub fn found(&mut self, found: Found, store: &mut Store) {
        let part = self.part.as_mut().map(|(_, part)| &mut **part);
        match (found.then)(part, store) {
            Ok(Some(text)) => self.say(text, None),
            result => self.report(result.map(drop)),
        }
        if found.is_change {
            self.has_changed = true;
            self.reload(store);
        }
        self.ctx.request_repaint();
    }

    pub fn tell(&mut self, text: String) {
        self.say(text, None);
        self.ctx.request_repaint();
    }

    /// Another program may have changed the open note, or moved it to the trash.
    pub fn follow_note(&mut self, store: &mut Store) {
        let Some(note) = self.editor.as_ref().filter(|editor| editor.is_stored()).and_then(|editor| store.note(editor.id()).ok()) else { return };
        if note.is_deleted {
            self.editor = None;
            let result = self.go(self.return_to, store);
            self.report(result);
        } else if let Some(editor) = &mut self.editor {
            editor.follow(&self.ctx, note);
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
        self.snack = Some(Snack { text: text.into(), undo, until: None });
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
            Page::Knowledge => self.mind.get_or_insert_default().load(store)?,
            Page::Editor => self.load_for_editor(store)?,
            page => {
                if self.part.as_ref().is_none_or(|(of, _)| *of != page) {
                    self.part = page.part().map(|part| (page, part));
                }
                if let Some((_, part)) = &mut self.part {
                    part.load(store)?;
                }
            }
        }
        Ok(())
    }

    fn load_for_editor(&mut self, store: &Store) -> Result<()> {
        self.data.names = store.names()?;
        self.data.topics = store.topics()?;
        self.data.embeds.clear();
        let Some(editor) = &self.editor else { return Ok(()) };
        for id in editor.embeds() {
            if let Some(note) = store.note(id).ok().filter(|note| !note.is_deleted) {
                self.data.embeds.insert(id.into(), note);
            }
        }
        let is_wanted = self.data.setting("details") == Some("true") && editor.is_stored();
        self.data.details = if is_wanted { Some(Details::load(store, editor.id())?) } else { None };
        self.details_at = self.ctx.input(|input| input.time) + DETAILS_PAUSE;
        Ok(())
    }

    /// Leaves the open page. A note that cannot be saved stays open, so nothing gets lost.
    fn go(&mut self, page: Page, store: &mut Store) -> Result<()> {
        if let Some(editor) = &mut self.editor {
            editor.save(store, false)?;
            if let Some((old, new)) = editor.take_renamed() {
                store.rename_references(&old, &new, now())?;
            }
        }
        self.editor = None;
        self.data.pictures.forget();
        (self.data.names, self.data.topics, self.data.details) = Default::default();
        self.data.embeds.clear();
        match page {
            Page::Notes | Page::Groups => self.return_to = page,
            _ if page == Page::Knowledge || page.part().is_some() => self.return_to = page,
            Page::Editor => {}
            _ => self.return_to = Page::Notes,
        }
        self.page = page;
        self.list.reset_view();
        // Nothing of another page needs to stay in memory.
        self.notifications = Vec::new();
        // A page that leads to a note is still the same afterwards.
        if self.return_to != Page::Knowledge {
            self.mind = None;
        }
        self.part.take_if(|(of, _)| *of != self.return_to);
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
        self.load_for_editor(store)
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
        self.list.left = self.page_left(ui);
        let c = colors(ui);
        let margin = if self.page == Page::Editor { Margin { left: 16, right: 8, top: 12, bottom: 0 } } else { Margin { left: 26, right: 12, top: 18, bottom: 0 } };
        CentralPanel::default().frame(Frame::new().fill(c.page).inner_margin(margin)).show_inside(ui, |ui| {
            match self.page {
                Page::Notes => cards::notes_page(ui, &mut self.list, &self.data, &mut actions),
                Page::Groups => cards::groups_page(ui, &mut self.list, &self.data, &mut actions),
                Page::Trash => cards::trash_page(ui, &mut self.trash, &self.data, &mut actions),
                Page::Notifications => pages::notifications(ui, &self.notifications, &mut actions),
                Page::Settings => pages::settings(ui, &self.data, self.is_autostart, &mut actions),
                Page::Knowledge => {
                    if let Some(mind) = &mut self.mind {
                        mind.show(ui, &self.data, &mut actions);
                    }
                }
                Page::Editor => {
                    if let Some(editor) = &mut self.editor {
                        editor.show(ui, &self.data, &mut actions);
                    }
                }
                _ => {
                    if let Some((_, part)) = &mut self.part {
                        part.show(ui, &self.data, &mut actions);
                    }
                }
            }
        });
        self.peek_sidebar(ui, &mut actions);
        self.files_from_outside(ui);
        if let Some(dialog) = &mut self.dialog {
            dialogs::show(ui.ctx(), dialog, &self.data, &mut actions);
        }
        self.draw_snack(ui, &mut actions);
        cards::draw_dragged(ui);

        if let Some(editor) = &mut self.editor {
            let result = editor.autosave(ui.ctx(), store);
            self.has_changed = true;
            let is_saved = matches!(result, Ok(true));
            self.report(result.map(|_| ()));
            if is_saved && time >= self.details_at {
                let result = self.load_for_editor(store);
                self.report(result);
            }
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
        if pressed(Modifiers::CTRL, Key::Backslash) {
            actions.push(Action::Set("sidebar", self.data.is_sidebar_hidden().to_string()));
        }
        if pressed(Modifiers::CTRL, Key::F) {
            if let Some(editor) = &mut self.editor {
                editor.open_find(ui.ctx());
            } else {
                if !matches!(self.page, Page::Notes | Page::Groups) {
                    actions.push(Action::Go(Page::Notes));
                }
                ui.memory_mut(|memory| memory.request_focus(cards::search_id()));
            }
        }
        if matches!(self.page, Page::Notes | Page::Groups) && ui.memory(|memory| memory.focused()).is_none_or(|id| id != cards::search_id()) {
            let selected = self.list.selected.clone();
            if pressed(Modifiers::CTRL, Key::A) {
                actions.push(Action::SelectAll(true));
            }
            if !selected.is_empty() && pressed(Modifiers::NONE, Key::Escape) {
                actions.push(Action::SelectAll(false));
            }
            if !selected.is_empty() && pressed(Modifiers::NONE, Key::Delete) {
                actions.push(Action::Many(selected, Many::Trash));
            }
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
        let is_free = self.editor.as_ref().is_some_and(|editor| !editor.takes_escape());
        if is_free && pressed(Modifiers::NONE, Key::Escape) {
            actions.push(Action::Back);
        }
        let is_writing = ui.memory(|memory| memory.focused()).is_some();
        if let Some((_, part)) = self.part.as_mut().filter(|(of, _)| *of == self.page && !is_writing) {
            if ui.input(|input| input.key_pressed(Key::Escape)) && part.back() {
                ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
            }
        }
    }

    fn sidebar(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors(ui);
        let frame = Frame::new().fill(c.side).inner_margin(Margin { left: 12, right: 12, top: 18, bottom: 14 });
        if self.data.is_sidebar_hidden() {
            if !self.data.is_sidebar_hovered() {
                // Only a button, which brings it back.
                let frame = frame.inner_margin(Margin { left: 6, right: 6, top: 18, bottom: 14 });
                Panel::left("sidebar button").resizable(false).exact_size(48.0).show_separator_line(true).frame(frame).show_inside(ui, |ui| {
                    if widgets::icon_button(ui, icon::MENU, "Show the sidebar (Ctrl+\\)", false).clicked() {
                        actions.push(Action::Set("sidebar", "true".into()));
                    }
                });
            }
            return;
        }
        let panel = Panel::left("sidebar").resizable(false).exact_size(SIDEBAR).show_separator_line(true).frame(frame);
        panel.show_inside(ui, |ui| self.sidebar_content(ui, actions));
    }

    /// Where the page begins that is not covered by the sidebar.
    fn page_left(&self, ui: &Ui) -> f32 {
        let is_there = !self.data.is_sidebar_hidden() || self.peek.is_some();
        if is_there { SIDEBAR } else { ui.available_rect_before_wrap().left() }
    }

    /// A hidden sidebar comes out while the mouse is at the left edge of the window.
    fn peek_sidebar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        const EDGE: f32 = 8.0;
        const LINGER: f64 = 0.35;
        if !self.data.is_sidebar_hidden() || !self.data.is_sidebar_hovered() {
            self.peek = None;
            return;
        }
        let ctx = ui.ctx().clone();
        let (time, pointer, is_down) = ctx.input(|input| (input.time, input.pointer.hover_pos(), input.pointer.primary_down()));
        let window = ctx.content_rect();
        // Marking text up to the edge is not a wish for the sidebar. Carrying a note is.
        let is_free = self.dialog.is_none() && (!is_down || self.list.is_carrying() || egui::DragAndDrop::has_any_payload(&ctx));
        let is_at_edge = pointer.is_some_and(|pos| pos.x < window.left() + EDGE) && is_free;
        let place = Rect::from_min_size(window.min, vec2(SIDEBAR, window.height()));
        let is_inside = pointer.is_some_and(|pos| place.expand(12.0).contains(pos));
        if is_at_edge || (self.peek.is_some() && (is_inside || egui::Popup::is_any_open(&ctx) || is_down)) {
            if self.peek.is_none() {
                ctx.request_repaint();
            }
            self.peek = Some(time + LINGER);
        }
        let Some(end) = self.peek else { return };
        if time >= end {
            self.peek = None;
            ctx.request_repaint();
            return;
        }
        if !is_inside {
            ctx.request_repaint_after(Duration::from_secs_f64(end - time));
        }
        let c = colors(ui);
        egui::Area::new(Id::new("peeking sidebar")).order(egui::Order::Middle).fixed_pos(place.min).constrain(false).show(&ctx, |ui| {
            ui.set_clip_rect(place.expand2(vec2(1.0, 0.0)));
            ui.interact(place, Id::new("under the sidebar"), Sense::click());
            // A theme may have a panel to look through, but not over a page.
            ui.painter().rect_filled(place, 0, c.raised);
            ui.painter().rect_filled(place, 0, c.side);
            ui.painter().vline(place.right(), place.y_range(), Stroke::new(1.0, c.line));
            let inside = Rect::from_min_max(place.min + vec2(12.0, 18.0), place.max - vec2(12.0, 14.0));
            self.sidebar_content(&mut ui.new_child(egui::UiBuilder::new().max_rect(inside)), actions);
        });
    }

    fn sidebar_content(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors(ui);
        {
            ui.spacing_mut().item_spacing.y = 3.0;
            let width = ui.available_width();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if button_sized(ui, Kind::Primary, Some(icon::ADD), "New note", Some(width - 40.0)).clicked() {
                    actions.push(Action::NewNote);
                }
                let is_hidden = self.data.is_sidebar_hidden();
                let (symbol, label) = if is_hidden { (icon::PIN, "Keep the sidebar open (Ctrl+\\)") } else { (icon::LEFT, "Hide the sidebar (Ctrl+\\)") };
                if widgets::icon_button(ui, symbol, label, false).clicked() {
                    actions.push(Action::Set("sidebar", is_hidden.to_string()));
                }
            });
            ui.add_space(12.0);
            let page = self.page;
            let is_notes = page == Page::Notes && self.list.tag.is_none();
            let unread = match self.data.unread {
                0 => String::new(),
                1..=99 => self.data.unread.to_string(),
                _ => "99+".into(),
            };
            // From the bottom up, so that the list of tags gets what is left.
            let mut bottom = ui.new_child(egui::UiBuilder::new().max_rect(ui.available_rect_before_wrap()).layout(egui::Layout::bottom_up(egui::Align::Min)));
            bottom.spacing_mut().item_spacing.y = 3.0;
            if nav(&mut bottom, Mark::Symbol(icon::SETTINGS), "Settings", page == Page::Settings, "", false).clicked() {
                actions.push(Action::Go(Page::Settings));
            }
            self.contents(&mut bottom, actions);
            let rest = ui.available_rect_before_wrap().with_max_y(bottom.min_rect().top() - 6.0);
            let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(rest));
            ui.spacing_mut().item_spacing.y = 3.0;
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (symbol, label, target, is_current, badge) in [
                (icon::NOTE, "Notes", Page::Notes, is_notes, ""),
                (icon::FOLDER, "Groups", Page::Groups, page == Page::Groups, ""),
                (icon::PLAN, "Projects", Page::Projects, page == Page::Projects, ""),
                (icon::GRAPH, "Knowledge", Page::Knowledge, page == Page::Knowledge, ""),
                (icon::PLAY, "Automation", Page::Automation, page == Page::Automation, if crate::speech::recording().is_some() { "Recording" } else { "" }),
                (icon::AI, "Assistant", Page::Assistant, page == Page::Assistant, ""),
                (icon::CHART, "Insights", Page::Insights, page == Page::Insights, ""),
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

            {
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
            }
            });
        }
    }

    /// The headings of the open note, at the bottom of the sidebar.
    fn contents(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(editor) = &self.editor else { return };
        let c = colors(ui);
        let is_open = self.data.setting("contents") != Some("false");
        let width = ui.available_width();
        // The rest of the sidebar keeps enough space.
        let most = (ui.available_height() - 200.0).max(60.0);
        let drag = Id::new("contents height");
        let height = ui.data_mut(|data| data.get_temp::<f32>(drag)).or_else(|| self.data.setting("contentsHeight")?.parse().ok()).unwrap_or(210.0);
        let height = height.clamp(60.0, most.max(60.0));
        ui.add_space(4.0);
        if is_open {
            let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            let mut list = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
            ScrollArea::vertical().id_salt("contents").auto_shrink([false, false]).show(&mut list, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let (headings, current) = editor.headings(ui.ctx());
                if headings.is_empty() {
                    ui.add(egui::Label::new(RichText::new("Begin a line with # to make it a heading. It shows up here.").font(text(13.0)).color(c.muted)).wrap());
                }
                let top = headings.iter().map(|(level, ..)| *level).min().unwrap_or(1);
                for (index, (level, line, title)) in headings.iter().enumerate() {
                    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, 28.0), Sense::click());
                    describe(&response, WidgetType::Button, &format!("Go to {title}"));
                    if current == Some(index) {
                        ui.painter().rect_filled(rect, c.round(6), c.soft);
                    } else if response.hovered() {
                        ui.painter().rect_filled(rect, c.round(6), c.hover);
                    }
                    let left = rect.left() + 10.0 + (level - top).min(4) as f32 * 12.0;
                    let font = if *level == top { bold(13.5) } else { text(13.5) };
                    let galley = widgets::one_line(ui, title, font, c.text, rect.right() - left - 6.0);
                    ui.painter().galley(pos2(left, rect.center().y - galley.size().y / 2.0), galley, c.text);
                    if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        actions.push(Action::JumpTo(*line));
                    }
                }
            });
        }
        let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
        describe(&response, WidgetType::Button, "Contents");
        if response.hovered() {
            ui.painter().rect_filled(rect, c.round(7), c.hover);
        }
        ui.painter().text(rect.left_center() + vec2(12.0, 0.0), Align2::CENTER_CENTER, if is_open { icon::OPENED } else { icon::RIGHT }, symbols(10.0), c.muted);
        ui.painter().text(rect.left_center() + vec2(24.0, 0.0), Align2::LEFT_CENTER, "Contents", bold(13.0), c.muted);
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            actions.push(Action::Set("contents", (!is_open).to_string()));
        }
        let edge = rect.top() - 4.0;
        ui.painter().hline(rect.x_range(), edge, Stroke::new(1.0, c.line));
        if is_open {
            let grip = ui.interact(Rect::from_center_size(pos2(rect.center().x, edge), vec2(width, 9.0)), drag, Sense::drag());
            describe(&grip, WidgetType::Slider, "Height of the contents");
            if grip.dragged() || grip.hovered() {
                ui.painter().hline(rect.x_range(), edge, Stroke::new(2.0, c.primary));
            }
            if grip.dragged() {
                ui.data_mut(|data| data.insert_temp(drag, (height - grip.drag_delta().y).clamp(60.0, most)));
            }
            if grip.drag_stopped() {
                ui.data_mut(|data| data.remove::<f32>(drag));
                actions.push(Action::Set("contentsHeight", height.round().to_string()));
            }
            grip.on_hover_cursor(CursorIcon::ResizeVertical);
        }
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
        let Some(snack) = &mut self.snack else { return };
        let left = *snack.until.get_or_insert(time + SNACK_TIME) - time;
        if left <= 0.0 {
            self.snack = None;
            return;
        }
        ui.ctx().request_repaint_after(Duration::from_secs_f64(left));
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
                return self.load_for_editor(store);
            }
            Action::Back => {
                // The list is where it was left.
                let scroll = self.list.scroll();
                let limit = self.list.limit;
                self.go(self.return_to, store)?;
                self.list.limit = limit;
                self.list.scroll_to(scroll);
                return Ok(());
            }
            Action::Refresh => {}
            Action::Both(first, second) => {
                self.run(*first, store)?;
                return self.run(*second, store);
            }
            Action::Say(text, undo) => {
                self.say(text, undo.map(|undo| *undo));
                return Ok(());
            }
            Action::Work(work) => {
                self.host.push(Host::Work(work));
                return Ok(());
            }
            Action::Do(change) => {
                if let Some(text) = change.0(store)? {
                    self.say(text, None);
                }
            }
            Action::Select(id, to_there) => {
                self.list.select(id, to_there);
                return Ok(());
            }
            Action::SelectAll(all) => {
                self.list.select_all(all);
                return Ok(());
            }
            Action::Many(ids, what) => self.change_many(ids, what, store)?,
            Action::RestoreMany(ids) => store.each(&ids, |store, id| store.restore(id, now()))?,
            Action::ShowDetails(id) => {
                self.data.names = store.names()?;
                self.dialog = Some(Dialog::Details(Details::load(store, &id)?));
                return Ok(());
            }
            Action::Connect(a, b, on) => store.set_link(&a, &b, on)?,
            Action::OpenTitle(title) => match store.note_by_title(&title)? {
                Some(id) => return self.open_note(&id, store),
                None => {
                    self.go(Page::Editor, store)?;
                    self.editor = Some(Editor::create(self.list.group.clone(), None).titled(title));
                    return self.load_for_editor(store);
                }
            },
            Action::OpenLink(target) => {
                if !target.starts_with("http://") && !target.starts_with("https://") && !std::path::Path::new(&target).is_file() {
                    self.say("There is nothing at this address.", None);
                } else {
                    system::open_file(std::path::Path::new(&target))?;
                }
                return Ok(());
            }
            Action::AddTopic(name, kind) => {
                store.save_topic("", &name, kind, &[])?;
                self.say(format!("\"{name}\" is a topic now."), None);
            }
            Action::AddAlias(id, name) => {
                if let Some(mut topic) = store.topics()?.into_iter().find(|topic| topic.id == id) {
                    topic.aliases.push(name.clone());
                    store.save_topic(&topic.id, &topic.name, &topic.kind, &topic.aliases)?;
                    self.say(format!("\"{name}\" now also means {}.", topic.name), None);
                }
            }
            Action::ShowTopic(id) => {
                self.go(Page::Knowledge, store)?;
                self.mind.iter_mut().for_each(|mind| mind.show_topic(id.clone()));
                return Ok(());
            }
            Action::AskAbout(id) => {
                self.go(Page::Assistant, store)?;
                if let Some(page) = self.part.as_mut().and_then(|(_, part)| part.as_any().downcast_mut::<assistant::Assistant>()) {
                    page.about(id);
                }
                return Ok(());
            }
            Action::AddSource(note, target) => {
                let is_link = target.starts_with("http://") || target.starts_with("https://");
                store.add_source(&note, if is_link { "link" } else { "document" }, &target, &target, now())?;
            }
            Action::DeleteSource(id) => store.delete_source(&id)?,
            Action::JumpTo(line) => {
                if let Some(editor) = &mut self.editor {
                    editor.jump_to(line);
                }
                return Ok(());
            }
            Action::Capture | Action::PastePicture => {
                if let Some(editor) = &mut self.editor {
                    // The file belongs to a stored note.
                    editor.save(store, true)?;
                    let note = editor.id().to_owned();
                    self.host.push(if matches!(action, Action::Capture) { Host::Capture { note } } else { Host::PastePicture { note } });
                }
                return Ok(());
            }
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
                    Dragged::Notes { ids, .. } => store.each(&ids, |store, id| store.toggle_tag_note(&tag.id, id, true))?,
                    Dragged::Group { id, .. } => store.toggle_tag_group(&tag.id, &id, true)?,
                }
                self.say(format!("Added tag \"{}\".", tag.name), None);
            }
            Action::MoveToGroup(notes, group) => {
                let target = group.as_ref().map(|group| group.id.as_str());
                store.each(&notes, |store, note| store.set_note_group(note, target, now()))?;
                self.list.select_all(false);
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
            Action::EditGroup(group, notes) => {
                self.dialog = Some(Dialog::Group(GroupForm::new(group, notes, self.list.tag.clone())));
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
            NewFor::Notes(notes) => store.each(&notes, |store, note| store.toggle_tag_note(&id, note, true)),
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
        let notes = std::mem::take(&mut form.notes);
        self.dialog = None;
        if notes.is_empty() { Ok(()) } else { self.run(Action::MoveToGroup(notes, Some(group)), store) }
    }

    fn change_many(&mut self, ids: Vec<String>, what: Many, store: &mut Store) -> Result<()> {
        match what {
            Many::Pin(on) => store.each(&ids, |store, id| store.set_pinned(id, on, now()))?,
            Many::Tag(tag, on) => store.each(&ids, |store, id| store.toggle_tag_note(&tag.id, id, on))?,
            Many::Trash => {
                store.each(&ids, |store, id| store.move_to_trash(id, now()))?;
                self.list.select_all(false);
                self.say(format!("Moved {} to the trash.", widgets::count(ids.len(), "note")), Some(Action::RestoreMany(ids)));
            }
        }
        Ok(())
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

impl Page {
    fn name(self) -> &'static str {
        match self {
            Page::Notes => "notes",
            Page::Groups => "groups",
            Page::Editor => "editor",
            Page::Knowledge => "knowledge",
            Page::Projects => "projects",
            Page::Automation => "automation",
            Page::Assistant => "assistant",
            Page::Insights => "insights",
            Page::Notifications => "notifications",
            Page::Trash => "trash",
            Page::Settings => "settings",
        }
    }
}

/// Every page that can be opened on its own.
const PAGES: [Page; 10] = [Page::Assistant, Page::Insights, Page::Automation, Page::Notes, Page::Groups, Page::Projects, Page::Knowledge, Page::Notifications, Page::Trash, Page::Settings];
