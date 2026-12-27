//! Drives the view the way a person does, without a window.
//!
//! With `TASK_MANAGER_SHOTS` set to a folder, pictures of the pages are stored there.

use std::path::PathBuf;

use egui::accesskit::{Node, Role};
use egui::{pos2, vec2, Event, PointerButton, Pos2, RawInput};
use task_core::{Block, BlockKind, NoteInput};

use super::doc::Line;
use super::*;
use crate::raster::Raster;

const WIDTH: usize = 1280;
const HEIGHT: usize = 820;
const OPEN: Line = Line::Task { checked: false };

struct Rig {
    size: (usize, usize),
    ctx: Context,
    view: View,
    store: Store,
    folder: PathBuf,
    time: f64,
    modifiers: Modifiers,
    nodes: Vec<Node>,
    copied: Option<String>,
    raster: Raster,
    pixels: Vec<u32>,
    drawn_tiles: usize,
    repaint_after: Duration,
    is_resizing: bool,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

impl Rig {
    fn new(prepare: impl FnOnce(&mut Store)) -> Self {
        let folder = std::env::temp_dir().join(format!("task-ui-{}", uuid::Uuid::new_v4()));
        let mut store = Store::open(&folder).unwrap();
        prepare(&mut store);
        let ctx = Context::default();
        ctx.enable_accesskit();
        let view = View::new(&ctx, &mut store);
        let mut rig = Self {
            size: (WIDTH, HEIGHT),
            ctx,
            view,
            store,
            folder,
            time: 0.0,
            modifiers: Modifiers::NONE,
            nodes: Vec::new(),
            copied: None,
            raster: Raster::default(),
            pixels: vec![0; WIDTH * HEIGHT],
            drawn_tiles: 0,
            repaint_after: Duration::MAX,
            is_resizing: false,
        };
        rig.settle();
        rig
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.02;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.size.0 as f32, self.size.1 as f32) / self.ctx.zoom_factor())),
            time: Some(self.time),
            modifiers: self.modifiers,
            max_texture_side: Some(1024),
            focused: true,
            events,
            ..Default::default()
        };
        let (view, store) = (&mut self.view, &mut self.store);
        let output = self.ctx.run_ui(input, |ui| view.frame(ui, store));
        for command in output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                self.copied = Some(text);
            }
        }
        if let Some(update) = output.platform_output.accesskit_update {
            self.nodes = update.nodes.into_iter().map(|(_, node)| node).collect();
        }
        self.repaint_after = output.viewport_output.values().map(|viewport| viewport.repaint_delay).min().unwrap();
        let shapes = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let size = (self.size.0 as u32, self.size.1 as u32);
        let backdrop = self.view.backdrop(size, output.pixels_per_point, self.is_resizing);
        self.drawn_tiles = self.raster.draw(&mut self.pixels, size, &shapes, &output.textures_delta, output.pixels_per_point, backdrop).len();
    }

    fn resize(&mut self, width: usize, height: usize) {
        self.size = (width, height);
        self.pixels = vec![0; width * height];
        self.raster.invalidate();
        self.settle();
    }

    fn settle(&mut self) {
        (0..3).for_each(|_| self.frame(vec![]));
    }

    fn find(&self, label: &str) -> Rect {
        let found = self.nodes.iter().find(|node| node.label() == Some(label) && node.role() != Role::Label);
        let node = found.unwrap_or_else(|| panic!("no \"{label}\" in {:?}", self.labels()));
        let bounds = node.bounds().unwrap();
        Rect::from_min_max(pos2(bounds.x0 as f32, bounds.y0 as f32), pos2(bounds.x1 as f32, bounds.y1 as f32))
    }

    fn labels(&self) -> Vec<&str> {
        self.nodes.iter().filter_map(|node| node.label()).collect()
    }

    fn has(&self, label: &str) -> bool {
        self.labels().contains(&label)
    }

    fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) {
        let modifiers = self.modifiers;
        self.frame(vec![Event::PointerMoved(pos), Event::PointerButton { pos, button, pressed, modifiers }]);
    }

    fn click_at(&mut self, pos: Pos2) {
        self.time += 1.0; // not a double click
        self.frame(vec![Event::PointerMoved(pos)]);
        self.button(pos, PointerButton::Primary, true);
        self.button(pos, PointerButton::Primary, false);
        self.settle();
    }

    fn click(&mut self, label: &str) {
        self.click_at(self.find(label).center());
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.time += 1.0;
        self.frame(vec![Event::PointerMoved(from)]);
        self.button(from, PointerButton::Primary, true);
        for step in 1..=8 {
            self.frame(vec![Event::PointerMoved(from + (to - from) * (step as f32 / 8.0))]);
        }
        self.button(to, PointerButton::Primary, false);
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        for (index, line) in text.split('\n').enumerate() {
            if index > 0 {
                self.key(Modifiers::NONE, Key::Enter);
            }
            if !line.is_empty() {
                self.frame(vec![Event::Text(line.into())]);
            }
        }
        self.settle();
    }

    fn key(&mut self, modifiers: Modifiers, key: Key) {
        self.modifiers = modifiers;
        let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.frame(vec![event(true)]);
        self.frame(vec![event(false)]);
        self.modifiers = Modifiers::NONE;
        self.settle();
    }

    fn wait(&mut self, seconds: f64) {
        self.time += seconds;
        self.settle();
    }

    fn editor(&self) -> &Editor {
        self.view.editor.as_ref().expect("the editor is open")
    }

    fn text(&self) -> &str {
        &self.editor().doc().text
    }

    fn lines(&self) -> &[Line] {
        &self.editor().doc().lines
    }

    fn shot(&self, name: &str) {
        let Some(folder) = std::env::var_os("TASK_MANAGER_SHOTS") else { return };
        let file = std::fs::File::create(PathBuf::from(folder).join(format!("{name}.png"))).unwrap();
        let mut encoder = png::Encoder::new(file, self.size.0 as u32, self.size.1 as u32);
        encoder.set_color(png::ColorType::Rgb);
        let bytes: Vec<u8> = self.pixels.iter().flat_map(|pixel| pixel.to_be_bytes()[1..].to_vec()).collect();
        encoder.write_header().unwrap().write_image_data(&bytes).unwrap();
    }
}

