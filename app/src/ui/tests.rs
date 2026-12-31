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
const OPEN: Line = Line::Task { checked: false, cells: 0 };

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

    /// Also finds plain text.
    fn shows(&self, text: &str) -> bool {
        self.nodes.iter().any(|node| node.label() == Some(text) || node.value() == Some(text))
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
    Block { kind, text: text.into(), checked, ..Default::default() }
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
    assert_eq!(rig.lines(), [Line::Text, Line::Text, OPEN, Line::Task { checked: true, cells: 0 }]);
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
    assert_eq!(rig.lines()[1], Line::Task { checked: true, cells: 0 });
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
    assert_eq!(rig.lines()[0], Line::Task { checked: true, cells: 0 });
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
    inside(&rig, &["More"]);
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
    rig.key(Modifiers::CTRL | Modifiers::COMMAND, Key::End);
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

// ------------------------------------------------------------- the editor

impl Rig {
    fn wheel(&mut self, pos: Pos2, y: f32) {
        let modifiers = self.modifiers;
        self.frame(vec![
            Event::PointerMoved(pos),
            Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, y), phase: egui::TouchPhase::Move, modifiers },
        ]);
        (0..12).for_each(|_| self.frame(vec![]));
    }

    fn double_click_at(&mut self, pos: Pos2) {
        self.time += 1.0;
        self.frame(vec![Event::PointerMoved(pos)]);
        for _ in 0..2 {
            self.button(pos, PointerButton::Primary, true);
            self.button(pos, PointerButton::Primary, false);
        }
        self.settle();
    }

    /// Closes the window and opens another one.
    fn reopen(&mut self) {
        self.view.save(&mut self.store);
        let session = self.view.session();
        self.store.set_setting("session", &session).unwrap();
        self.ctx = Context::default();
        self.ctx.enable_accesskit();
        self.view = View::new(&self.ctx, &mut self.store);
        self.raster = Raster::default();
        self.settle();
    }
}

fn long_note(store: &mut Store) {
    let text: Vec<String> = (0..200).map(|line| if line % 40 == 0 { format!("# Part {}", line / 40) } else { format!("Line number {line}") }).collect();
    note(store, "long", vec![block(BlockKind::Text, &text.join("\n"), false)], |_| {});
}

#[test]
fn the_wheel_and_the_edge_scroll_while_selecting() {
    let mut rig = Rig::new(long_note);
    rig.click("long");
    let start = at_line(&rig, 2, 60.0);
    let scroll = |rig: &Rig| rig.editor().position(&rig.ctx).0;
    rig.frame(vec![Event::PointerMoved(start)]);
    rig.button(start, PointerButton::Primary, true);
    rig.frame(vec![Event::PointerMoved(start + vec2(40.0, 80.0))]);
    assert_eq!(scroll(&rig), 0.0);
    rig.wheel(start + vec2(40.0, 80.0), -300.0);
    let after_wheel = scroll(&rig);
    assert!(after_wheel > 100.0, "the wheel works, {after_wheel}");
    // Below the window it goes on by itself.
    rig.frame(vec![Event::PointerMoved(pos2(start.x, HEIGHT as f32 + 40.0))]);
    (0..20).for_each(|_| rig.frame(vec![]));
    assert!(scroll(&rig) > after_wheel + 200.0, "{}", scroll(&rig));
    rig.button(pos2(start.x, 400.0), PointerButton::Primary, false);
    rig.frame(vec![Event::Copy]);
    let copied = rig.copied.take().unwrap();
    assert!(copied.lines().count() > 25, "{}", copied.lines().count());
}

#[test]
fn words_are_found_in_a_long_note() {
    let mut rig = Rig::new(long_note);
    rig.click("long");
    rig.key(Modifiers::CTRL, Key::F);
    rig.type_text("number 15");
    assert!(rig.has("Next (Enter)"));
    rig.shot("find");
    // 15, then 150 to 159.
    rig.key(Modifiers::NONE, Key::Enter);
    let scroll = rig.editor().position(&rig.ctx).0;
    assert!(scroll > 3000.0, "{scroll}");
    rig.key(Modifiers::NONE, Key::Escape);
    assert!(!rig.has("Next (Enter)"), "Escape closes the search and not the note");
    let caret = rig.editor().position(&rig.ctx).1;
    assert_eq!(rig.editor().doc().line_at(caret), 150);
    rig.key(Modifiers::NONE, Key::Escape);
    assert!(rig.view.editor.is_none());
}

#[test]
fn everything_is_the_same_after_opening_the_window_again() {
    let mut rig = Rig::new(long_note);
    rig.click("long");
    rig.click("Go to Part 3");
    let before = rig.editor().position(&rig.ctx);
    assert!(before.0 > 1000.0);
    rig.reopen();
    assert_eq!(rig.editor().id(), "long");
    assert_eq!(rig.editor().position(&rig.ctx), before);

    rig.key(Modifiers::NONE, Key::Escape);
    rig.key(Modifiers::CTRL, Key::F);
    rig.type_text("nothing like this");
    rig.reopen();
    assert!(rig.view.editor.is_none() && rig.has("Nothing found") || rig.nodes.iter().any(|node| node.value() == Some("nothing like this")));
}

#[test]
fn markdown_is_shown_as_it_is_meant() {
    let text = "# Big title\nSome **bold**, *slanted* and `code`\n- first\n- second\n> A quote\n\n```\nlet x = 1;\n```\n---\nSee [[Other note]] or https://example.com\n## Smaller\n==marked== and ~~gone~~";
    let mut rig = Rig::new(|store| {
        note(store, "md", vec![block(BlockKind::Text, text, false)], |_| {});
        note(store, "Other note", vec![block(BlockKind::Text, "x", false)], |_| {});
    });
    rig.click("md");
    let height = |rig: &Rig| at_line(rig, 1, 0.0).y - at_line(rig, 0, 0.0).y;
    let plain = height(&rig);
    rig.click("Show Markdown as it is meant (you can still edit)");
    assert!(height(&rig) > plain + 4.0, "a heading is larger");
    rig.shot("markdown");
    rig.click_at(at_line(&rig, 1, 80.0));
    rig.shot("markdown-active");
    // It is still text.
    rig.key(Modifiers::NONE, Key::End);
    rig.type_text("!");
    assert!(rig.text().contains("`code`!"));
    // Links lead to the note.
    let link = at_line(&rig, 10, 90.0);
    rig.modifiers = Modifiers::COMMAND;
    rig.click_at(link);
    rig.modifiers = Modifiers::NONE;
    rig.settle();
    assert_eq!(rig.editor().id(), "Othernote");
}

