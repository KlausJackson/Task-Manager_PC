use std::cell::{Cell, RefCell};
use std::cmp::{Ordering, Reverse};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension, Row};
use uuid::Uuid;

use crate::{
    fail, Attachment, Block, Group, Happened, Millis, Note, NoteInput, Notification, NotificationKind, Priority, Query, Result,
    SortField, Tag, What,
};

const MAX_TITLE: usize = 500;
const MAX_BLOCKS: usize = 10_000;
const MAX_BLOCK_TEXT: usize = 1_000_000;
const MAX_ART: usize = 32_000_000;
const MAX_TAG_NAME: usize = 50;
const MAX_GROUP_NAME: usize = 100;

/// Each entry brings the database one version further. Never edit one that was released, add a new one.
const MIGRATIONS: &[&str] = &["
CREATE TABLE notes (
    id                TEXT PRIMARY KEY,
    title             TEXT NOT NULL,
    body              TEXT NOT NULL,
    is_pinned         INTEGER NOT NULL DEFAULT 0,
    priority          INTEGER NOT NULL DEFAULT 0,
    deadline          INTEGER,
    reminder          INTEGER,
    deadline_notified INTEGER NOT NULL DEFAULT 0,
    reminder_notified INTEGER NOT NULL DEFAULT 0,
    is_deleted        INTEGER NOT NULL DEFAULT 0,
    created_at        INTEGER NOT NULL,
    edited_at         INTEGER NOT NULL
);
CREATE TABLE tags (
    id    TEXT PRIMARY KEY,
    name  TEXT NOT NULL,
    color TEXT NOT NULL
);
CREATE TABLE note_tags (
    note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    tag_id  TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (note_id, tag_id)
);
CREATE INDEX note_tags_by_tag ON note_tags(tag_id);
CREATE TABLE attachments (
    id      TEXT PRIMARY KEY,
    note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    name    TEXT NOT NULL,
    file    TEXT NOT NULL,
    size    INTEGER NOT NULL
);
CREATE INDEX attachments_by_note ON attachments(note_id);
CREATE TABLE notifications (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    kind       TEXT NOT NULL,
    title      TEXT NOT NULL,
    body       TEXT NOT NULL,
    note_id    TEXT REFERENCES notes(id) ON DELETE SET NULL,
    is_read    INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
", "
CREATE TABLE groups (
    id         TEXT PRIMARY KEY,
    name       TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    edited_at  INTEGER NOT NULL
);
ALTER TABLE notes ADD COLUMN group_id TEXT REFERENCES groups(id) ON DELETE SET NULL;
CREATE INDEX notes_by_group ON notes(group_id);
CREATE TABLE group_tags (
    group_id TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
    tag_id   TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (group_id, tag_id)
);
CREATE INDEX group_tags_by_tag ON group_tags(tag_id);
", "
-- Relations somebody made by hand. The ones in the text are found by reading it.
CREATE TABLE links (
    a TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    b TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    PRIMARY KEY (a, b)
);
CREATE TABLE topics (
    id      TEXT PRIMARY KEY,
    name    TEXT NOT NULL,
    kind    TEXT NOT NULL,
    aliases TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE sources (
    id         TEXT PRIMARY KEY,
    note_id    TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    kind       TEXT NOT NULL,
    target     TEXT NOT NULL,
    title      TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX sources_by_note ON sources(note_id);
CREATE TABLE projects (
    id         TEXT PRIMARY KEY,
    name       TEXT NOT NULL,
    -- Days since 1970 in local time, like all days of projects.
    start      INTEGER NOT NULL,
    deadline   INTEGER,
    hours      REAL NOT NULL DEFAULT 6,
    weekends   INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE TABLE project_items (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    note_id    TEXT REFERENCES notes(id) ON DELETE CASCADE,
    group_id   TEXT REFERENCES groups(id) ON DELETE CASCADE,
    UNIQUE (project_id, note_id),
    UNIQUE (project_id, group_id)
);
CREATE TABLE tasks (
    id         TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    note_id    TEXT REFERENCES notes(id) ON DELETE SET NULL,
    title      TEXT NOT NULL,
    hours      REAL NOT NULL DEFAULT 2,
    weight     REAL NOT NULL DEFAULT 1,
    progress   INTEGER NOT NULL DEFAULT 0,
    deadline   INTEGER,
    needs      TEXT NOT NULL DEFAULT '[]',
    position   INTEGER NOT NULL,
    done_at    INTEGER,
    created_at INTEGER NOT NULL
);
CREATE INDEX tasks_by_project ON tasks(project_id);
CREATE TABLE milestones (
    id         TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    due        INTEGER NOT NULL,
    done_at    INTEGER
);
-- Saved schedules: the original plan ('baseline') and what-if variants ('scenario').
CREATE TABLE plans (
    id         TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind       TEXT NOT NULL,
    name       TEXT NOT NULL,
    data       TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE time_log (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    task_id    TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    start      INTEGER NOT NULL,
    stop       INTEGER
);
-- How often something was done in an hour. Hours are counted since 1970.
CREATE TABLE activity (
    hour  INTEGER NOT NULL,
    kind  TEXT NOT NULL,
    count INTEGER NOT NULL,
    PRIMARY KEY (hour, kind)
);
CREATE TABLE workflows (
    id         TEXT PRIMARY KEY,
    name       TEXT NOT NULL,
    is_on      INTEGER NOT NULL DEFAULT 1,
    data       TEXT NOT NULL,
    next_at    INTEGER,
    created_at INTEGER NOT NULL
);
CREATE TABLE runs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    workflow_id TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
    started_at  INTEGER NOT NULL,
    is_ok       INTEGER NOT NULL,
    log         TEXT NOT NULL
);
CREATE INDEX runs_by_workflow ON runs(workflow_id);
CREATE TABLE clips (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    at   INTEGER NOT NULL,
    text TEXT NOT NULL
);
CREATE TABLE widgets (
    id       TEXT PRIMARY KEY,
    name     TEXT NOT NULL,
    look     TEXT NOT NULL,
    sql      TEXT NOT NULL,
    position INTEGER NOT NULL
);
CREATE TABLE folders (path TEXT PRIMARY KEY, scanned_at INTEGER);
CREATE TABLE files (
    id       INTEGER PRIMARY KEY,
    folder   TEXT NOT NULL REFERENCES folders(path) ON DELETE CASCADE,
    path     TEXT NOT NULL UNIQUE,
    size     INTEGER NOT NULL,
    changed  INTEGER NOT NULL
);
CREATE INDEX files_by_folder ON files(folder);
-- Finds words in files without keeping a copy of the text.
CREATE VIRTUAL TABLE file_words USING fts5(path, content, content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER files_gone AFTER DELETE ON files BEGIN DELETE FROM file_words WHERE rowid = old.id; END;
-- Meaning of a note as numbers, made by an AI model.
CREATE TABLE vectors (
    note_id TEXT PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
    model   TEXT NOT NULL,
    edited  INTEGER NOT NULL,
    data    BLOB NOT NULL
);
", "
ALTER TABLE projects ADD COLUMN description TEXT NOT NULL DEFAULT '';
-- The history of copied texts, the bookmark and the search by meaning are gone.
DROP TABLE clips;
DROP TABLE vectors;
DELETE FROM settings WHERE key IN ('clipboard', 'clipToken', 'aiEmbedder', 'speechUrl');
", "
-- How to take back what was run in SQL. `item` tells which row it was.
CREATE TABLE undo (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    run  INTEGER NOT NULL,
    tbl  TEXT NOT NULL,
    kind TEXT NOT NULL,
    item TEXT NOT NULL,
    sql  TEXT NOT NULL
);
CREATE INDEX undo_by_run ON undo(run);
"];

/// The database, plus a folder with one subfolder of attached files per note.
///
/// Methods take the current time as `now`, which keeps them testable.
pub struct Store {
    pub(crate) conn: Connection,
    folder: PathBuf,
    files: PathBuf,
    /// For the workflows.
    pub(crate) happened: RefCell<Vec<Happened>>,
    pub(crate) depth: Cell<u8>,
}

impl Store {
    pub fn open(folder: &Path) -> Result<Self> {
        let files = folder.join("attachments");
        fs::create_dir_all(&files)?;
        let mut conn = Connection::open(folder.join("tasks.db"))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;

        let version: usize = conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))? as usize;
        if version > MIGRATIONS.len() {
            return fail("These notes were saved by a newer version of Task Manager.");
        }
        if (1..MIGRATIONS.len()).contains(&version) {
            // Older versions of the app cannot read what comes next, so there is a way back.
            let copy = folder.join(format!("tasks-version-{version}.backup.db"));
            if !copy.exists() {
                conn.execute("VACUUM INTO ?1", [copy.to_string_lossy()])?;
            }
        }
        for (index, sql) in MIGRATIONS.iter().enumerate().skip(version) {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", index as i64 + 1)?;
            tx.commit()?;
        }
        Ok(Self { conn, folder: folder.into(), files, happened: RefCell::default(), depth: Cell::new(0) })
    }

    // ---------------------------------------------------------------- notes

    /// Creates the note or replaces its content.
    pub fn save_note(&mut self, input: NoteInput, now: Millis) -> Result<Note> {
        check_id(&input.id)?;
        if input.title.chars().count() > MAX_TITLE {
            return fail(format!("A title can have up to {MAX_TITLE} characters."));
        }
        if input.body.len() > MAX_BLOCKS {
            return fail(format!("A note can have up to {MAX_BLOCKS} blocks."));
        }
        // A drawing is made of many numbers, so it may be longer.
        if input.body.iter().any(|b| b.text.len() > if b.is_written() { MAX_BLOCK_TEXT * 4 } else { MAX_ART })
            || input.body.iter().any(|b| b.is_written() && b.text.chars().count() > MAX_BLOCK_TEXT)
        {
            return fail(format!("One block can have up to {MAX_BLOCK_TEXT} characters."));
        }

        let before = self.load_notes("n.id = ?1", [&input.id])?.pop();
        let tx = self.conn.transaction()?;
        let group_id = match input.group_id.as_deref() {
            Some(gid) => tx
                .query_row("SELECT id FROM groups WHERE id = ?1", [gid], |row| row.get::<_, String>(0))
                .optional()?,
            None => None,
        };
        // A date that really changed must be able to notify again.
        tx.execute(
            "INSERT INTO notes (id, title, body, is_pinned, priority, deadline, reminder, group_id, created_at, edited_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)
             ON CONFLICT (id) DO UPDATE SET
                title = excluded.title, body = excluded.body, is_pinned = excluded.is_pinned,
                priority = excluded.priority, deadline = excluded.deadline, reminder = excluded.reminder,
                group_id = excluded.group_id,
                deadline_notified = deadline_notified AND deadline IS excluded.deadline,
                reminder_notified = reminder_notified AND reminder IS excluded.reminder,
                edited_at = excluded.edited_at",
            params![
                input.id,
                input.title.trim(),
                serde_json::to_string(&input.body)?,
                input.is_pinned,
                input.priority as i64,
                input.deadline,
                input.reminder,
                group_id,
                now
            ],
        )?;
        tx.execute("DELETE FROM note_tags WHERE note_id = ?1", [&input.id])?;
        for tag in &input.tag_ids {
            // Selecting from `tags` skips a tag that was deleted while the note was open.
            tx.execute(
                "INSERT OR IGNORE INTO note_tags (note_id, tag_id) SELECT ?1, id FROM tags WHERE id = ?2",
                [&input.id, tag],
            )?;
        }
        tx.commit()?;
        let note = self.note(&input.id)?;
        self.compare(before.as_ref(), &note, now)?;
        Ok(note)
    }

    /// What saving a note changed, for the workflows and the activity.
    fn compare(&self, before: Option<&Note>, note: &Note, now: Millis) -> Result<()> {
        let id = Some(note.id.as_str());
        let Some(before) = before else {
            self.tell(What::NoteCreated, id);
            return self.count("created", now);
        };
        let done = |note: &Note| note.body.iter().map(|block| block.checks().0).sum::<usize>();
        for _ in done(before)..done(note) {
            self.tell(What::TaskDone, id);
            self.count("done", now)?;
        }
        if before.tag_ids != note.tag_ids {
            for tag in self.tags()?.into_iter().filter(|tag| note.tag_ids.contains(&tag.id) && !before.tag_ids.contains(&tag.id)) {
                self.tell(What::TagAdded(tag.name), id);
            }
        }
        if before.title != note.title || before.body != note.body {
            self.tell(What::NoteChanged, id);
            self.count("edited", now)?;
        }
        Ok(())
    }

    pub fn note(&self, id: &str) -> Result<Note> {
        match self.load_notes("n.id = ?1", [id])?.pop() {
            Some(note) => Ok(note),
            None => fail("This note no longer exists."),
        }
    }

    /// Notes outside the trash. Pinned ones always come first.
    pub fn search(&self, query: &Query) -> Result<Vec<Note>> {
        // Filtered here and not in SQL, because LIKE ignores case for ASCII letters only.
        let keywords = query.keywords.trim().to_lowercase();
        let mut notes = self.load_notes("n.is_deleted = 0", [])?;
        notes.retain(|note| {
            (query.tag_ids.is_empty() || note.tag_ids.iter().any(|id| query.tag_ids.contains(id)))
                && query.group_id.as_ref().is_none_or(|gid| note.group_id.as_ref() == Some(gid))
                && (!query.ungrouped_only || note.group_id.is_none())
                && query.priority.is_none_or(|p| note.priority == p)
                && (!query.deadline_none || note.deadline.is_none())
                && ((query.deadline_from.is_none() && query.deadline_to.is_none())
                    || note.deadline.is_some_and(|d| {
                        query.deadline_from.is_none_or(|from| d >= from)
                            && query.deadline_to.is_none_or(|to| d < to)
                    }))
                && (keywords.is_empty()
                    || note.matches(&keywords))
        });
        notes.sort_by(|a, b| compare(a, b, query));
        Ok(notes)
    }

    pub fn trash(&self) -> Result<Vec<Note>> {
        let mut notes = self.load_notes("n.is_deleted = 1", [])?;
        notes.sort_by_key(|note| Reverse(note.edited_at));
        Ok(notes)
    }

    pub fn set_pinned(&self, id: &str, pinned: bool, now: Millis) -> Result<()> {
        self.update_note("is_pinned = ?2, edited_at = ?3", params![id, pinned, now])
    }

    /// Checks or unchecks one task without opening the note.
    pub fn set_task_checked(&self, id: &str, index: usize, checked: bool, now: Millis) -> Result<()> {
        let before = self.note(id)?;
        let mut note = before.clone();
        match note.body.get_mut(index) {
            Some(block) => block.checked = checked,
            None => return fail("This task no longer exists."),
        }
        self.update_note("body = ?2, edited_at = ?3", params![id, serde_json::to_string(&note.body)?, now])?;
        self.compare(Some(&before), &note, now)
    }

    pub fn move_to_trash(&self, id: &str, now: Millis) -> Result<()> {
        self.update_note("is_deleted = 1, edited_at = ?2", params![id, now])
    }

    pub fn restore(&self, id: &str, now: Millis) -> Result<()> {
        self.update_note("is_deleted = 0, edited_at = ?2", params![id, now])
    }

    /// Only works on notes in the trash. Removes the attached files as well.
    pub fn delete_permanently(&self, id: &str) -> Result<()> {
        check_id(id)?;
        if self.conn.execute("DELETE FROM notes WHERE id = ?1 AND is_deleted = 1", [id])? == 0 {
            return fail("This note is not in the trash.");
        }
        // The note is gone either way. A file that is still open elsewhere must not turn that into an error.
        let _ = fs::remove_dir_all(self.files.join(id));
        Ok(())
    }

    pub fn empty_trash(&self) -> Result<()> {
        self.trash()?.iter().try_for_each(|note| self.delete_permanently(&note.id))
    }

    /// The same change for several notes: all of them or, after an error, none.
    pub fn each<T: AsRef<str>>(&mut self, ids: &[T], mut change: impl FnMut(&mut Self, &str) -> Result<()>) -> Result<()> {
        self.conn.execute_batch("SAVEPOINT each")?;
        let result = ids.iter().try_for_each(|id| change(self, id.as_ref()));
        self.conn.execute_batch(if result.is_ok() { "RELEASE each" } else { "ROLLBACK TO each; RELEASE each" })?;
        result
    }

    pub(crate) fn update_note(&self, set: &str, values: impl rusqlite::Params) -> Result<()> {
        match self.conn.execute(&format!("UPDATE notes SET {set} WHERE id = ?1"), values)? {
            0 => fail("This note no longer exists."),
            _ => Ok(()),
        }
    }

    pub(crate) fn load_notes(&self, condition: &str, values: impl rusqlite::Params) -> Result<Vec<Note>> {
        let mut tags = self.grouped("SELECT note_id, tag_id FROM note_tags ORDER BY rowid", |row| row.get(1))?;
        let mut files = self.grouped("SELECT note_id, id, name, size FROM attachments ORDER BY rowid", |row| {
            Ok(Attachment { id: row.get(1)?, name: row.get(2)?, size: row.get(3)? })
        })?;

        let mut statement = self.conn.prepare(&format!(
            "SELECT id, title, body, is_pinned, priority, deadline, reminder, is_deleted, created_at, edited_at, group_id
             FROM notes n WHERE {condition}"
        ))?;
        let mut rows = statement.query(values)?;
        let mut notes = Vec::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            notes.push(Note {
                title: row.get(1)?,
                body: serde_json::from_str::<Vec<Block>>(&row.get::<_, String>(2)?)?,
                is_pinned: row.get(3)?,
                priority: Priority::from_level(row.get(4)?),
                deadline: row.get(5)?,
                reminder: row.get(6)?,
                is_deleted: row.get(7)?,
                created_at: row.get(8)?,
                edited_at: row.get(9)?,
                group_id: row.get(10)?,
                tag_ids: tags.remove(&id).unwrap_or_default(),
                attachments: files.remove(&id).unwrap_or_default(),
                id,
            });
        }
        Ok(notes)
    }

    /// Rows grouped by the note id in their first column.
    fn grouped<T>(
        &self,
        sql: &str,
        read: impl Fn(&Row) -> rusqlite::Result<T>,
    ) -> Result<HashMap<String, Vec<T>>> {
        let mut statement = self.conn.prepare(sql)?;
        let mut rows = statement.query([])?;
        let mut groups: HashMap<String, Vec<T>> = HashMap::new();
        while let Some(row) = rows.next()? {
            groups.entry(row.get(0)?).or_default().push(read(row)?);
        }
        Ok(groups)
    }

    // ----------------------------------------------------------------- tags

    pub fn tags(&self) -> Result<Vec<Tag>> {
        let mut statement = self.conn.prepare(
            "SELECT t.id, t.name, t.color,
                (SELECT count(*) FROM note_tags nt JOIN notes n ON n.id = nt.note_id
                 WHERE nt.tag_id = t.id AND n.is_deleted = 0)
                + (SELECT count(*) FROM group_tags gt WHERE gt.tag_id = t.id)
             FROM tags t",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(Tag { id: row.get(0)?, name: row.get(1)?, color: row.get(2)?, note_count: row.get(3)? })
        })?;
        let mut tags = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        tags.sort_by_key(|tag| tag.name.to_lowercase());
        Ok(tags)
    }

    /// Creates a tag when `id` is `None`. Returns the id.
    pub fn save_tag(&self, id: Option<String>, name: &str, color: &str) -> Result<String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > MAX_TAG_NAME {
            return fail(format!("A tag name needs 1 to {MAX_TAG_NAME} characters."));
        }
        if color.len() != 7 || !color.starts_with('#') || !color[1..].bytes().all(|b| b.is_ascii_hexdigit()) {
            return fail("The color must look like #2F6B57.");
        }
        let is_taken = |tag: &Tag| tag.name.to_lowercase() == name.to_lowercase() && Some(&tag.id) != id.as_ref();
        if self.tags()?.iter().any(is_taken) {
            return fail("A tag with this name already exists.");
        }

        match id {
            Some(id) => {
                if self.conn.execute("UPDATE tags SET name = ?2, color = ?3 WHERE id = ?1", [&id, name, color])? == 0 {
                    return fail("This tag no longer exists.");
                }
                Ok(id)
            }
            None => {
                let id = Uuid::new_v4().to_string();
                self.conn.execute("INSERT INTO tags (id, name, color) VALUES (?1, ?2, ?3)", [&id, name, color])?;
                Ok(id)
            }
        }
    }

    /// Also takes the tag off all notes.
    pub fn delete_tag(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM tags WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn set_note_tags(&mut self, note_id: &str, tag_ids: Vec<String>) -> Result<()> {
        self.note(note_id)?;
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM note_tags WHERE note_id = ?1", [note_id])?;
        for tag_id in &tag_ids {
            tx.execute(
                "INSERT OR IGNORE INTO note_tags (note_id, tag_id) SELECT ?1, id FROM tags WHERE id = ?2",
                [note_id, tag_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn toggle_tag_note(&self, tag_id: &str, note_id: &str, active: bool) -> Result<()> {
        if active {
            let added = self.conn.execute(
                "INSERT OR IGNORE INTO note_tags (note_id, tag_id)
                 SELECT n.id, t.id FROM notes n, tags t WHERE n.id = ?1 AND t.id = ?2",
                [note_id, tag_id],
            )?;
            if added > 0 {
                let name = self.conn.query_row("SELECT name FROM tags WHERE id = ?1", [tag_id], |row| row.get(0))?;
                self.tell(What::TagAdded(name), Some(note_id));
            }
        } else {
            self.conn.execute("DELETE FROM note_tags WHERE note_id = ?1 AND tag_id = ?2", [note_id, tag_id])?;
        }
        Ok(())
    }

    pub fn toggle_tag_group(&self, tag_id: &str, group_id: &str, active: bool) -> Result<()> {
        if active {
            self.conn.execute(
                "INSERT OR IGNORE INTO group_tags (group_id, tag_id)
                 SELECT g.id, t.id FROM groups g, tags t WHERE g.id = ?1 AND t.id = ?2",
                [group_id, tag_id],
            )?;
        } else {
            self.conn.execute("DELETE FROM group_tags WHERE group_id = ?1 AND tag_id = ?2", [group_id, tag_id])?;
        }
        Ok(())
    }

    // ---------------------------------------------------------------- groups

    pub fn groups(&self) -> Result<Vec<Group>> {
        let mut tags = self.grouped("SELECT group_id, tag_id FROM group_tags ORDER BY rowid", |row| row.get(1))?;
        let mut statement = self.conn.prepare(
            "SELECT g.id, g.name, g.created_at, g.edited_at,
                (SELECT count(*) FROM notes n WHERE n.group_id = g.id AND n.is_deleted = 0)
             FROM groups g
             ORDER BY g.edited_at DESC, g.id ASC",
        )?;
        let rows = statement.query_map([], |row| {
            let id: String = row.get(0)?;
            Ok(Group {
                name: row.get(1)?,
                created_at: row.get(2)?,
                edited_at: row.get(3)?,
                note_count: row.get(4)?,
                tag_ids: tags.remove(&id).unwrap_or_default(),
                id,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The last edited notes of every group, as a line of text each, by the id of the group.
    pub fn group_previews(&self, per_group: usize) -> Result<HashMap<String, Vec<String>>> {
        let mut notes = self.load_notes("n.is_deleted = 0 AND n.group_id IS NOT NULL", [])?;
        notes.sort_by_key(|note| Reverse(note.edited_at));
        let mut previews: HashMap<String, Vec<String>> = HashMap::new();
        for note in notes {
            let lines = previews.entry(note.group_id.clone().unwrap_or_default()).or_default();
            if lines.len() < per_group {
                lines.push(note.label());
            }
        }
        Ok(previews)
    }

    pub fn group(&self, id: &str) -> Result<Group> {
        self.groups()?.into_iter().find(|g| g.id == id).ok_or_else(|| crate::Error("This group no longer exists.".into()))
    }

    pub fn save_group(&mut self, id: Option<String>, name: &str, tag_ids: Vec<String>, now: Millis) -> Result<Group> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > MAX_GROUP_NAME {
            return fail(format!("A group name needs 1 to {MAX_GROUP_NAME} characters."));
        }
        let tx = self.conn.transaction()?;
        let group_id = match id {
            Some(id) => {
                if tx.execute("UPDATE groups SET name = ?2, edited_at = ?3 WHERE id = ?1", params![id, name, now])? == 0 {
                    return fail("This group no longer exists.");
                }
                id
            }
            None => {
                let id = Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO groups (id, name, created_at, edited_at) VALUES (?1, ?2, ?3, ?3)",
                    params![id, name, now],
                )?;
                id
            }
        };
        tx.execute("DELETE FROM group_tags WHERE group_id = ?1", [&group_id])?;
        for tag_id in &tag_ids {
            tx.execute(
                "INSERT OR IGNORE INTO group_tags (group_id, tag_id) SELECT ?1, id FROM tags WHERE id = ?2",
                [&group_id, tag_id],
            )?;
        }
        tx.commit()?;
        self.group(&group_id)
    }

    pub fn delete_group(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM groups WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn set_note_group(&self, note_id: &str, group_id: Option<&str>, now: Millis) -> Result<()> {
        if let Some(gid) = group_id {
            self.group(gid)?;
        }
        self.update_note("group_id = ?2, edited_at = ?3", params![note_id, group_id, now])
    }

    pub fn set_group_tags(&mut self, group_id: &str, tag_ids: Vec<String>) -> Result<()> {
        self.group(group_id)?;
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM group_tags WHERE group_id = ?1", [group_id])?;
        for tag_id in &tag_ids {
            tx.execute(
                "INSERT OR IGNORE INTO group_tags (group_id, tag_id) SELECT ?1, id FROM tags WHERE id = ?2",
                [group_id, tag_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // ---------------------------------------------------------- attachments

    /// Where to copy a new file of a note. Call `add_attachment` once it is there.
    ///
    /// Two steps, so that the store is not locked while a large file is being copied.
    /// Where all data is.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn new_attachment_path(&self, note_id: &str, name: &str) -> Result<PathBuf> {
        self.note(note_id)?;
        check_id(note_id)?;
        let folder = self.files.join(note_id);
        fs::create_dir_all(&folder)?;
        Ok(folder.join(format!("{}-{}", Uuid::new_v4(), safe_file_name(name))))
    }

    pub fn add_attachment(&self, note_id: &str, name: &str, path: &Path) -> Result<()> {
        let size = fs::metadata(path)?.len() as i64;
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        self.conn.execute(
            "INSERT INTO attachments (id, note_id, name, file, size) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![Uuid::new_v4().to_string(), note_id, name, file, size],
        )?;
        Ok(())
    }

    pub fn attachment_path(&self, id: &str) -> Result<PathBuf> {
        let found = self
            .conn
            .query_row("SELECT note_id, file FROM attachments WHERE id = ?1", [id], |row| {
                Ok(self.files.join(row.get::<_, String>(0)?).join(row.get::<_, String>(1)?))
            })
            .optional()?;
        match found {
            Some(path) => Ok(path),
            None => fail("This file no longer exists."),
        }
    }

    pub fn delete_attachment(&self, id: &str) -> Result<()> {
        let path = self.attachment_path(id)?;
        if path.exists() {
            fs::remove_file(path)?;
        }
        self.conn.execute("DELETE FROM attachments WHERE id = ?1", [id])?;
        Ok(())
    }

    // -------------------------------------------------------- notifications

    /// When `claim_due` will find something next. Lets the app sleep until then.
    pub fn next_due(&self) -> Result<Option<Millis>> {
        let sql = "SELECT min(due) FROM (
                SELECT reminder AS due FROM notes WHERE reminder_notified = 0 AND is_deleted = 0
                UNION ALL
                SELECT deadline FROM notes WHERE deadline_notified = 0 AND is_deleted = 0)";
        Ok(self.conn.query_row(sql, [], |row| row.get(0))?)
    }

    /// Gives back memory that only makes later queries faster.
    pub fn release_memory(&self) {
        let _ = self.conn.execute_batch("PRAGMA shrink_memory");
    }

    /// Turns every reminder and deadline that is due into a notification, exactly once.
    ///
    /// Marking and storing happen in one transaction. If the app dies in between, neither
    /// happened, and the next run finds the note again.
    pub fn claim_due(&mut self, now: Millis) -> Result<Vec<Notification>> {
        let tx = self.conn.transaction()?;
        let mut created = Vec::new();
        for (kind, name) in [(NotificationKind::Reminder, "reminder"), (NotificationKind::Deadline, "deadline")] {
            let due = tx
                .prepare(&format!(
                    "UPDATE notes SET {name}_notified = 1
                     WHERE {name} <= ?1 AND {name}_notified = 0 AND is_deleted = 0
                     RETURNING id, title"
                ))?
                .query_map([now], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(String, String)>>>()?;

            for (note_id, note_title) in due {
                let note_title = if note_title.is_empty() { "Untitled".into() } else { note_title };
                let (title, body) = match kind {
                    NotificationKind::Reminder => ("Reminder", note_title),
                    NotificationKind::Deadline => {
                        ("Deadline passed", format!("The deadline for \"{note_title}\" has passed."))
                    }
                };
                tx.execute(
                    "INSERT INTO notifications (kind, title, body, note_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![name, title, body, note_id, now],
                )?;
                created.push(Notification {
                    id: tx.last_insert_rowid(),
                    kind,
                    title: title.into(),
                    body,
                    note_id: Some(note_id),
                    is_read: false,
                    created_at: now,
                });
            }
        }
        tx.commit()?;
        for due in created.iter().filter(|due| due.kind == NotificationKind::Reminder) {
            self.tell(What::ReminderDue, due.note_id.as_deref());
        }
        Ok(created)
    }

    pub fn notifications(&self) -> Result<Vec<Notification>> {
        let mut statement = self.conn.prepare(
            "SELECT id, kind, title, body, note_id, is_read, created_at FROM notifications ORDER BY id DESC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(Notification {
                id: row.get(0)?,
                kind: match row.get::<_, String>(1)?.as_str() {
                    "deadline" => NotificationKind::Deadline,
                    _ => NotificationKind::Reminder,
                },
                title: row.get(2)?,
                body: row.get(3)?,
                note_id: row.get(4)?,
                is_read: row.get(5)?,
                created_at: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Marks one notification as read, or all of them.
    pub fn mark_read(&self, id: Option<i64>) -> Result<()> {
        self.conn.execute("UPDATE notifications SET is_read = 1 WHERE ?1 IS NULL OR id = ?1", [id])?;
        Ok(())
    }

    pub fn delete_notification(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM notifications WHERE id = ?1", [id])?;
        Ok(())
    }

    // ------------------------------------------------------------- settings

    pub fn settings(&self) -> Result<HashMap<String, String>> {
        let mut statement = self.conn.prepare("SELECT key, value FROM settings")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }
}

/// Ids also name folders, so they must not be able to point somewhere else.
pub(crate) fn check_id(id: &str) -> Result<()> {
    let is_valid = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    if id.is_empty() || id.len() > 64 || !id.bytes().all(is_valid) {
        return fail("Invalid note id.");
    }
    Ok(())
}

/// Keeps letters of any language, but nothing that has a meaning in Windows paths.
/// Keeps the end of a long name, because that is where the extension is.
fn safe_file_name(name: &str) -> String {
    let clean: Vec<char> =
        name.chars().map(|c| if c.is_alphanumeric() || "._ -".contains(c) { c } else { '_' }).collect();
    let tail: String = clean[clean.len().saturating_sub(100)..].iter().collect();
    match tail.trim_end_matches(['.', ' ']) {
        "" => "file".into(),
        name => name.into(),
    }
}

fn compare(a: &Note, b: &Note, query: &Query) -> Ordering {
    let directed = |order: Ordering| if query.ascending { order } else { order.reverse() };
    let by_field = match query.sort_by {
        SortField::Title => directed(a.title.to_lowercase().cmp(&b.title.to_lowercase())),
        SortField::CreatedAt => directed(a.created_at.cmp(&b.created_at)),
        SortField::EditedAt => directed(a.edited_at.cmp(&b.edited_at)),
        SortField::Priority => directed(a.priority.cmp(&b.priority)),
        // Notes without a deadline come last in both directions.
        SortField::Deadline => match (a.deadline, b.deadline) {
            (Some(a), Some(b)) => directed(a.cmp(&b)),
            (a, b) => b.is_some().cmp(&a.is_some()),
        },
    };
    b.is_pinned.cmp(&a.is_pinned).then(by_field).then_with(|| b.edited_at.cmp(&a.edited_at)).then_with(|| a.id.cmp(&b.id))
}