fn block(kind: BlockKind, text: &str, checked: bool) -> Block {
    Block { kind, text: text.into(), checked }
}

/// Ids are not allowed to have spaces.
fn slug(title: &str) -> String {
    title.chars().filter(char::is_ascii_alphanumeric).collect()
}

fn note(store: &mut Store, id: &str, body: Vec<Block>, change: impl FnOnce(&mut NoteInput)) {
    let mut input = NoteInput { id: slug(id), title: id.into(), body, ..Default::default() };
    change(&mut input);
    store.save_note(input, now() - 3 * 3_600_000).unwrap();
}

/// Four lines: two of text, then two tasks.
fn four_lines(store: &mut Store) {
    use BlockKind::*;
    note(store, "a", vec![block(Text, "one\ntwo", false), block(Checklist, "three", false), block(Checklist, "four", true)], |_| {});
}

fn sample(store: &mut Store) {
    use BlockKind::*;
    let work = store.save_tag(None, "Work", "#3F7CAC").unwrap();
    let home = store.save_tag(None, "Home", "#C65D4B").unwrap();
    let ideas = store.save_tag(None, "Ideas", "#C98A2B").unwrap();
    let trip = store.save_group(None, "Đà Lạt trip", vec![home.clone(), ideas.clone()], now() - 86_400_000).unwrap().id;
    let app = store.save_group(None, "App release", vec![work.clone()], now()).unwrap().id;
    store.save_group(None, "Books to read", vec![], now()).unwrap();
    for (title, group) in [("Khách sạn và vé xe", &trip), ("Packing list", &trip), ("Places to eat", &trip), ("Checklist v2", &app), ("Release notes", &app)] {
        note(store, title, vec![block(Checklist, "Something", false)], |n| n.group_id = Some(group.clone()));
    }
    note(store, "Đi chợ cuối tuần", vec![
        block(Checklist, "Rau muống, cà chua, hành lá", true),
        block(Checklist, "Sữa tươi", false),
        block(Checklist, "Nước mắm loại ngon để kho cá, nhớ xem hạn sử dụng", false),
    ], |n| { n.is_pinned = true; n.tag_ids = vec![home.clone()]; n.reminder = Some(now() + 7_200_000); });
    note(store, "Weekly report", vec![block(Text, "Numbers for the last week are in the shared folder. Ask Minh for the missing ones before Friday.\n\nSend it to the whole team.", false)],
        |n| { n.tag_ids = vec![work.clone()]; n.priority = task_core::Priority::High; n.deadline = Some(now() - 3_600_000); });
    note(store, "Ideas for the garden", vec![block(Text, "Herbs next to the kitchen door.", false), block(Checklist, "Measure the wall", false), block(Checklist, "Buy pots", true)],
        |n| { n.tag_ids = vec![home, ideas]; n.priority = task_core::Priority::Medium; n.deadline = Some(now() + 90_000_000); });
    note(store, "", vec![block(Text, "Một ghi chú không có tiêu đề", false)], |n| n.id = "untitled".into());
    for index in 0..6 {
        note(store, &format!("Note {index}"), vec![block(Text, "Some text", false)], |_| {});
    }
}