#[test]
fn names_of_notes_are_suggested() {
    let mut rig = Rig::new(|store| {
        four_lines(store);
        note(store, "Garden plan", vec![], |_| {});
    });
    rig.click("a");
    rig.click_at(at_line(&rig, 0, 300.0));
    rig.type_text(" see [[gar");
    rig.shot("suggestions");
    assert!(rig.has("Garden plan"));
    rig.key(Modifiers::NONE, Key::Enter);
    assert!(rig.text().starts_with("one see [[Garden plan]]\ntwo"), "{}", rig.text());
    rig.wait(1.0);
    // The other note is renamed, and the link follows.
    rig.key(Modifiers::NONE, Key::Escape);
    rig.click("Garden plan");
    rig.frame(vec![Event::PointerMoved(pos2(500.0, 32.0))]);
    rig.click_at(pos2(500.0, 32.0));
    rig.key(Modifiers::NONE, Key::End);
    rig.type_text(" 2");
    rig.key(Modifiers::NONE, Key::Escape);
    assert!(rig.store.note("a").unwrap().body[0].text.contains("[[Garden plan 2]]"));
}

#[test]
fn drawings_live_between_the_lines() {
    let mut rig = Rig::new(four_lines);
    rig.click("a");
    rig.click_at(at_line(&rig, 0, 60.0));
    rig.click("Insert");
    rig.click("Drawing");
    assert!(rig.editor().canvas().is_some());
    rig.drag(pos2(500.0, 300.0), pos2(700.0, 420.0));
    rig.click("Ellipse (O)");
    rig.drag(pos2(720.0, 300.0), pos2(900.0, 420.0));
    rig.shot("canvas");
    rig.key(Modifiers::NONE, Key::Escape);
    assert!(rig.editor().canvas().is_none(), "Escape leads back to the note");
    assert!(matches!(rig.lines()[1], Line::Object(0)), "{:?}", rig.lines());
    rig.shot("drawing-closed");

    // One click opens the preview, another one closes it. The empty part does nothing.
    let place = rig.find("Drawing");
    rig.click_at(place.center());
    rig.wait(0.4);
    rig.wait(0.4);
    let open = rig.find("Drawing");
    assert!(open.height() > place.height() + 60.0, "{open:?}");
    rig.shot("drawing-open");
    rig.click_at(pos2(open.right() + 60.0, open.center().y));
    rig.wait(0.5);
    assert_eq!(rig.find("Drawing").height(), open.height());

    // Two clicks edit it, and do not close the preview.
    rig.double_click_at(open.center());
    assert!(rig.editor().canvas().is_some());
    rig.key(Modifiers::NONE, Key::Escape);
    rig.wait(0.5);
    assert_eq!(rig.find("Drawing").height(), open.height());

    rig.wait(1.0);
    let body = rig.store.note("a").unwrap().body;
    assert_eq!((body[1].kind, body[1].checked), (BlockKind::Drawing, true));
    let art: task_core::Drawing = serde_json::from_str(&body[1].text).unwrap();
    assert_eq!(art.shapes.len(), 2);
    // It moves like any other line, and can be deleted and brought back.
    rig.drag(at_line(&rig, 1, -8.0), at_line(&rig, 4, -8.0) + vec2(0.0, 12.0));
    assert_eq!(rig.lines()[4], Line::Object(0));
    rig.key(Modifiers::CTRL, Key::Z);
    assert_eq!(rig.lines()[1], Line::Object(0));
}

#[test]
fn mind_maps_grow_with_the_keyboard() {
    let mut rig = Rig::new(four_lines);
    rig.click("a");
    rig.click("Insert");
    rig.click("Mind map");
    rig.key(Modifiers::NONE, Key::Tab);
    rig.type_text("Food");
    rig.key(Modifiers::NONE, Key::Tab);
    rig.type_text("Bread");
    rig.key(Modifiers::NONE, Key::Enter);
    rig.shot("mindmap");
    rig.key(Modifiers::NONE, Key::Escape);
    rig.shot("mindmap-closed");
    rig.wait(1.0);
    let body = rig.store.note("a").unwrap().body;
    let map = body.iter().find(|block| block.kind == BlockKind::Mindmap).unwrap();
    let map: task_core::MindMap = serde_json::from_str(&map.text).unwrap();
    let of = |text: &str| map.nodes.iter().find(|node| node.text == text).unwrap();
    assert_eq!(of("Bread").parent, Some(of("Food").id));
    assert_eq!(map.nodes.len(), 3);
}

