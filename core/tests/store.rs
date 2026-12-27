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
    Block { kind: BlockKind::Checklist, text: text.into(), checked: false }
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