/// The place in the text of a line, seen on the screen.
fn at_line(rig: &Rig, line: usize, x: f32) -> Pos2 {
    let mut handles: Vec<_> = rig.nodes.iter().filter(|node| node.label() == Some("Move line")).filter_map(Node::bounds).collect();
    handles.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    let handle = handles[line];
    pos2(handle.x1 as f32 + x, (handle.y0 + handle.y1) as f32 / 2.0)
}

#[test]
fn a_new_note_is_typed_and_saved() {
    let mut rig = Rig::new(|_| {});
    rig.click("New note");
    rig.type_text("Đi chợ\nmilk\nbread");
    assert_eq!(rig.text(), "milk\nbread");
    rig.wait(1.0);
    rig.key(Modifiers::NONE, Key::Escape);
    let notes = rig.store.search(&Default::default()).unwrap();
    assert_eq!((notes[0].title.as_str(), notes[0].body[0].text.as_str()), ("Đi chợ", "milk\nbread"));
    assert!(rig.has("Đi chợ"), "back on the list");
}

#[test]
fn blank_notes_are_not_stored() {
    let mut rig = Rig::new(|_| {});
    rig.click("New note");
    rig.click("Pin to top");
    rig.key(Modifiers::NONE, Key::Escape);
    assert!(rig.store.search(&Default::default()).unwrap().is_empty());
}

#[test]
fn the_mouse_selects_across_text_and_tasks() {
    let mut rig = Rig::new(four_lines);
    rig.click("a");
    assert_eq!(rig.lines(), [Line::Text, Line::Text, OPEN, Line::Task { checked: true }]);
    let (start, end) = (at_line(&rig, 0, 33.0), at_line(&rig, 3, 200.0));
    rig.drag(start, end);
    rig.shot("selection");
    rig.frame(vec![Event::Copy]);
    assert_eq!(rig.copied.take().as_deref(), Some("one\ntwo\nthree\nfour"));

    // The same after converting everything, and after converting it back.
    for expected in [true, false] {
        rig.key(Modifiers::CTRL, Key::L);
        assert!(rig.lines().iter().all(|line| line.is_task() == expected), "{:?}", rig.lines());
        rig.drag(start, end);
        rig.frame(vec![Event::Copy]);
        assert_eq!(rig.copied.take().as_deref(), Some("one\ntwo\nthree\nfour"));
    }
}