#[test]
fn several_notes_are_changed_at_once() {
    let mut rig = Rig::new(sample);
    rig.modifiers = Modifiers::COMMAND;
    for title in ["Note 1", "Note 2"] {
        rig.click(title);
    }
    rig.modifiers = Modifiers::NONE;
    rig.settle();
    assert!(rig.view.editor.is_none());
    rig.click("Note 3"); // now a click alone is enough
    assert_eq!(rig.view.list.selected.len(), 3);
    rig.shot("selected");
    rig.click("Tags");
    rig.shot("selected-tags");
    let work = rig.nodes.iter().filter(|node| node.label() == Some("Work")).filter_map(|node| node.bounds()).map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)).max_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
    rig.click_at(work); // not the one in the sidebar
    rig.key(Modifiers::NONE, Key::Escape);
    let work = rig.store.tags().unwrap().into_iter().find(|tag| tag.name == "Work").unwrap().id;
    for id in ["Note1", "Note2", "Note3"] {
        assert_eq!(rig.store.note(id).unwrap().tag_ids, [work.clone()]);
    }
    rig.key(Modifiers::NONE, Key::Delete);
    assert_eq!(rig.store.trash().unwrap().len(), 3);
    rig.click("Undo");
    assert!(rig.store.trash().unwrap().is_empty());
    rig.key(Modifiers::CTRL, Key::A);
    assert_eq!(rig.view.list.selected.len(), rig.store.search(&task_core::Query { ungrouped_only: true, ..Default::default() }).unwrap().len());
    rig.key(Modifiers::NONE, Key::Escape);
    assert!(rig.view.list.selected.is_empty());
}

#[test]
fn details_tell_when_a_note_was_created() {
    let mut rig = Rig::new(|store| {
        four_lines(store);
        note(store, "b", vec![block(BlockKind::Text, "about [[a]]", false)], |_| {});
    });
    rig.click("a");
    rig.click("Details");
    rig.settle();
    rig.shot("details");
    assert!(rig.shows("Created") && rig.shows("Linked from") && rig.has("b"));
    rig.click("Details");
    assert!(!rig.shows("Created"));
}

// ---------------------------------------------------------- the other pages

#[test]
fn knowledge_is_mapped() {
    let mut rig = Rig::new(|store| {
        sample(store);
        note(store, "Trip", vec![block(BlockKind::Text, "Took notes in [[Note 1]] and [[Note 2]] about Đà Lạt with Minh Anh. Also [[Missing one]].", false)], |_| {});
        note(store, "Trip two", vec![block(BlockKind::Text, "See [[Trip]]. Đà Lạt again, with Minh Anh.", false)], |_| {});
        store.save_topic("", "Đà Lạt", "location", &[]).unwrap();
    });
    rig.click("Knowledge");
    assert_eq!(rig.view.mind.as_ref().unwrap().dots(), rig.store.search(&Default::default()).unwrap().len() + 1);
    rig.shot("knowledge");
    rig.click("Topics");
    rig.shot("knowledge-topics");
    rig.click("Clusters");
    rig.shot("knowledge-clusters");
    rig.click("Review");
    rig.shot("knowledge-review");
    rig.click("Trip");
    assert_eq!(rig.editor().id(), "Trip");
    rig.key(Modifiers::NONE, Key::Escape);
    assert_eq!(rig.view.page, Page::Knowledge, "back to where the note was opened");
}

#[test]
fn projects_are_planned() {
    let mut rig = Rig::new(|store| {
        sample(store);
        let today = chart::this_day();
        let id = store.save_project(&task_core::Project { name: "New website".into(), start: today, hours: 5.0, deadline: Some(today + 9), note_ids: vec!["Checklistv2".into()], ..Default::default() }, now()).unwrap();
        let mut last: Vec<String> = Vec::new();
        for (title, hours, waits) in [("Collect the texts", 6.0, false), ("Draw the pages", 14.0, true), ("Take photos", 4.0, false), ("Build the pages", 20.0, true), ("Go online", 2.0, true)] {
            let needs = if waits { last.clone() } else { vec![] };
            let new = store.save_task(&task_core::Task { project_id: id.clone(), title: title.into(), hours, needs, ..Default::default() }, now()).unwrap();
            if waits { last = vec![new] } else { last.push(new) }
        }
        store.save_milestone(&task_core::Milestone { id: String::new(), project_id: id, name: "Design ready".into(), due: today + 5, done_at: None }).unwrap();
        store.save_project(&task_core::Project { name: "Garden".into(), start: today, hours: 3.0, ..Default::default() }, now()).unwrap();
    });
    rig.click("Projects");
    rig.shot("projects");
    rig.click("Compare");
    rig.shot("projects-compare");
    rig.click("Workload");
    rig.shot("projects-workload");
    rig.click("All");
    rig.click("New website");
    rig.shot("project");
    rig.click("Build the pages");
    rig.shot("project-task");
    rig.key(Modifiers::NONE, Key::Escape);
    rig.click("Done: Collect the texts");
    assert_eq!(rig.store.tasks(None).unwrap().iter().filter(|task| task.is_done()).count(), 1);
    rig.click("Timeline");
    rig.click("Keep this plan");
    rig.shot("project-timeline");
    rig.click("What waits for what");
    rig.shot("project-graph");
    rig.click("What if");
    rig.click("Weekends too");
    rig.click("Keep to compare");
    rig.shot("project-what-if");
    let id = rig.store.projects().unwrap()[1].id.clone();
    assert_eq!(rig.store.plans(&id).unwrap().len(), 2);
    rig.key(Modifiers::NONE, Key::Escape);
    assert!(rig.has("New project"));
}

impl Rig {
    /// Does what waits for another thread.
    fn work(&mut self) {
        for host in std::mem::take(&mut self.view.host) {
            if let Host::Work(work) = host {
                self.view.found(work.run(), &mut self.store);
            }
        }
        self.settle();
    }
}

#[test]
fn a_workflow_is_put_together() {
    let mut rig = Rig::new(|store| {
        sample(store);
        store.set_setting("apiToken", "t").unwrap();
        store.set_setting("api", "true").unwrap();
    });
    rig.click("Automation");
    rig.click("New workflow");
    let name = rig.nodes.iter().find(|node| node.role() == Role::TextInput).and_then(|node| node.bounds()).unwrap();
    rig.click_at(pos2(name.x0 as f32 + 20.0, name.y0 as f32 + 10.0));
    rig.type_text("Greet");
    rig.click("Add a condition");
    rig.click("Add a step");
    rig.click("Run a script");
    rig.shot("workflow-form");
    rig.resize(1280, 1500); // all of the form is visible
    rig.click("Save workflow");
    rig.resize(WIDTH, HEIGHT);
    let flow = rig.store.flows().unwrap().remove(0);
    assert_eq!((flow.name.as_str(), flow.conditions.len(), flow.steps.len()), ("Greet", 1, 1));
    rig.shot("workflows");
    rig.click("Greet is on");
    assert!(!rig.store.flows().unwrap()[0].is_on);
    rig.click("Inbox");
    rig.shot("inbox");
    rig.click("Other programs");
    rig.shot("connections");
    rig.click("Copy the token");
    assert_eq!(rig.copied.as_deref(), Some("t"));
}

