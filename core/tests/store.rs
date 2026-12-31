use std::fs;
use std::path::PathBuf;

use task_core::*;

/// A store in its own temporary folder, removed at the end of the test.
struct Fixture {
    store: Store,
    folder: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("task-core-{}", uuid::Uuid::new_v4()));
        Self { store: Store::open(&folder).unwrap(), folder }
    }

    fn save(&mut self, id: &str, now: Millis, change: impl FnOnce(&mut NoteInput)) -> Note {
        let mut input = NoteInput { id: id.into(), title: id.into(), ..Default::default() };
        change(&mut input);
        self.store.save_note(input, now).unwrap()
    }

    fn found(&self, query: Query) -> Vec<String> {
        self.store.search(&query).unwrap().into_iter().map(|note| note.id).collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn task(text: &str) -> Block {
    Block { kind: BlockKind::Checklist, text: text.into(), checked: false, ..Default::default() }
}

#[test]
fn saving_twice_updates_the_same_note() {
    let mut f = Fixture::new();
    f.save("a", 1, |n| n.body = vec![task("Milk")]);
    let note = f.save("a", 2, |n| n.title = "  Shopping ".into());
    assert_eq!((note.title.as_str(), note.created_at, note.edited_at), ("Shopping", 1, 2));
    assert!(note.body.is_empty());
    assert_eq!(f.found(Query::default()), ["a"]);
}

#[test]
fn notes_survive_a_restart() {
    let mut f = Fixture::new();
    f.save("a", 1, |n| n.body = vec![task("Milk")]);
    let reopened = Store::open(&f.folder).unwrap();
    assert_eq!(reopened.note("a").unwrap().body, [task("Milk")]);
}

#[test]
fn search_looks_in_titles_and_blocks_in_any_language() {
    let mut f = Fixture::new();
    f.save("a", 1, |n| n.title = "ĐI CHỢ".into());
    f.save("b", 2, |n| n.body = vec![task("Mua Sữa")]);
    let search = |keywords: &str| f.found(Query { keywords: keywords.into(), ..Default::default() });
    assert_eq!(search("đi chợ"), ["a"]);
    assert_eq!(search("SỮA"), ["b"]);
    assert!(search("checked").is_empty(), "must not match the stored JSON");
    assert!(search("%").is_empty());
}

#[test]
fn pinned_notes_come_first_and_missing_deadlines_last() {
    let mut f = Fixture::new();
    f.save("late", 1, |n| n.deadline = Some(200));
    f.save("soon", 2, |n| n.deadline = Some(100));
    f.save("never", 3, |_| {});
    f.save("pinned", 4, |n| n.is_pinned = true);
    let sorted = |ascending| f.found(Query { sort_by: SortField::Deadline, ascending, ..Default::default() });
    assert_eq!(sorted(true), ["pinned", "soon", "late", "never"]);
    assert_eq!(sorted(false), ["pinned", "late", "soon", "never"]);
}

#[test]
fn sorts_by_priority_and_title() {
    let mut f = Fixture::new();
    f.save("b", 1, |n| n.priority = Priority::Low);
    f.save("A", 2, |n| n.priority = Priority::High);
    f.save("c", 3, |_| {});
    assert_eq!(f.found(Query { sort_by: SortField::Priority, ..Default::default() }), ["A", "b", "c"]);
    assert_eq!(f.found(Query { sort_by: SortField::Title, ascending: true, ..Default::default() }), ["A", "b", "c"]);
}

#[test]
fn tags_filter_count_and_disappear_from_notes() {
    let mut f = Fixture::new();
    let work = f.store.save_tag(None, " Work ", "#3F7CAC").unwrap();
    let home = f.store.save_tag(None, "Home", "#C65D4B").unwrap();
    f.save("a", 1, |n| n.tag_ids = vec![work.clone(), home.clone(), "unknown".into()]);
    f.save("b", 2, |n| n.tag_ids = vec![home.clone()]);

    let tagged = Query { tag_ids: vec![work.clone()], ..Default::default() };
    assert_eq!(f.found(tagged), ["a"]);
    assert_eq!(f.store.note("a").unwrap().tag_ids, [work, home.clone()]);
    let counts: Vec<_> = f.store.tags().unwrap().into_iter().map(|t| (t.name, t.note_count)).collect();
    assert_eq!(counts, [("Home".to_string(), 2), ("Work".to_string(), 1)]);

    f.store.delete_tag(&home).unwrap();
    assert!(f.store.note("b").unwrap().tag_ids.is_empty());
}

#[test]
fn tag_names_are_unique_and_validated() {
    let f = Fixture::new();
    let id = f.store.save_tag(None, "Đọc", "#3F7CAC").unwrap();
    assert!(f.store.save_tag(None, "đọc", "#3F7CAC").is_err());
    assert!(f.store.save_tag(None, "  ", "#3F7CAC").is_err());
    assert!(f.store.save_tag(None, "Red", "red").is_err());
    f.store.save_tag(Some(id), "ĐỌC", "#000000").unwrap();
}

#[test]
fn trash_hides_restores_and_deletes() {
    let mut f = Fixture::new();
    f.save("a", 1, |_| {});
    assert!(f.store.delete_permanently("a").is_err(), "only from the trash");
    f.store.move_to_trash("a", 2).unwrap();
    assert!(f.found(Query::default()).is_empty());
    f.store.restore("a", 3).unwrap();
    assert_eq!(f.found(Query::default()), ["a"]);
    f.store.move_to_trash("a", 4).unwrap();
    f.store.empty_trash().unwrap();
    assert!(f.store.note("a").is_err());
}

#[test]
fn a_task_can_be_checked_from_the_list() {
    let mut f = Fixture::new();
    f.save("a", 1, |n| n.body = vec![task("One"), task("Two")]);
    f.store.set_task_checked("a", 1, true, 2).unwrap();
    let checked: Vec<_> = f.store.note("a").unwrap().body.iter().map(|b| b.checked).collect();
    assert_eq!(checked, [false, true]);
    assert!(f.store.set_task_checked("a", 9, true, 2).is_err());
}

#[test]
fn due_dates_notify_once_until_they_change() {
    let mut f = Fixture::new();
    let schedule = |n: &mut NoteInput| (n.reminder, n.deadline) = (Some(100), Some(200));
    f.save("a", 1, schedule);

    assert!(f.store.claim_due(99).unwrap().is_empty());
    let first = f.store.claim_due(100).unwrap();
    assert_eq!((first.len(), first[0].kind), (1, NotificationKind::Reminder));
    assert_eq!(first[0].note_id.as_deref(), Some("a"));
    assert!(f.store.claim_due(101).unwrap().is_empty());

    f.save("a", 102, schedule);
    assert!(f.store.claim_due(103).unwrap().is_empty(), "same date, no second notification");
    f.save("a", 104, |n| n.reminder = Some(105));
    assert_eq!(f.store.claim_due(300).unwrap().len(), 1, "new reminder; the deadline was removed");
    assert_eq!(f.store.note("a").unwrap().edited_at, 104, "notifying is not an edit");
}

#[test]
fn notes_in_the_trash_do_not_notify() {
    let mut f = Fixture::new();
    f.save("a", 1, |n| n.deadline = Some(100));
    f.store.move_to_trash("a", 2).unwrap();
    assert!(f.store.claim_due(500).unwrap().is_empty());
}

#[test]
fn notifications_can_be_read_and_deleted_and_outlive_their_note() {
    let mut f = Fixture::new();
    for id in ["a", "b"] {
        f.save(id, 1, |n| n.reminder = Some(1));
    }
    let created = f.store.claim_due(1).unwrap();
    f.store.mark_read(Some(created[0].id)).unwrap();
    assert_eq!(f.store.notifications().unwrap().iter().filter(|n| n.is_read).count(), 1);
    f.store.mark_read(None).unwrap();
    assert!(f.store.notifications().unwrap().iter().all(|n| n.is_read));

    f.store.move_to_trash("a", 2).unwrap();
    f.store.empty_trash().unwrap();
    assert_eq!(f.store.notifications().unwrap().iter().filter(|n| n.note_id.is_none()).count(), 1);
    f.store.delete_notification(created[0].id).unwrap();
    assert_eq!(f.store.notifications().unwrap().len(), 1);
}

#[test]
fn attached_files_are_removed_with_their_note() {
    let mut f = Fixture::new();
    f.save("a", 1, |_| {});
    let name = "báo cáo?.txt";
    let path = f.store.new_attachment_path("a", name).unwrap();
    assert!(path.starts_with(f.folder.join("attachments").join("a")));
    fs::write(&path, "hello").unwrap();
    f.store.add_attachment("a", name, &path).unwrap();

    let file = f.store.note("a").unwrap().attachments.remove(0);
    assert_eq!((file.name.as_str(), file.size), (name, 5));
    assert_eq!(f.store.attachment_path(&file.id).unwrap(), path);

    f.store.move_to_trash("a", 2).unwrap();
    f.store.delete_permanently("a").unwrap();
    assert!(!path.exists());
}

#[test]
fn ids_cannot_leave_the_data_folder() {
    let mut f = Fixture::new();
    for id in ["", "..", "a/b", "a\\b", "C:"] {
        assert!(f.store.save_note(NoteInput { id: id.into(), ..Default::default() }, 1).is_err(), "{id}");
    }
}

#[test]
fn settings_are_remembered() {
    let f = Fixture::new();
    f.store.set_setting("theme", "dark").unwrap();
    f.store.set_setting("theme", "light").unwrap();
    assert_eq!(f.store.settings().unwrap()["theme"], "light");
}

#[test]
fn groups_hold_notes_can_be_tagged_and_ungroup_on_delete() {
    let mut f = Fixture::new();
    let tag = f.store.save_tag(None, "Project", "#3F7CAC").unwrap();
    let g = f.store.save_group(None, "  Alpha ", vec![tag.clone()], 1).unwrap();
    assert_eq!(g.name, "Alpha");
    assert_eq!(g.tag_ids, [tag.clone()]);

    f.save("a", 2, |n| n.group_id = Some(g.id.clone()));
    f.save("b", 3, |_| {});

    assert_eq!(f.found(Query { group_id: Some(g.id.clone()), ..Default::default() }), ["a"]);
    assert_eq!(f.found(Query { ungrouped_only: true, ..Default::default() }), ["b"]);
    assert_eq!(f.store.group(&g.id).unwrap().note_count, 1);

    // Moving b into the group and toggling a tag on b
    f.store.set_note_group("b", Some(&g.id), 4).unwrap();
    f.store.toggle_tag_note(&tag, "b", true).unwrap();
    assert_eq!(f.store.group(&g.id).unwrap().note_count, 2);
    // Tag count includes 1 note ("b") + 1 group ("Alpha") = 2
    assert_eq!(f.store.tags().unwrap()[0].note_count, 2);

    // Deleting the group leaves notes intact and ungrouped
    f.store.delete_group(&g.id).unwrap();
    assert!(f.store.groups().unwrap().is_empty());
    assert_eq!(f.found(Query { ungrouped_only: true, ..Default::default() }), ["b", "a"]);
}

#[test]
fn query_filters_by_priority_and_deadline() {
    let mut f = Fixture::new();
    f.save("high_due", 1, |n| {
        n.priority = Priority::High;
        n.deadline = Some(500);
    });
    f.save("low_none", 2, |n| n.priority = Priority::Low);

    assert_eq!(f.found(Query { priority: Some(Priority::High), ..Default::default() }), ["high_due"]);
    assert_eq!(f.found(Query { deadline_none: true, ..Default::default() }), ["low_none"]);
    assert_eq!(
        f.found(Query { deadline_from: Some(100), deadline_to: Some(600), ..Default::default() }),
        ["high_due"]
    );
}

#[test]
fn the_next_due_date_is_known() {
    let mut f = Fixture::new();
    assert_eq!(f.store.next_due().unwrap(), None);
    f.save("a", 1, |n| n.deadline = Some(300));
    f.save("b", 1, |n| n.reminder = Some(200));
    f.save("c", 1, |n| n.reminder = Some(100));
    f.store.move_to_trash("c", 2).unwrap();
    assert_eq!(f.store.next_due().unwrap(), Some(200));
    f.store.claim_due(200).unwrap();
    assert_eq!(f.store.next_due().unwrap(), Some(300));
}

#[test]
fn groups_preview_their_last_notes() {
    let mut f = Fixture::new();
    let group = f.store.save_group(None, "Home", vec![], 1).unwrap().id;
    for (now, id) in [(2, "old"), (3, "new"), (4, "newest")] {
        f.save(id, now, |n| n.group_id = Some(group.clone()));
    }
    f.save("untitled", 5, |n| {
        n.title.clear();
        n.body = vec![task(" \nMilk")];
        n.group_id = Some(group.clone());
    });
    f.save("elsewhere", 6, |_| {});
    let previews = f.store.group_previews(3).unwrap();
    assert_eq!(previews[&group], ["Milk", "newest", "new"]);
    assert_eq!(previews.len(), 1);
}

#[test]
fn drawings_and_mind_maps_are_blocks() {
    let mut f = Fixture::new();
    let art = Drawing { shapes: vec![Shape { width: 3.0, points: vec![[0.0, 0.5], [10.1, 5.0]], ..Default::default() }], picture: None };
    let mut map = MindMap::new();
    let child = map.add(Some(1), "Đà Lạt");
    let block = |kind, text| Block { kind, text, checked: false, ..Default::default() };
    let body = vec![block(BlockKind::Drawing, serde_json::to_string(&art).unwrap()), block(BlockKind::Mindmap, serde_json::to_string(&map).unwrap())];
    f.save("a", 1, |n| n.body = body.clone());
    let note = f.store.note("a").unwrap();
    assert_eq!(note.body, body);
    assert_eq!(serde_json::from_str::<Drawing>(&note.body[0].text).unwrap(), art);
    let find = |words: &str| f.found(Query { keywords: words.into(), ..Default::default() }).len();
    assert_eq!((find("đà lạt"), find("points"), find("parent")), (1, 0, 0), "found by what is written in it, not by how it is stored");
    assert_eq!(map.node(child).unwrap().parent, Some(1));
}

#[test]
fn mind_maps_stay_trees() {
    let mut map = MindMap::new();
    let a = map.add(Some(1), "a");
    let b = map.add(Some(a), "b");
    let c = map.add(Some(1), "c");
    assert!(!map.attach(a, Some(b)), "a branch cannot hang below itself");
    assert!(map.attach(b, Some(c)));
    assert!(map.join(a, b) && !map.join(b, a));
    map.tidy();
    for (index, node) in map.nodes.iter().enumerate() {
        for other in &map.nodes[index + 1..] {
            assert!((node.at[0] - other.at[0]).abs() > 100.0 || (node.at[1] - other.at[1]).abs() > 40.0, "{node:?} covers {other:?}");
        }
    }
    map.remove(c);
    assert_eq!((map.nodes.len(), map.links.len()), (2, 0));
}

#[test]
fn an_old_database_is_copied_before_it_changes() {
    let f = Fixture::new();
    let folder = f.folder.join("old");
    fs::create_dir_all(&folder).unwrap();
    drop(Store::open(&folder).unwrap());
    let old = rusqlite::Connection::open(folder.join("tasks.db")).unwrap();
    let names: Vec<String> = old.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT IN ('notes', 'tags', 'note_tags', 'attachments', 'notifications', 'settings', 'groups', 'group_tags') AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'file_words_%'").unwrap()
        .query_map([], |row| row.get(0)).unwrap().map(|name| name.unwrap()).collect();
    old.execute_batch("PRAGMA foreign_keys = 0").unwrap();
    names.iter().for_each(|name| old.execute_batch(&format!("DROP TABLE {name}")).unwrap());
    old.execute_batch("INSERT INTO notes (id, title, body, created_at, edited_at) VALUES ('x', 'Old', '[]', 1, 1); PRAGMA user_version = 2").unwrap();
    drop(old);
    assert_eq!(Store::open(&folder).unwrap().note("x").unwrap().title, "Old");
    let copy = rusqlite::Connection::open(folder.join("tasks-version-2.backup.db")).unwrap();
    assert_eq!(copy.query_row("SELECT title FROM notes", [], |row| row.get::<_, String>(0)).unwrap(), "Old");
}

fn text(text: &str) -> Vec<Block> {
    vec![Block { kind: BlockKind::Text, text: text.into(), checked: false, ..Default::default() }]
}

#[test]
fn references_connect_notes() {
    let mut f = Fixture::new();
    f.save("Garden", 1, |n| n.body = text("See [[tools|my tools]] and [[Nothing]]."));
    f.save("Tools", 2, |n| n.body = text("Spade"));
    f.save("Alone", 3, |n| n.body = text("[[Alone]]"));
    let know = f.store.knowledge().unwrap();
    let title = |index: usize| know.notes[index].title.as_str();
    assert_eq!(know.edges.iter().map(|e| (title(e.from), title(e.to), e.kind)).collect::<Vec<_>>(), [("Garden", "Tools", EdgeKind::Reference)]);
    assert_eq!(know.orphans().into_iter().map(title).collect::<Vec<_>>(), ["Alone"]);
    assert_eq!((title(know.missing[0].note), know.missing[0].text.as_str()), ("Garden", "Nothing"));

    f.save("Tools", 4, |n| n.title = "Sheds".into());
    assert_eq!(f.store.rename_references("Tools", "Sheds", 5).unwrap(), 1);
    assert_eq!(f.store.note("Garden").unwrap().body, text("See [[Sheds|my tools]] and [[Nothing]]."));

    f.store.set_link("Alone", "Tools", true).unwrap();
    f.store.set_link("Tools", "Alone", true).unwrap();
    assert_eq!(f.store.knowledge().unwrap().edges.len(), 2, "one relation for both directions");
    f.store.set_link("Tools", "Alone", false).unwrap();
    assert_eq!(f.store.knowledge().unwrap().edges.len(), 1);
}

#[test]
fn similar_notes_are_found() {
    let mut f = Fixture::new();
    f.save("soup", 1, |n| n.body = text("Boil onions, carrots and celery for the vegetable soup broth."));
    f.save("soup2", 2, |n| n.body = text("Boil onions, carrots and celery for the vegetable soup broth!"));
    f.save("stew", 3, |n| n.body = text("The stew needs onions, carrots, celery and beef."));
    f.save("rust", 4, |n| n.body = text("The borrow checker rejects two mutable references."));
    f.save("rust2", 5, |n| n.body = text("Mutable references and the borrow checker explained."));
    let know = f.store.knowledge().unwrap();
    let id = |index: usize| know.notes[index].id.as_str();
    let pairs = know.duplicates();
    assert_eq!(pairs.len(), 1, "{:?}", pairs.iter().map(|p| (id(p.0), id(p.1), p.2)).collect::<Vec<_>>());
    let clusters = know.clusters();
    assert_eq!(clusters.iter().map(|c| c.notes.len()).collect::<Vec<_>>(), [3, 2], "{clusters:?}");
    assert_eq!(id(know.search("celery beef")[0].0), "stew");
}

#[test]
fn topics_collect_names() {
    let mut f = Fixture::new();
    f.save("a", 1, |n| n.body = text("We met Nguyễn Minh at Acme Corp today. The app uses SQLite. Today was fine."));
    f.save("b", 2, |n| n.body = text("Ask Minh about it, he knows Rust and rusty things."));
    let ideas = f.store.knowledge().unwrap().topic_ideas();
    let kind = |name: &str| ideas.iter().find(|idea| idea.0 == name).map(|idea| idea.1);
    assert_eq!((kind("Nguyễn Minh"), kind("Acme Corp"), kind("SQLite"), kind("Today")), (Some("person"), Some("organization"), Some("technology"), None), "{ideas:?}");
    let full = f.store.save_topic("", "Nguyễn Minh", "person", &[]).unwrap();
    let short = f.store.save_topic("", "Minh", "person", &[]).unwrap();
    f.store.save_topic("", "Rust", "technology", &[]).unwrap();
    assert!(f.store.save_topic("", "rust", "technology", &[]).is_err());
    let know = f.store.knowledge().unwrap();
    assert_eq!(know.same_topics().len(), 1);
    assert_eq!(know.topic_notes[know.topics.iter().position(|t| t.name == "Rust").unwrap()].len(), 1, "not \"rusty\"");
    f.store.merge_topics(&full, &short).unwrap();
    let topics = f.store.topics().unwrap();
    assert_eq!((topics.len(), topics[0].aliases.clone()), (2, vec!["Minh".to_owned()]));
}

#[test]
fn the_audit_says_what_is_missing() {
    let mut f = Fixture::new();
    f.save("quote", 1, |n| n.body = text("> 40% of all statistics are made up"));
    f.save("cited", 1, |n| n.body = text("> 40% https://example.com/study"));
    f.save("empty", 1, |_| {});
    let audit = |f: &Fixture| f.store.knowledge().unwrap().audit(&f.store.sources(None).unwrap(), 2);
    let count = |f: &Fixture, title: &str| audit(f).iter().find(|(name, _)| *name == title).map_or(0, |(_, items)| items.len());
    assert_eq!((count(&f, "Quotes or figures without a source"), count(&f, "Empty")), (1, 1));
    f.store.add_source("quote", "document", "book.pdf", "", 3).unwrap();
    assert_eq!(count(&f, "Quotes or figures without a source"), 0);
}

#[test]
fn tasks_follow_the_checklists() {
    let mut f = Fixture::new();
    f.save("n", 1, |n| n.body = vec![task("Write  text"), Block { checked: true, ..task("Draw") }]);
    let id = f.store.save_project(&Project { name: "Book".into(), hours: 4.0, note_ids: vec!["n".into()], ..Default::default() }, 1).unwrap();
    let mut tasks = f.store.tasks(Some(&id)).unwrap();
    assert_eq!(tasks.iter().map(|task| (task.title.as_str(), task.progress)).collect::<Vec<_>>(), [("Write text", 0), ("Draw", 100)]);

    // Done here is done there.
    tasks[0].progress = 100;
    tasks[0].hours = 9.0;
    f.store.save_task(&tasks[0], 2).unwrap();
    assert!(f.store.note("n").unwrap().body[0].checked);

    // Written differently, it is still the same task.
    f.save("n", 3, |n| n.body = vec![task("Write the text"), Block { checked: true, ..task("Draw") }]);
    f.store.take_tasks(&id, 3).unwrap();
    let tasks = f.store.tasks(Some(&id)).unwrap();
    assert_eq!((tasks[0].title.as_str(), tasks[0].progress, tasks[0].hours), ("Write the text", 0, 9.0));

    f.save("n", 4, |_| {});
    f.store.take_tasks(&id, 4).unwrap();
    assert!(f.store.tasks(Some(&id)).unwrap().is_empty());
}

#[test]
fn tasks_cannot_wait_for_each_other() {
    let mut f = Fixture::new();
    let project = f.store.save_project(&Project { name: "P".into(), hours: 4.0, ..Default::default() }, 1).unwrap();
    let new = |title: &str, needs: Vec<String>| Task { project_id: project.clone(), title: title.into(), needs, ..Default::default() };
    let a = f.store.save_task(&new("a", vec![]), 1).unwrap();
    let b = f.store.save_task(&new("b", vec![a.clone()]), 1).unwrap();
    let mut first = f.store.task(&a).unwrap().unwrap();
    first.needs = vec![b];
    assert!(f.store.save_task(&first, 2).is_err());
}

#[test]
fn one_clock_runs_at_a_time() {
    const HOUR: Millis = 3_600_000;
    let mut f = Fixture::new();
    let project = f.store.save_project(&Project { name: "P".into(), hours: 4.0, ..Default::default() }, 1).unwrap();
    let task = f.store.save_task(&Task { project_id: project.clone(), title: "a".into(), ..Default::default() }, 1).unwrap();
    f.store.start_clock(&project, Some(&task), 0).unwrap();
    f.store.start_clock(&project, None, HOUR).unwrap();
    assert_eq!(f.store.clock().unwrap(), Some((project.clone(), None, HOUR)));
    f.store.stop_clock(3 * HOUR).unwrap();
    let mut spent: Vec<f32> = f.store.time_spent(9 * HOUR).unwrap().into_iter().map(|(_, _, hours)| hours).collect();
    spent.sort_by(f32::total_cmp);
    assert_eq!((spent, f.store.clock().unwrap()), (vec![1.0, 2.0], None));
}

fn flow(name: &str, trigger: Trigger, steps: Vec<Step>) -> Flow {
    Flow { name: name.into(), is_on: true, trigger, steps, ..Default::default() }
}

/// Does all runs that wait, without the slow steps.
fn work(store: &mut Store, now: Millis) -> Vec<Job> {
    let mut jobs = Vec::new();
    for _ in 0..50 {
        let all = store.take_happened();
        if all.is_empty() {
            return jobs;
        }
        for happened in all {
            for mut run in store.start_runs(&happened, now).unwrap() {
                while let Next::Wait(job) = store.advance(&mut run, now, ("2026-12-31", "12:00")) {
                    jobs.push(job);
                    run.came(Ok("answer".into()));
                }
            }
        }
    }
    panic!("the workflows never end");
}

#[test]
fn workflows_follow_what_happens() {
    let mut f = Fixture::new();
    let mut tagged = flow("Sort", Trigger::NoteCreated, vec![Step::AddTag { tag: "Money".into() }, Step::Notify { text: "New: {title} {nothing}".into() }]);
    tagged.conditions = vec![Condition { field: Field::Text, test: Test::Contains, value: "INVOICE".into() }];
    tagged.otherwise = vec![Step::Pin];
    f.store.save_flow(&tagged, 1, 0).unwrap();
    f.store.save_flow(&flow("Chain", Trigger::TagAdded { tag: "money".into() }, vec![Step::AddTask { text: "Pay {title}".into() }]), 1, 0).unwrap();
    f.save("Bill", 2, |n| n.body = vec![Block { kind: BlockKind::Text, text: "An invoice".into(), checked: false, ..Default::default() }]);
    f.save("Other", 3, |_| {});
    let jobs = work(&mut f.store, 4);
    let bill = f.store.note("Bill").unwrap();
    assert_eq!(jobs, [Job::Notify { title: "Sort".into(), text: "New: Bill {nothing}".into(), note: Some("Bill".into()) }]);
    assert_eq!(bill.body[1].text, "Pay Bill");
    assert_eq!(bill.tag_ids.len(), 1);
    assert!(f.store.note("Other").unwrap().is_pinned);
    assert_eq!(f.store.runs(None, 10).unwrap().len(), 3);
}

#[test]
fn workflows_that_start_each_other_end() {
    let mut f = Fixture::new();
    f.store.save_flow(&flow("Loop", Trigger::NoteCreated, vec![Step::CreateNote { title: "Again".into(), text: String::new() }]), 1, 0).unwrap();
    f.save("a", 2, |_| {});
    work(&mut f.store, 3);
    assert_eq!(f.store.search(&Query::default()).unwrap().len(), 1 + MAX_DEPTH as usize);
}

#[test]
fn a_failed_step_ends_the_run() {
    let mut f = Fixture::new();
    let id = f.store.save_flow(&flow("Fails", Trigger::Manual, vec![Step::Pin, Step::CreateNote { title: "Never".into(), text: String::new() }]), 1, 0).unwrap();
    let mut run = f.store.start_runs(&Happened { what: What::Manual(id), note: None, depth: 0 }, 1).unwrap().remove(0);
    assert!(matches!(f.store.advance(&mut run, 1, ("", "")), Next::Done));
    let runs = f.store.runs(None, 10).unwrap();
    assert!(!runs[0].is_ok && runs[0].log.contains("Failed"));
    assert!(f.store.search(&Query::default()).unwrap().is_empty());
}

#[test]
fn what_comes_from_outside_stays_data() {
    let mut f = Fixture::new();
    let steps = vec![Step::Request { method: "POST".into(), url: "http://x/{payload}".into(), body: "{\"a\": \"{payload}\"}".into() }];
    f.store.save_flow(&flow("Hook", Trigger::Webhook { name: "in".into() }, steps), 1, 0).unwrap();
    let mut run = f.store.start_runs(&Happened { what: What::Webhook("in".into(), "\"{title}/&".into()), note: None, depth: 0 }, 1).unwrap().remove(0);
    let Next::Wait(Job::Request { url, body, .. }) = f.store.advance(&mut run, 1, ("", "")) else { panic!() };
    assert_eq!(url, "http://x/%22%7Btitle%7D%2F%26");
    assert_eq!(body, r#"{"a": "\"{title}/&"}"#);
    assert_eq!(decode("%22a%20b+c%zz"), "\"a b c%zz");
}

#[test]
fn times_and_folders_fit() {
    const HOUR: Millis = 3_600_000;
    let at = |hour, days| Trigger::Daily { hour, minute: 0, days };
    // Thursday 00:00 UTC is 07:00 in Vietnam.
    assert_eq!(at(8, vec![]).next(0, 7 * HOUR), Some(HOUR));
    assert_eq!(at(7, vec![]).next(0, 7 * HOUR), Some(24 * HOUR));
    assert_eq!(at(8, vec![4]).next(0, 7 * HOUR), Some(25 * HOUR));
    let f = Fixture::new();
    f.store.save_flow(&flow("Time", Trigger::Every { minutes: 10 }, vec![Step::Pin]), 0, 0).unwrap();
    assert_eq!(f.store.next_flow().unwrap(), Some(600_000));
    assert_eq!(f.store.claim_flows(700_000, 0).unwrap().len(), 1);
    assert!(f.store.claim_flows(700_000, 0).unwrap().is_empty());
    f.store.save_flow(&flow("Files", Trigger::File { folder: "C:/In/".into(), pattern: ".PDF".into() }, vec![Step::Notify { text: "{file}".into() }]), 0, 0).unwrap();
    let count = |path: &str| f.store.start_runs(&Happened { what: What::File(path.into()), note: None, depth: 0 }, 1).unwrap().len();
    assert_eq!((count("c:\\in\\a.pdf"), count("c:\\in\\a.txt"), count("c:\\inside\\a.pdf")), (1, 0, 0));
}

#[test]
fn activity_is_counted() {
    let mut f = Fixture::new();
    f.save("a", 1, |n| n.body = vec![task("x")]);
    f.store.set_task_checked("a", 0, true, 2).unwrap();
    let kinds: Vec<String> = f.store.activity(0).unwrap().into_iter().map(|(_, kind, _)| kind).collect();
    assert_eq!(kinds, ["created", "done", "edited"]);
}

#[test]
fn a_task_leaves_its_note_as_well() {
    let mut f = Fixture::new();
    f.save("a", 1, |n| n.body = vec![task("x"), task("y")]);
    let id = f.store.save_project(&Project { name: "P".into(), description: " Why ".into(), note_ids: vec!["a".into()], ..Default::default() }, 1).unwrap();
    assert_eq!(f.store.projects().unwrap()[0].description, "Why");
    let own = f.store.save_task(&Task { project_id: id.clone(), title: "z".into(), ..Default::default() }, 1).unwrap();
    let first = f.store.tasks(Some(&id)).unwrap()[0].clone();
    f.store.delete_task(&first.id, 2).unwrap();
    f.store.delete_task(&own, 2).unwrap();
    f.store.take_tasks(&id, 3).unwrap();
    assert_eq!(f.store.tasks(Some(&id)).unwrap().into_iter().map(|task| task.title).collect::<Vec<_>>(), ["y"]);
    assert_eq!(f.store.note("a").unwrap().body.len(), 1);
}

#[test]
fn questions_cannot_change_anything() {
    let mut f = Fixture::new();
    f.save("a", 1, |_| {});
    assert_eq!(ask(&f.folder, "SELECT title, 1.5 AS x FROM notes;").unwrap(), Table { columns: vec!["title".into(), "x".into()], rows: vec![vec!["a".into(), "1.50".into()]], is_cut: false });
    for sql in ["DELETE FROM notes", "DELETE FROM notes RETURNING id", "PRAGMA user_version = 9", "SELECT 1; DELETE FROM notes", "nonsense"] {
        assert!(ask(&f.folder, sql).is_err(), "{sql}");
    }
    assert!(f.store.note("a").is_ok());
    f.store.save_widget(&Widget { name: "One".into(), sql: "SELECT 1".into(), ..Default::default() }).unwrap();
    f.store.save_widget(&Widget { name: "Two".into(), sql: "SELECT 2".into(), look: Look::Bars, ..Default::default() }).unwrap();
    f.store.move_widget_up(&f.store.widgets().unwrap()[1].id).unwrap();
    assert_eq!(f.store.widgets().unwrap()[0].look, Look::Bars);
}

#[test]
fn files_are_found_by_name_and_words() {
    let mut f = Fixture::new();
    let folder = f.folder.join("things");
    fs::create_dir_all(folder.join("deep/node_modules")).unwrap();
    fs::write(folder.join("deep/Báo cáo.txt"), "The quarterly numbers").unwrap();
    fs::write(folder.join("deep/node_modules/a.txt"), "quarterly").unwrap();
    fs::write(folder.join("photo.jpg"), "quarterly").unwrap();
    let path = folder.display().to_string();
    assert_eq!(f.store.scan(&path, 1).unwrap(), 2);
    let find = |store: &Store, words: &str| store.find_files(words).unwrap().len();
    assert_eq!((find(&f.store, "bao"), find(&f.store, "quarter numbers"), find(&f.store, "photo"), find(&f.store, "\" OR *")), (1, 1, 1, 0));
    fs::write(folder.join("deep/Báo cáo.txt"), "Something else now").unwrap();
    fs::remove_file(folder.join("photo.jpg")).unwrap();
    f.store.scan(&path, 2).unwrap();
    assert_eq!((find(&f.store, "quarterly"), find(&f.store, "photo"), find(&f.store, "something")), (0, 0, 1));
    f.store.delete_folder(&path).unwrap();
    assert_eq!(find(&f.store, "something"), 0);
}

const NOW: Millis = 1_800_000_000_000;

/// Everything that can be changed, as text.
fn everything(folder: &std::path::Path) -> Vec<String> {
    let tables = ["notes", "groups", "tags", "note_tags", "group_tags", "links", "topics", "sources", "projects", "project_items", "tasks", "milestones", "time_log", "attachments", "plans"];
    tables.iter().map(|table| format!("{table} {:?}", ask(folder, &format!("SELECT * FROM {table} ORDER BY 1, 2")).unwrap().rows)).collect()
}

#[test]
fn what_the_description_shows_runs_and_can_be_undone() {
    let mut all = Fixture::new();
    all.save("old", NOW, |note| note.body = blocks("- [ ] one"));
    let before = everything(&all.folder);
    let description = all.store.description().unwrap();
    assert!(description.contains("CREATE TABLE notes") && description.contains("group_id TEXT REFERENCES groups"), "{description}");
    let examples = description.split("# Examples").nth(1).unwrap().split("# The tables").next().unwrap();
    // The way chat bots answer.
    let answer = format!("Sure, here it is!\n{}\nDon't hesitate to ask; have fun.", examples.replace("```sql\n", "```sql\n-- Here's the first part\nBEGIN TRANSACTION;\n").replace("\n```", "\nCOMMIT;\n```"));
    assert!(!is_question(&all.folder, &answer));
    all.store.run(&answer, NOW).unwrap();
    assert_eq!(all.store.last_run().unwrap().unwrap().what, "1 group added, 1 note added, 1 tag added, 1 project added, 2 tasks added");
    let spring = all.store.search(&Query { keywords: "seeds".into(), ..Default::default() }).unwrap().remove(0);
    assert_eq!((spring.tag_ids.len(), spring.priority, spring.group_id.is_some()), (1, Priority::Medium, true));
    assert_eq!(spring.body.iter().filter(|block| block.kind == BlockKind::Checklist).count(), 2);
    assert_eq!(spring.body.iter().find_map(Block::table).unwrap().checks(), (0, 2));
    all.store.undo_run().unwrap();
    assert_eq!(everything(&all.folder), before);
    assert_eq!(all.store.last_run().unwrap(), None);
}

#[test]
fn a_run_changes_all_or_nothing() {
    let mut all = Fixture::new();
    all.save("a", NOW, |_| {});
    all.store.set_setting("apiToken", "secret").unwrap();
    let before = everything(&all.folder);
    let good = "UPDATE notes SET title = 'Changed; really' WHERE id = 'a';";
    for bad in [
        "INSERT INTO nothing VALUES (1)",
        "DELETE FROM notes",
        "INSERT OR REPLACE INTO notes (id, title, body, created_at, edited_at) VALUES ('a', 'x', '[]', now_ms(), now_ms())",
        "UPDATE notes SET body = 'plain text'",
        "UPDATE notes SET body = '[{\"kind\": \"odd\"}]'",
        "UPDATE notes SET edited_at = unixepoch()",
        "UPDATE notes SET edited_at = 'today'",
        "UPDATE notes SET group_id = 'none'",
        "INSERT INTO tags (name, color) VALUES ('x', '#000000')",
        "INSERT INTO tags (id, name, color) VALUES ('../x', 'x', '#000000')",
        "INSERT INTO projects (id, name, start, created_at) VALUES ('p', 'p', now_ms(), now_ms())",
        "INSERT INTO projects (id, name, start, created_at) VALUES ('p', 'p', 1, now_ms()); INSERT INTO tasks (id, project_id, title, needs, position, created_at) VALUES ('t', 'p', 't', '[\"u\"]', 1, now_ms()), ('u', 'p', 'u', '[\"t\"]', 2, now_ms())",
        "UPDATE settings SET value = 'x'",
        "UPDATE notes SET title = (SELECT value FROM settings)",
        "INSERT INTO workflows (id, name, data, created_at) VALUES ('w', 'w', '{}', 1)",
        "DELETE FROM undo",
        "DROP TABLE notes",
        "PRAGMA foreign_keys = 0",
        "ATTACH 'x.db' AS x",
        "create note Garden",
    ] {
        assert!(all.store.run(&format!("{good}\n{bad};"), NOW).is_err(), "{bad}");
        assert_eq!(everything(&all.folder), before, "{bad}");
        assert_eq!(all.store.last_run().unwrap(), None);
    }
    // Everything works as before.
    all.store.run(good, NOW).unwrap();
    assert_eq!(all.store.note("a").unwrap().title, "Changed; really");
    all.save("b", NOW, |_| {});
    assert_eq!(all.store.last_run().unwrap().unwrap().what, "1 note changed");
}

#[test]
fn undo_brings_back_what_was_removed_and_keeps_later_work() {
    let mut all = Fixture::new();
    let group = all.store.save_group(None, "G", Vec::new(), NOW).unwrap().id;
    all.save("a", NOW, |note| note.group_id = Some(group));
    all.save("b", NOW, |note| note.body = blocks("text"));
    let project = all.store.save_project(&Project { name: "P".into(), hours: 6.0, note_ids: vec!["a".into()], ..Default::default() }, NOW).unwrap();
    all.store.save_task(&Task { project_id: project.clone(), title: "it's".into(), hours: 1.5, ..Default::default() }, NOW).unwrap();
    let before = everything(&all.folder);
    all.store.run("DELETE FROM projects; DELETE FROM groups; INSERT INTO links VALUES ('a', 'b'); UPDATE notes SET title = title || '!'; UPDATE notes SET title = title || '?', edited_at = now_ms()", NOW).unwrap();
    assert_eq!(all.store.last_run().unwrap().unwrap().what.matches("2 notes changed").count(), 1);
    assert!(all.store.projects().unwrap().is_empty() && all.store.note("a").unwrap().group_id.is_none());
    all.store.undo_run().unwrap();
    assert_eq!(everything(&all.folder), before);

    // Two runs, and work on the first in between.
    all.store.run("INSERT INTO notes (id, title, body, created_at, edited_at) VALUES ('n', 'n', markdown('x'), now_ms(), now_ms()), ('m', 'm', markdown('x'), now_ms(), now_ms()); UPDATE notes SET title = 'B', body = add_markdown(body, 'more') WHERE id = 'b'", NOW).unwrap();
    all.store.run("SELECT 1; UPDATE notes SET priority = 3 WHERE id = 'n'", NOW).unwrap();
    all.save("n", NOW + 90_000_000_000, |note| note.body = blocks("mine"));
    all.save("b", NOW + 90_000_000_000, |note| { note.title = "B".into(); note.body = blocks("mine") });
    all.store.undo_run().unwrap();
    all.store.undo_run().unwrap();
    assert!(all.store.note("m").is_err());
    let kept = all.store.note("n").unwrap();
    assert!(kept.is_deleted && kept.plain() == "mine");
    assert_eq!((all.store.note("b").unwrap().title.as_str(), all.store.note("b").unwrap().plain().as_str()), ("b", "mine"));
}