#[test]
fn one_click_converts_a_line() {
    let mut rig = Rig::new(four_lines);
    rig.click("a");
    rig.frame(vec![Event::PointerMoved(at_line(&rig, 1, 60.0))]);
    rig.settle();
    rig.shot("editor-hover");
    rig.click("Turn into a task");
    assert_eq!(rig.lines()[..3], [Line::Text, OPEN, OPEN]);
    rig.click("Turn into text");
    assert_eq!(rig.lines()[..3], [Line::Text, Line::Text, OPEN]);
    rig.click("Make a task");
    assert_eq!(rig.lines()[1], OPEN);
    rig.click("two");
    assert_eq!(rig.lines()[1], Line::Task { checked: true });
    rig.wait(1.0);
    let body = rig.store.note("a").unwrap().body;
    assert_eq!(body[1], block(BlockKind::Checklist, "two", true));
}

#[test]
fn lines_are_dragged_to_another_place() {
    let mut rig = Rig::new(four_lines);
    rig.click("a");
    let (from, to) = (at_line(&rig, 3, -8.0), at_line(&rig, 0, -8.0) - vec2(0.0, 10.0));
    rig.drag(from, to);
    assert_eq!(rig.text(), "four\none\ntwo\nthree");
    assert_eq!(rig.lines()[0], Line::Task { checked: true });
    rig.key(Modifiers::ALT, Key::ArrowDown);
    assert_eq!(rig.text(), "one\nfour\ntwo\nthree");
    rig.key(Modifiers::CTRL, Key::Z);
    rig.key(Modifiers::CTRL, Key::Z);
    assert_eq!((rig.text(), rig.lines()[2]), ("one\ntwo\nthree\nfour", OPEN));
    rig.key(Modifiers::CTRL, Key::Y);
    assert_eq!(rig.text(), "four\none\ntwo\nthree");
}

#[test]
fn enter_and_backspace_leave_a_list() {
    let mut rig = Rig::new(|_| {});
    rig.click("New note");
    rig.type_text("List\na");
    rig.key(Modifiers::CTRL, Key::L);
    rig.type_text("\nb\n");
    assert_eq!((rig.text(), rig.lines()), ("a\nb\n", &[OPEN, OPEN, OPEN][..]));
    rig.key(Modifiers::NONE, Key::Enter);
    assert_eq!((rig.text(), rig.lines()), ("a\nb\n", &[OPEN, OPEN, Line::Text][..]));
    rig.key(Modifiers::NONE, Key::ArrowUp);
    rig.key(Modifiers::NONE, Key::Home);
    rig.key(Modifiers::NONE, Key::Backspace);
    assert_eq!((rig.text(), rig.lines()), ("a\nb\n", &[OPEN, Line::Text, Line::Text][..]));
    rig.key(Modifiers::NONE, Key::ArrowUp);
    rig.key(Modifiers::NONE, Key::End);
    rig.key(Modifiers::SHIFT, Key::Enter);
    rig.type_text("more");
    assert_eq!((rig.text(), rig.lines()[1]), ("a\nmore\nb\n", Line::More));
}

#[test]
fn notes_in_groups_are_hidden_but_found() {
    let mut rig = Rig::new(sample);
    assert!(!rig.has("Packing list") && rig.has("Weekly report"));
    rig.key(Modifiers::CTRL, Key::F);
    rig.type_text("packing");
    assert!(rig.has("Packing list") && !rig.has("Weekly report"));
    rig.shot("search");
}

#[test]
fn cards_are_dragged_onto_tags() {
    let mut rig = Rig::new(sample);
    let (from, to) = (rig.find("Weekly report").center_top() + vec2(0.0, 12.0), rig.find("Ideas").center());
    rig.frame(vec![Event::PointerMoved(from)]);
    rig.button(from, PointerButton::Primary, true);
    rig.frame(vec![Event::PointerMoved(from + vec2(-60.0, 0.0))]);
    rig.frame(vec![Event::PointerMoved(to)]);
    rig.settle();
    rig.shot("dragging");
    rig.button(to, PointerButton::Primary, false);
    rig.settle();
    let note = rig.store.note("Weeklyreport").unwrap();
    assert_eq!(note.tag_ids.len(), 2);
    assert!(rig.view.editor.is_none(), "dragging must not open the note");
}

#[test]
fn a_task_is_checked_on_the_card() {
    let mut rig = Rig::new(sample);
    rig.click("Sữa tươi");
    assert!(rig.store.note(&slug("Đi chợ cuối tuần")).unwrap().body[1].checked);
    assert!(rig.view.editor.is_none());
}