#[test]
fn insights_are_shown() {
    let mut rig = Rig::new(|store| {
        sample(store);
        for day in 0..200_i64 {
            for _ in 0..(day * 7 % 5) {
                store.count(["created", "edited", "done"][(day % 3) as usize], now() - day * 86_400_000 - day % 9 * 3_600_000).unwrap();
            }
        }
    });
    rig.click("Insights");
    rig.shot("insights");
    rig.click("My board");
    rig.click("Add to the board");
    rig.click("Notes per tag");
    rig.work();
    rig.click("Add to the board");
    rig.click("Deadlines that passed");
    rig.work();
    rig.shot("board");
    assert_eq!(rig.store.widgets().unwrap().len(), 2);
    rig.click("Data");
    rig.click("Longest untouched notes");
    rig.click("Run");
    rig.work();
    rig.shot("data");
    assert!(rig.has("Copy as CSV"));
    rig.click("Files");
    rig.shot("files");
}

#[test]
fn a_question_gets_an_answer() {
    use std::io::{Read, Write};
    // A server that says what every AI server would.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let asked = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let seen = asked.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            stream.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
            let mut all = Vec::new();
            let _ = stream.read_to_end(&mut all);
            let request = String::from_utf8_lossy(&all).into_owned();
            let body = if request.contains("/models") {
                r#"{"data": [{"id": "small"}]}"#.to_owned()
            } else {
                *seen.lock().unwrap() = request;
                r#"{"choices": [{"message": {"content": "<think>hm</think>Ask Minh before Friday [1]."}}]}"#.to_owned()
            };
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    let mut rig = Rig::new(|store| {
        sample(store);
        store.set_setting("aiUrl", &url).unwrap();
    });
    rig.click("Assistant");
    rig.shot("assistant");
    let ask = |rig: &mut Rig| {
        let area = rig.nodes.iter().find(|node| node.role() == Role::MultilineTextInput).and_then(|node| node.bounds()).unwrap();
        rig.click_at(pos2(area.x0 as f32 + 20.0, area.y0 as f32 + 12.0));
        rig.type_text("Who has the missing numbers of the weekly report?");
        rig.key(Modifiers::NONE, Key::Enter);
        (0..3).for_each(|_| rig.work());
    };
    ask(&mut rig);
    assert!(asked.lock().unwrap().contains("Ask Minh for the missing ones"));
    assert!(rig.shows("Ask Minh before Friday [1]."));
    rig.shot("assistant-answer");
    rig.click("Save as a note");
    assert!(rig.store.names().unwrap().iter().any(|note| note.title.starts_with("Who has the missing")));
    rig.click("AI model");
    rig.shot("assistant-setup");
}

impl Rig {
    fn right_click_at(&mut self, pos: Pos2) {
        self.frame(vec![Event::PointerMoved(pos)]);
        self.button(pos, PointerButton::Secondary, true);
        self.button(pos, PointerButton::Secondary, false);
        self.settle();
    }

    fn paste(&mut self, text: &str) {
        self.frame(vec![Event::Paste(text.into())]);
        self.settle();
    }

    fn map(&self) -> task_core::MindMap {
        self.editor().canvas().and_then(|canvas| canvas.mindmap()).unwrap().clone()
    }

    fn id(&self, text: &str) -> u32 {
        self.map().nodes.iter().find(|node| node.text == text).unwrap_or_else(|| panic!("no node {text}")).id
    }
}

/// A map with three nodes that are not connected.
fn loose(store: &mut Store) {
    let mut map = task_core::MindMap::default();
    for (text, at) in [("One", [-250.0, -100.0]), ("Two", [250.0, -100.0]), ("Three", [0.0, 150.0])] {
        map.add_at(None, text, at);
    }
    let map = serde_json::to_string(&map).unwrap();
    note(store, "a", vec![block(BlockKind::Text, "First line", false), block(BlockKind::Mindmap, &map, false), block(BlockKind::Checklist, "Something", false)], |_| {});
    note(store, "b", vec![block(BlockKind::Text, "Other", false)], |_| {});
}

fn open_map(rig: &mut Rig) {
    rig.click("a");
    let place = rig.find("Mind map");
    rig.double_click_at(place.center());
    assert!(rig.editor().canvas().is_some());
}

#[test]
fn a_message_after_a_long_wait_is_seen() {
    let mut rig = Rig::new(loose);
    rig.view.tell("Finished".into());
    rig.time += 60.0;
    rig.frame(vec![]);
    rig.frame(vec![]);
    assert!(rig.shows("Finished"));
    rig.time += 60.0;
    rig.frame(vec![]);
    rig.frame(vec![]);
    assert!(!rig.shows("Finished"));
}