#[test]
fn trash_and_undo() {
    let mut rig = Rig::new(four_lines);
    rig.click("More");
    rig.shot("menu");
    rig.click("Move to trash");
    assert!(rig.store.note("a").unwrap().is_deleted);
    rig.click("Undo");
    assert!(!rig.store.note("a").unwrap().is_deleted);
    rig.click("More");
    rig.click("Move to trash");
    rig.click("Trash");
    rig.click("Delete permanently");
    rig.click("Cancel");
    assert_eq!(rig.store.trash().unwrap().len(), 1);
    rig.click("Delete permanently");
    rig.click("Delete");
    assert!(rig.store.trash().unwrap().is_empty());
}

#[test]
fn a_note_moves_into_a_new_group() {
    let mut rig = Rig::new(four_lines);
    rig.click("More");
    rig.click("Group");
    rig.click("New group");
    rig.type_text("Home");
    rig.click("Create");
    let group = &rig.store.groups().unwrap()[0];
    assert_eq!((group.name.as_str(), group.note_count), ("Home", 1));
    rig.click("Groups");
    rig.click("Home");
    assert!(rig.has("a"));
}

#[test]
fn a_tag_is_created_for_the_open_note() {
    let mut rig = Rig::new(four_lines);
    rig.click("a");
    rig.click("Choose tags: Add tags");
    // The one in the menu. The side bar has another.
    let places = rig.nodes.iter().filter(|node| node.label() == Some("New tag")).filter_map(Node::bounds);
    let place = places.max_by(|a, b| a.x0.total_cmp(&b.x0)).unwrap();
    rig.click_at(pos2(place.x0 as f32 + 40.0, place.y0 as f32 + 10.0));
    rig.click("Create");
    assert!(rig.store.tags().unwrap().is_empty(), "a tag needs a name");
    rig.type_text("Work");
    rig.click("Create");
    rig.wait(1.0);
    assert_eq!(rig.store.note("a").unwrap().tag_ids, [rig.store.tags().unwrap()[0].id.clone()]);
}

#[test]
fn dates_are_picked() {
    let mut rig = Rig::new(four_lines);
    rig.click("a");
    rig.click("Reminder: Remind me");
    rig.shot("date");
    rig.click("Set");
    rig.wait(1.0);
    assert_eq!(rig.store.note("a").unwrap().reminder, Some(time::at(1, 9)), "tomorrow morning is suggested");
    let label = format!("Reminder: Remind {}", time::due(time::at(1, 9)));
    rig.click(&label);
    rig.shot("date-set");
    rig.click("Remove");
    rig.wait(1.0);
    assert_eq!(rig.store.note("a").unwrap().reminder, None);
}

#[test]
fn settings_and_notifications() {
    let mut rig = Rig::new(|store| {
        four_lines(store);
        note(store, "late", vec![], |n| n.reminder = Some(5));
        store.claim_due(now()).unwrap();
    });
    rig.click("Notifications");
    rig.shot("notifications");
    rig.click("Reminder: late");
    assert_eq!(rig.editor().id(), "late");
    assert!(rig.store.notifications().unwrap()[0].is_read);
    rig.click("Settings");
    rig.click("Dark");
    rig.shot("settings-dark");
    assert_eq!(rig.store.settings().unwrap()["theme"], "dark");
}

#[test]
fn everything_grows_with_the_font_size() {
    let mut rig = Rig::new(sample);
    let height = |rig: &Rig| rig.find("New note").height() * rig.ctx.zoom_factor();
    let normal = height(&rig);
    rig.click("Settings");
    rig.shot("settings");
    rig.click("22");
    rig.shot("settings-22");
    assert_eq!(rig.store.settings().unwrap()["fontSize"], "22");
    assert!((height(&rig) / normal - 22.0 / 16.0).abs() < 0.03);
    rig.key(Modifiers::CTRL, Key::Equals);
    assert_eq!(rig.store.settings().unwrap()["fontSize"], "22", "there is no larger one");
    rig.key(Modifiers::CTRL, Key::Minus);
    assert_eq!(rig.store.settings().unwrap()["fontSize"], "20");
    rig.key(Modifiers::CTRL, Key::Num0);
    assert_eq!(height(&rig), normal);
}

#[test]
fn everything_fits_into_the_smallest_window() {
    let mut rig = Rig::new(sample);
    let zoom = rig.ctx.zoom_factor();
    rig.resize((660.0 * zoom) as usize, (440.0 * zoom) as usize);
    let inside = |rig: &Rig, labels: &[&str]| {
        for label in labels {
            assert!(rig.find(label).right() <= 660.0, "{label}");
        }
    };
    inside(&rig, &["Filter", "Last edited"]);
    rig.shot("small-notes");
    rig.click("Settings");
    inside(&rig, &["System", "22", "Dark", "Import"]);
    assert!(rig.find("13").left() > 228.0);
    rig.shot("small-settings");
    rig.click("Notes");
    rig.click("Đi chợ cuối tuần");
    inside(&rig, &["Move to trash"]);
    rig.shot("small-editor");
}

#[test]
fn a_long_title_is_wrapped() {
    let mut rig = Rig::new(four_lines);
    rig.click("a");
    let before = at_line(&rig, 0, 0.0).y;
    rig.click_at(rig.find("Back (Esc)").right_center() + vec2(40.0, 0.0));
    rig.type_text(&"many words in the title ".repeat(6));
    let two_rows = at_line(&rig, 0, 0.0).y;
    rig.shot("long-title");
    assert!(two_rows > before + 20.0);
    rig.type_text(&"many words in the title ".repeat(12));
    assert!(at_line(&rig, 0, 0.0).y < before + 80.0, "it does not push the text away");
}

#[test]
fn nothing_is_drawn_while_nothing_happens() {
    let mut rig = Rig::new(sample);
    for page in ["Notes", "Weekly report"] {
        rig.click(page);
        rig.frame(vec![Event::PointerGone]);
        rig.wait(8.0); // tooltips and messages are gone
        rig.settle();
        assert_eq!(rig.drawn_tiles, 0, "{page}");
        assert!(rig.repaint_after > Duration::from_secs(20), "{page}: {:?}", rig.repaint_after);
    }
}

#[test]
fn pictures() {
    let mut rig = Rig::new(sample);
    rig.click("Settings");
    rig.click("Light");
    rig.click("Notes");
    rig.shot("notes");
    rig.click("Groups");
    rig.shot("groups");
    rig.click("New tag");
    rig.shot("dialog-new-tag");
    rig.click("Cancel");
    let work = rig.find("Work").center();
    rig.button(work, PointerButton::Secondary, true);
    rig.button(work, PointerButton::Secondary, false);
    rig.settle();
    rig.shot("dialog-tag");
    rig.click("Cancel");
    rig.click("New group");
    rig.shot("dialog-group");
    rig.click("Cancel");
    rig.click("Home");
    rig.shot("tag");
    rig.click("Đi chợ cuối tuần");
    rig.shot("editor");
    rig.click("Settings");
    rig.click("Dark");
    rig.click("Groups");
    rig.shot("groups-dark");
    rig.click("Notes");
    rig.shot("notes-dark");
}

fn theme_files() -> Vec<PathBuf> {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../themes");
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder).unwrap().map(|file| file.unwrap().path()).collect();
    files.sort();
    files
}