#[test]
fn nothing_flickers_while_typing() {
    let mut rig = Rig::new(loose);
    rig.click("a");
    rig.click_at(at_line(&rig, 0, 40.0));
    rig.settle();
    // The left side, where handles and boxes are, and the mind map have to look the same in every frame.
    let place = rig.find("Mind map");
    let scale = rig.ctx.pixels_per_point();
    let look = |rig: &Rig| -> Vec<u32> {
        let (left, top) = ((at_line(rig, 0, 0.0).x * scale) as usize - 50, (place.top() * scale) as usize);
        // The caret of the line above reaches a little into it.
        (top + 4..(place.bottom() * scale) as usize + 50).flat_map(|y| (left..left + 300).map(move |x| (x, y))).map(|(x, y)| rig.pixels[y * WIDTH + x]).collect()
    };
    let before = look(&rig);
    for letter in ["a", "b", " "] {
        rig.frame(vec![Event::Text(letter.into())]);
        let now = look(&rig);
        let other: Vec<_> = now.iter().zip(&before).enumerate().filter(|(_, (a, b))| a != b).map(|(index, _)| (index % 300, index / 300)).collect();
        assert!(other.is_empty(), "something else is drawn in the frame of a letter: {} from {:?} to {:?}", other.len(), other.first(), other.last());
        rig.frame(vec![]);
        assert!(look(&rig) == before);
    }
    rig.frame(vec![Event::Key { key: Key::Backspace, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
    assert!(look(&rig) == before);
    // Also when lines move.
    rig.frame(vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
    assert!(rig.has("Mind map"));
}

#[test]
fn nodes_are_connected_with_the_mouse() {
    let mut rig = Rig::new(loose);
    open_map(&mut rig);
    let (one, two, three) = (rig.find("One"), rig.find("Two"), rig.find("Three"));
    // The arrow on the right of a node is pulled onto another one.
    rig.frame(vec![Event::PointerMoved(one.center())]);
    rig.settle();
    rig.shot("mindmap-hover");
    let arrow = |rect: Rect| pos2(rect.right() + 13.0, rect.center().y);
    rig.drag(arrow(one), two.center());
    assert_eq!(rig.map().nodes.iter().find(|node| node.text == "Two").unwrap().parent, Some(rig.id("One")));
    // One that is a branch already gets an arrow.
    rig.frame(vec![Event::PointerMoved(three.center())]);
    rig.drag(arrow(three), two.center());
    assert_eq!(rig.map().links, [(rig.id("Three"), rig.id("Two"))]);
    rig.shot("mindmap-connected");
    // A click on an arrow adds a node, which can be named at once.
    rig.frame(vec![Event::PointerMoved(three.center())]);
    rig.settle();
    rig.click_at(pos2(three.left() - 13.0, three.center().y));
    rig.type_text("Left");
    rig.key(Modifiers::NONE, Key::Enter);
    assert_eq!(rig.map().nodes.iter().find(|node| node.text == "Left").unwrap().parent, Some(rig.id("Three")));
    // With the menu: connect, then click the other one.
    rig.right_click_at(one.center());
    rig.shot("mindmap-menu");
    rig.click("Connect with…");
    rig.click_at(three.center());
    assert_eq!(rig.map().nodes.iter().find(|node| node.text == "Three").unwrap().parent, Some(rig.id("One")));
    // A line is deleted with its own menu.
    let middle = pos2((one.right() + two.left()) / 2.0, one.center().y);
    rig.right_click_at(middle);
    rig.click("Delete the connection");
    assert_eq!(rig.map().nodes.iter().find(|node| node.text == "Two").unwrap().parent, None);
    rig.key(Modifiers::CTRL, Key::Z);
    assert!(rig.map().nodes.iter().find(|node| node.text == "Two").unwrap().parent.is_some());
}

#[test]
fn several_nodes_are_selected_with_a_frame() {
    let mut rig = Rig::new(loose);
    open_map(&mut rig);
    let (one, two) = (rig.find("One"), rig.find("Two"));
    rig.drag(one.left_top() - vec2(30.0, 30.0), two.right_bottom() + vec2(30.0, 30.0));
    rig.shot("mindmap-selected");
    let before = rig.map();
    rig.drag(one.center(), one.center() + vec2(0.0, -47.0));
    let after = rig.map();
    let moved: Vec<bool> = before.nodes.iter().zip(&after.nodes).map(|(a, b)| a.at != b.at).collect();
    assert_eq!(moved, [true, true, false], "both that were in the frame moved");
    rig.key(Modifiers::NONE, Key::Delete);
    assert_eq!(rig.map().nodes.len(), 1);
    rig.key(Modifiers::CTRL, Key::Z);
    rig.key(Modifiers::CTRL, Key::A);
    rig.frame(vec![Event::Copy]);
    let copied = rig.copied.take().unwrap();
    assert!(copied.contains(r#""type":"mindmap""#) && copied.contains("Three"), "{copied}");
    rig.right_click_at(pos2(640.0, 700.0));
    rig.shot("mindmap-paper-menu");
    rig.key(Modifiers::NONE, Key::Escape);
    rig.paste(&copied);
    assert_eq!(rig.map().nodes.len(), 6);
    // Text becomes one node for each line.
    rig.paste("- Apples\n- Pears");
    assert_eq!(rig.map().nodes.len(), 8);
    rig.shot("mindmap-pasted");
    rig.right_click_at(pos2(300.0, 660.0));
    rig.click("Delete this mind map");
    assert!(rig.editor().canvas().is_none() && !rig.lines().iter().any(|line| matches!(line, Line::Object(_))));
}

#[test]
fn a_mind_map_moves_to_another_note() {
    let mut rig = Rig::new(loose);
    rig.click("a");
    let place = rig.find("Mind map");
    rig.right_click_at(place.center());
    rig.shot("block-menu");
    rig.click("Copy");
    let copied = rig.copied.take().unwrap();
    rig.right_click_at(place.center());
    rig.click("Delete the mind map");
    assert!(!rig.has("Mind map"));
    rig.key(Modifiers::NONE, Key::Escape);
    rig.click("Notes");
    rig.click("b");
    rig.click_at(at_line(&rig, 0, 200.0));
    rig.key(Modifiers::NONE, Key::Enter);
    rig.paste(&copied);
    assert!(rig.has("Mind map"), "{:?}", rig.text());
    // Selected together with text it also leaves as JSON.
    rig.key(Modifiers::CTRL | Modifiers::COMMAND, Key::A);
    rig.frame(vec![Event::Copy]);
    rig.settle();
    let all = rig.copied.take().unwrap();
    assert!(all.starts_with("Other\n{") && all.contains("Three"), "{all}");
    rig.wait(1.5);
    let body = rig.store.note("b").unwrap().body;
    assert!(body.iter().any(|block| block.kind == BlockKind::Mindmap && block.text.contains("Three")));
    // What an AI answers, with its own words around it.
    rig.key(Modifiers::CTRL, Key::End);
    rig.paste("```json\n{\"type\": \"mindmap\", \"nodes\": [{\"id\": 1, \"text\": \"Plan\"}, {\"id\": 2, \"parent\": 1, \"text\": \"Step\"}]}\n```");
    assert_eq!(rig.lines().iter().filter(|line| matches!(line, Line::Object(_))).count(), 2);
    rig.right_click_at(at_line(&rig, 0, 60.0));
    rig.click("Find in this note");
    rig.shot("find-from-menu");
}

#[test]
fn projects_have_notes_and_menus() {
    let mut rig = Rig::new(|store| {
        sample(store);
        let project = task_core::Project { name: "Garden".into(), description: "Vegetables for the whole street.\nStarts in spring.".into(), start: chart::this_day(), hours: 3.0, ..Default::default() };
        let id = store.save_project(&project, now()).unwrap();
        store.save_task(&task_core::Task { project_id: id, title: "Dig".into(), ..Default::default() }, now()).unwrap();
    });
    rig.click("Projects");
    let card = rig.find("Garden").center();
    rig.right_click_at(card);
    rig.shot("project-menu");
    rig.click("Edit");
    rig.shot("project-form");
    rig.click("Cancel");
    rig.click("Garden");
    rig.click("Add notes");
    rig.type_text("list v2");
    rig.click("Checklist v2");
    rig.key(Modifiers::NONE, Key::Escape);
    assert_eq!(rig.store.projects().unwrap()[0].note_ids, ["Checklistv2"]);
    rig.shot("project-notes");
    // One task of the project itself, which can come back.
    rig.click("Delete: Dig");
    assert!(!rig.has("Dig"));
    rig.click("Undo");
    assert!(rig.has("Dig"));
    // One that is a line in a note, after a question.
    let title = rig.store.tasks(None).unwrap().into_iter().find(|task| task.note_id.is_some()).unwrap().title;
    let before = rig.store.note("Checklistv2").unwrap().body.len();
    rig.click(&format!("Delete: {title}"));
    rig.shot("project-delete-task");
    rig.click("Delete");
    assert_eq!(rig.store.note("Checklistv2").unwrap().body.len(), before - 1);
    rig.click("New note");
    rig.type_text("x");
    rig.click("Projects");
    assert_eq!(rig.store.projects().unwrap()[0].note_ids.len(), 2);
    if rig.has("Delete project") { rig.key(Modifiers::NONE, Key::Escape); }
    let card = rig.find("Garden").center();
    rig.right_click_at(card);
    rig.click("Delete the project");
    rig.click("Delete");
    assert!(rig.store.projects().unwrap().is_empty());
}

#[test]
fn notes_leave_a_project_only_after_a_question() {
    let mut rig = Rig::new(sample);
    let project = task_core::Project { name: "Trip".into(), hours: 6.0, group_ids: vec![], note_ids: ["Packinglist", "Placestoeat", "Releasenotes"].map(String::from).to_vec(), ..Default::default() };
    rig.store.save_project(&project, now()).unwrap();
    let ids = |rig: &Rig| rig.store.projects().unwrap()[0].note_ids.clone();
    rig.click("Projects");
    rig.click("Trip");
    rig.frame(vec![Event::PointerMoved(rig.find("Open Packing list").center())]);
    rig.settle();
    rig.click("Remove Packing list…");
    rig.shot("project-remove");
    assert!(rig.has("Cancel") && rig.has("Remove from project") && rig.has("Delete"));
    rig.click("Cancel");
    assert_eq!(ids(&rig).len(), 3);
    rig.click("Remove Packing list…");
    rig.click("Remove from project");
    assert_eq!(ids(&rig), ["Placestoeat", "Releasenotes"]);
    assert!(rig.store.note("Packinglist").is_ok_and(|note| !note.is_deleted));

    // A frame over the rows takes both.
    let (first, last) = (rig.find("Open Places to eat"), rig.find("Open Release notes"));
    rig.drag(first.center(), last.center() + vec2(90.0, 6.0));
    rig.shot("project-select");
    assert!(rig.shows("2 selected") && rig.view.editor.is_none());
    rig.click("Select none");
    rig.frame(vec![Event::PointerMoved(rig.find("Open Places to eat").center())]);
    rig.settle();
    rig.click("Select Places to eat");
    rig.modifiers = Modifiers::CTRL | Modifiers::COMMAND;
    rig.click("Open Release notes");
    rig.modifiers = Modifiers::NONE;
    assert!(rig.shows("2 selected"));
    rig.click("Remove…");
    rig.click("Delete");
    assert!(rig.store.note("Placestoeat").unwrap().is_deleted && rig.store.note("Releasenotes").unwrap().is_deleted);
}

#[test]
fn a_frame_selects_notes() {
    let mut rig = Rig::new(sample);
    let cards: Vec<Rect> = ["Weekly report", "Đi chợ cuối tuần"].iter().map(|title| rig.find(title)).collect();
    let bottom = rig.nodes.iter().filter(|node| node.label().is_some_and(|label| label == "More")).filter_map(Node::bounds).map(|rect| rect.y1 as f32).fold(0.0, f32::max);
    // From below all cards up over everything.
    let from = pos2(1090.0, (bottom + 40.0).min(700.0));
    rig.button(from, PointerButton::Primary, true);
    rig.frame(vec![Event::PointerMoved(pos2(700.0, 300.0))]);
    rig.frame(vec![Event::PointerMoved(pos2(236.0, 90.0))]);
    rig.settle();
    rig.shot("frame");
    rig.button(pos2(236.0, 90.0), PointerButton::Primary, false);
    rig.settle();
    assert_eq!(rig.view.list.selected.len(), rig.nodes.iter().filter(|node| node.label() == Some("More")).count());
    rig.click_at(pos2(1095.0, 700.0));
    assert!(rig.view.list.selected.is_empty(), "a click on free space ends it");

    // It may also begin on a card.
    let start = cards[0].center_top() + vec2(0.0, 10.0);
    rig.drag(start, start + vec2(20.0, 8.0));
    assert_eq!(rig.view.list.selected, ["Weeklyreport"]);
    assert!(rig.view.editor.is_none());
    rig.modifiers = Modifiers::CTRL | Modifiers::COMMAND;
    let start = cards[1].center_top() + vec2(0.0, 10.0);
    rig.drag(start, start + vec2(20.0, 8.0));
    rig.modifiers = Modifiers::NONE;
    assert_eq!(rig.view.list.selected.len(), 2);
}

#[test]
fn a_frame_scrolls_the_page() {
    let mut rig = Rig::new(|store| (0..60).for_each(|index| note(store, &format!("Note {index}"), vec![block(BlockKind::Text, "a\nb\nc\nd", false)], |_| {})));
    let from = pos2(236.0, 200.0);
    rig.button(from, PointerButton::Primary, true);
    for _ in 0..90 {
        rig.frame(vec![Event::PointerMoved(pos2(900.0, 712.0))]);
    }
    rig.button(pos2(900.0, 712.0), PointerButton::Primary, false);
    rig.settle();
    assert!(rig.view.list.scroll() > 200.0, "{}", rig.view.list.scroll());
    assert!(rig.view.list.selected.len() > 20, "{}", rig.view.list.selected.len());
}

#[test]
fn tables_are_written_and_resized() {
    let mut rig = Rig::new(four_lines);
    rig.click("a");
    rig.right_click_at(at_line(&rig, 0, 60.0));
    rig.shot("insert-menu");
    assert!(rig.has("Mind map") && rig.has("Drawing"));
    rig.click("Table");
    rig.type_text("Item");
    rig.key(Modifiers::NONE, Key::Tab);
    rig.type_text("What it is for");
    rig.key(Modifiers::NONE, Key::Tab);
    rig.type_text("Buy");
    rig.key(Modifiers::NONE, Key::Tab);
    rig.type_text("Servo");
    rig.key(Modifiers::NONE, Key::Tab);
    rig.type_text("It moves the ears and the jaw and has to be strong enough for both, so better not take the smallest one that the shop has to offer");
    rig.key(Modifiers::NONE, Key::Tab);
    rig.type_text("6");
    let table = |rig: &Rig| rig.editor().doc().objects.values().find_map(|object| if let super::doc::Thing::Table(table) = &object.thing { Some(table.clone()) } else { None }).unwrap();
    assert_eq!((table(&rig).rows[1][0].text.as_str(), table(&rig).rows[1][2].text.as_str()), ("Servo", "6"));
    assert_eq!(rig.lines().len(), 5, "Tab and Enter stay in the table");
    rig.shot("table-writing");
    rig.key(Modifiers::NONE, Key::Escape);

    let place = rig.find("Table");
    let cell = pos2(place.left() + 30.0, place.top() + 56.0);
    rig.right_click_at(cell);
    rig.shot("table-menu");
    rig.click("Check boxes in this column, on or off");
    assert_eq!((table(&rig).rows[0][0].done, table(&rig).rows[1][0].done), (None, Some(false)));
    rig.click("Servo");
    assert_eq!(table(&rig).rows[1][0].done, Some(true));

    // Pulling a line, and then the best widths.
    let line = rig.find("Width of column 2");
    rig.drag(line.center(), line.center() - vec2(150.0, 0.0));
    let narrow = rig.find("Table").height();
    assert!(table(&rig).widths[1].is_some() && narrow > place.height(), "{narrow} {}", place.height());
    rig.shot("table-narrow");
    rig.right_click_at(rig.find("Servo").center());
    rig.shot("table-menu-2");
    rig.click("Auto resize: as few lines as possible");
    assert!(rig.find("Table").height() < narrow);
    rig.shot("table-fitted");
    rig.click("Add a row");
    rig.type_text("Fan");
    assert_eq!(table(&rig).rows.len(), 4);
    assert_eq!(table(&rig).rows[3][0], task_core::Cell { text: "Fan".into(), done: Some(false) });
    // Cells from a spreadsheet.
    rig.frame(vec![Event::Paste("a\tb\r\nc\td\r\n".into())]);
    rig.settle();
    assert_eq!((table(&rig).rows.len(), table(&rig).rows[4][1].text.as_str()), (5, "d"));
    rig.key(Modifiers::CTRL, Key::Z);
    assert_eq!(table(&rig).rows.len(), 4);
    rig.wait(2.0);
    let saved = rig.store.note("a").unwrap();
    assert!(saved.plain().contains("Servo"));
    assert_eq!(saved.body.iter().map(|block| block.checks().1).sum::<usize>(), 5);
}

#[test]
fn tasks_have_amounts() {
    let mut rig = Rig::new(four_lines);
    rig.click("a");
    rig.click("Amount: three");
    rig.type_text("12");
    rig.key(Modifiers::NONE, Key::Enter);
    rig.type_text("2 m");
    rig.shot("amounts");
    rig.key(Modifiers::NONE, Key::Escape);
    assert_eq!((rig.editor().doc().cell(2, 0), rig.editor().doc().cell(3, 0)), ("12", "2 m"));
    assert_eq!(rig.lines().len(), 4);
    rig.right_click_at(rig.find("Amount: three").center());
    rig.click("Add a column");
    rig.click("Column 2: three");
    rig.type_text("9 $");
    rig.key(Modifiers::NONE, Key::Escape);
    rig.shot("task-columns");
    rig.wait(2.0);
    let saved = rig.store.note("a").unwrap();
    assert_eq!(saved.body.iter().map(|block| block.cells.len()).collect::<Vec<_>>(), [0, 2, 2]);
    rig.view.run(Action::Back, &mut rig.store).unwrap();
    rig.settle();
    rig.shot("amounts-card");
    rig.click("a");
    assert_eq!(rig.editor().doc().cell(2, 1), "9 $");
    rig.right_click_at(at_line(&rig, 2, 60.0));
    rig.click("Columns of the tasks");
    rig.shot("task-columns-menu");
    rig.click("Make a table of the list");
    rig.shot("task-table");
    assert_eq!(rig.lines().len(), 4, "with a line below to go on writing");
}

#[test]
fn the_sidebar_hides() {
    let mut rig = Rig::new(sample);
    rig.click("Hide the sidebar (Ctrl+\\)");
    assert!(!rig.has("Groups"));
    rig.shot("sidebar-hidden");
    rig.frame(vec![Event::PointerMoved(pos2(2.0, 300.0))]);
    rig.settle();
    rig.shot("sidebar-peek");
    assert!(rig.has("Groups"));
    rig.click("Groups");
    assert!(rig.view.page == Page::Groups);
    rig.frame(vec![Event::PointerMoved(pos2(600.0, 300.0))]);
    rig.wait(1.0);
    assert!(!rig.has("Knowledge"));
    // A note is carried to a tag that is hidden at first.
    rig.view.run(Action::Go(Page::Notes), &mut rig.store).unwrap();
    rig.settle();
    let from = rig.find("Weekly report").center_top() + vec2(0.0, 12.0);
    rig.button(from, PointerButton::Primary, true);
    rig.frame(vec![Event::PointerMoved(from - vec2(20.0, 0.0))]);
    rig.frame(vec![Event::PointerMoved(pos2(3.0, 300.0))]);
    rig.settle();
    let tag = rig.find("Ideas").center();
    rig.frame(vec![Event::PointerMoved(tag)]);
    rig.settle();
    rig.shot("sidebar-carry");
    rig.button(tag, PointerButton::Primary, false);
    rig.settle();
    assert_eq!(rig.store.note("Weeklyreport").unwrap().tag_ids.len(), 2);

    rig.view.run(Action::Set("sidebarBack", "button".into()), &mut rig.store).unwrap();
    rig.frame(vec![Event::PointerMoved(pos2(600.0, 300.0))]);
    rig.wait(1.0);
    rig.shot("sidebar-button");
    rig.click("Show the sidebar (Ctrl+\\)");
    assert!(rig.has("Groups"));
    rig.key(Modifiers::CTRL, Key::Backslash);
    assert!(!rig.has("Groups"));
}

#[test]
fn the_trash_takes_only_the_selected_box() {
    let mut rig = Rig::new(|store| {
        let mut map = task_core::MindMap::default();
        let top = map.add_at(None, "Top", [0.0, 0.0]);
        let middle = map.add_at(Some(top), "Middle", [200.0, 0.0]);
        map.add_at(Some(middle), "End", [400.0, 0.0]);
        note(store, "a", vec![block(BlockKind::Mindmap, &serde_json::to_string(&map).unwrap(), true)], |_| {});
    });
    open_map(&mut rig);
    rig.click("Middle");
    rig.click("Delete only what is selected (Del)");
    let names: Vec<_> = rig.map().nodes.iter().map(|node| (node.text.clone(), node.parent)).collect();
    assert_eq!(names, [("Top".to_owned(), None), ("End".to_owned(), None)]);
}

#[test]
fn another_program_changes_the_open_note() {
    let mut rig = Rig::new(four_lines);
    rig.store.set_setting("apiToken", "t").unwrap();
    rig.click("a");
    rig.click_at(at_line(&rig, 0, 60.0));
    rig.type_text("!");
    let ask = |rig: &mut Rig, method: &str, body: &str| {
        // As the shell does it.
        rig.view.save(&mut rig.store);
        let request = crate::api::Request { method: method.into(), path: "/notes/a".into(), body: body.into(), token: "t".into(), ..Default::default() };
        let (answer, _) = crate::api::answer(&mut rig.store, &request, now());
        assert_eq!(answer.0, 200, "{answer:?}");
        rig.view.follow_note(&mut rig.store);
        rig.settle();
    };
    ask(&mut rig, "PATCH", r#"{"items": [{"text": "five", "amount": 5}]}"#);
    assert!(rig.text().starts_with("one!") && rig.text().ends_with("five"), "{}", rig.text());
    assert_eq!(rig.editor().doc().cell(4, 0), "5");
    rig.type_text("?");
    rig.wait(2.0);
    let saved = rig.store.note("a").unwrap().plain();
    assert!(saved.contains("five") && saved.contains('?'), "{saved}");
    ask(&mut rig, "DELETE", "");
    assert!(rig.view.editor.is_none() && rig.store.note("a").unwrap().is_deleted);
}

#[test]
fn what_a_chat_bot_writes_runs_and_is_undone() {
    let mut rig = Rig::new(four_lines);
    rig.click("Insights");
    rig.click("Data");
    rig.click("Copy the description for an AI");
    assert!(rig.copied.take().unwrap_or_default().contains("CREATE TABLE tasks"));
    rig.shot("before chat bot");
    let run = rig.find("Run");
    rig.click_at(run.left_top() + vec2(60.0, -50.0));
    rig.paste("Here you are:\n```sql\nINSERT INTO notes (id, title, body, created_at, edited_at) VALUES (new_id(), 'From a bot', markdown('- [ ] one'), now_ms(), now_ms());\n```\nHave fun!");
    rig.click("Run");
    rig.work();
    rig.shot("chat bot");
    assert_eq!(rig.store.last_run().unwrap().unwrap().what, "1 note added");
    let count = |rig: &Rig| rig.store.search(&Default::default()).unwrap().iter().filter(|note| note.title == "From a bot").count();
    assert_eq!(count(&rig), 1);
    rig.click("Undo the last run");
    rig.work();
    assert_eq!(count(&rig), 0);
    assert!(!rig.has("Undo the last run"));
}