/// Also takes the pictures for the README.
#[test]
fn every_theme_can_be_used() {
    let mut rig = Rig::new(sample);
    let mut looks = std::collections::HashSet::new();
    for file in theme_files() {
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        rig.view.import_themes(vec![file], &mut rig.store);
        rig.settle();
        assert_eq!(rig.store.settings().unwrap()["themeFile"], name);
        assert!(rig.pixels.iter().all(|pixel| pixel >> 24 == 255), "{name}: a solid window has holes");
        let c = theme::of(rig.ctx.theme() == egui::Theme::Dark);
        let contrast = |a: Color32, b: Color32| {
            let light = |color: Color32| {
                let c = egui::Rgba::from(color);
                0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b() + 0.05
            };
            light(a).max(light(b)) / light(a).min(light(b))
        };
        let card = c.paper.blend(c.card);
        for (part, front, back) in [
            ("text", c.text, card),
            ("muted", c.muted, card),
            ("text in the sidebar", c.text, c.paper.blend(c.side)),
            ("current page", c.on_soft, c.soft),
            ("button", c.on_primary, c.primary),
        ] {
            assert!(contrast(front, back) > 3.5, "{name}: {part} is hard to read, {}", contrast(front, back));
        }
        looks.insert(rig.pixels.clone());
        let id = name.to_lowercase().replace(' ', "-");
        rig.wait(8.0); // messages are gone
        rig.click("Notes");
        rig.frame(vec![Event::PointerGone]);
        rig.settle();
        rig.shot(&format!("theme-{id}-notes"));
        rig.click("Groups");
        rig.frame(vec![Event::PointerGone]);
        rig.settle();
        rig.shot(&format!("theme-{id}-groups"));
        rig.settle();
        assert_eq!(rig.drawn_tiles, 0, "{name}");
    }
    assert_eq!(looks.len(), theme_files().len());
}

#[test]
fn themes_are_imported_chosen_and_removed() {
    let mut rig = Rig::new(sample);
    let file = |name: &str| theme_files().into_iter().find(|file| file.file_stem().unwrap() == name).unwrap();
    rig.click("Settings");
    let before = rig.pixels.clone();
    rig.click("Import");
    assert_eq!(rig.view.host.pop(), Some(Host::PickThemes));

    let bad = rig.folder.join("bad.json");
    std::fs::write(&bad, r##"{"colors": {"acent": "#fff"}}"##).unwrap();
    rig.view.import_themes(vec![file("Galaxy"), file("Sakura"), bad], &mut rig.store);
    assert!(rig.view.snack.as_ref().unwrap().text.contains("acent"), "it says what is wrong");
    rig.wait(8.0);
    assert_eq!(rig.view.is_dark(), Some(false), "Sakura is always light");
    assert!(rig.view.host.contains(&Host::ThemeChanged));
    rig.shot("settings-theme");

    rig.click("Sakura");
    rig.shot("settings-theme-menu");
    rig.click("Galaxy");
    assert_eq!(rig.view.is_dark(), Some(true));
    // The same after a restart.
    let view = View::new(&Context::default(), &mut rig.store);
    assert_eq!(view.look.as_ref().unwrap().name, "Galaxy");
    theme::set_look(&rig.ctx, rig.view.look.as_ref());

    rig.click("Remove this theme");
    assert_eq!(rig.view.data.themes, ["Sakura"]);
    assert_eq!(rig.view.is_dark(), None);
    rig.frame(vec![Event::PointerGone]);
    rig.wait(8.0);
    assert!(rig.pixels == before, "nothing of the theme is left");

    // Somebody deleted the file by hand.
    rig.store.set_setting("themeFile", "Gone").unwrap();
    let view = View::new(&Context::default(), &mut rig.store);
    assert!(view.look.is_none() && view.snack.is_some());
}

#[test]
fn a_picture_is_only_stretched_while_the_size_changes() {
    let mut rig = Rig::new(sample);
    let file = theme_files().into_iter().find(|file| file.ends_with("Sakura.json")).unwrap();
    rig.view.import_themes(vec![file], &mut rig.store);
    rig.settle();
    let painted = rig.view.picture.key;
    rig.is_resizing = true;
    for step in 1..5 {
        rig.resize(WIDTH + step * 30, HEIGHT - step * 20);
        assert_eq!(rig.view.picture.key, painted);
    }
    rig.is_resizing = false;
    rig.settle();
    assert_ne!(rig.view.picture.key, painted);
    assert!(rig.view.picture.stretched.is_empty(), "it does not stay in memory");
    rig.resize(WIDTH, HEIGHT);
    assert_eq!(rig.view.picture.key, painted);
}

#[test]
fn a_material_lets_the_desktop_through() {
    let mut rig = Rig::new(sample);
    let file = theme_files().into_iter().find(|file| file.ends_with("Neon Mica.json")).unwrap();
    rig.view.import_themes(vec![file], &mut rig.store);
    assert_eq!(rig.view.material(), Material::Mica);
    rig.view.set_see_through(true);
    rig.settle();
    let alpha = |x: usize, y: usize| rig.pixels[y * WIDTH + x] >> 24;
    assert!((100..255).contains(&alpha(WIDTH - 2, 2)), "{}", alpha(WIDTH - 2, 2));
    let button = rig.find("New note").center() * rig.ctx.zoom_factor();
    assert_eq!(alpha(button.x as usize - 60, button.y as usize), 255);
}

#[test]
fn only_long_notes_scroll() {
    let mut rig = Rig::new(|store| {
        four_lines(store);
        note(store, "long", vec![block(BlockKind::Text, &"line\n".repeat(100), false)], |_| {});
    });
    for (name, scrolls) in [("a", false), ("long", true)] {
        rig.click(name);
        let before = at_line(&rig, 0, 100.0);
        rig.frame(vec![Event::PointerMoved(before)]);
        for _ in 0..20 {
            let delta = vec2(0.0, -40.0);
            let phase = egui::TouchPhase::Move;
            rig.frame(vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, phase, modifiers: Modifiers::NONE }]);
        }
        rig.wait(1.0);
        assert_eq!(at_line(&rig, 0, 100.0) != before, scrolls, "{name}");
        rig.click("Notes");
    }
}

#[test]
fn the_last_line_is_not_at_the_edge() {
    let mut rig = Rig::new(|store| {
        note(store, "long", vec![block(BlockKind::Text, &"line\n".repeat(60), false)], |_| {});
    });
    let bottom = rig.size.1 as f32 / rig.ctx.zoom_factor();
    // Lines outside of the view are not in the list.
    let below = |rig: &Rig| {
        let handles = rig.nodes.iter().filter(|node| node.label() == Some("Move line")).filter_map(Node::bounds);
        bottom - handles.map(|bounds| bounds.y1 as f32).fold(0.0, f32::max)
    };
    rig.click("long");
    rig.click_at(at_line(&rig, 2, 100.0));
    rig.key(Modifiers::CTRL, Key::End);
    rig.type_text("one\ntwo\nlast");
    rig.wait(1.0);
    assert!(rig.text().ends_with("one\ntwo\nlast"));
    rig.shot("last-line");
    assert!((80.0..120.0).contains(&below(&rig)), "while typing: {}", below(&rig));
    for _ in 0..80 {
        let (delta, phase) = (vec2(0.0, -40.0), egui::TouchPhase::Move);
        rig.frame(vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, phase, modifiers: Modifiers::NONE }]);
    }
    rig.wait(1.0);
    assert!((80.0..120.0).contains(&below(&rig)), "scrolled to the end: {}", below(&rig));
}

/// `cargo test --release speed -- --ignored --nocapture`
#[test]
#[ignore = "measures, does not check"]
fn speed() {
    let mut rig = Rig::new(sample);
    for file in theme_files() {
        let look = Look::read(&std::fs::read(&file).unwrap()).unwrap();
        let start = std::time::Instant::now();
        look.paint(true, (1920, 1080), 1.14, Color32::BLACK, Some(Color32::BLACK));
        println!("{}: {:.0} ms for a picture", look.name, start.elapsed().as_secs_f64() * 1000.0);
    }
    let mut measure = |name: &str, event: &dyn Fn(usize) -> Event| {
        let start = std::time::Instant::now();
        (0..200).for_each(|index| rig.frame(vec![event(index)]));
        println!("{name}: {:.2} ms per frame", start.elapsed().as_secs_f64() * 1000.0 / 200.0);
    };
    measure("moving", &|index| Event::PointerMoved(pos2(300.0 + index as f32, 300.0)));
    measure("scrolling", &|index| Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, if index / 25 % 2 == 0 { -20.0 } else { 20.0 }),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
}
