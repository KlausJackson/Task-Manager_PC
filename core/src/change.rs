//! Changes in SQL, as an AI chat bot writes them: all of it or nothing, and every run can be undone.

use std::fmt::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::functions::FunctionFlags;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::{params, Connection, OpenFlags};
use uuid::Uuid;

use crate::data::read_table;
use crate::store::check_id;
use crate::{blocks, fail, Block, Millis, Result, Store, Table};

/// What may be changed. Workflows can start programs and settings hold passwords, so they are left out.
const OPEN: [&str; 13] = ["notes", "groups", "tags", "note_tags", "group_tags", "links", "topics", "sources", "projects", "project_items", "tasks", "milestones", "time_log"];
/// These follow when something else is removed.
const FOLLOWING: [&str; 3] = ["attachments", "notifications", "plans"];
const LONGEST: Duration = Duration::from_secs(20);
const KEPT_RUNS: i64 = 20;

/// Something that was run and can be undone.
#[derive(Clone, Debug, PartialEq)]
pub struct Ran {
    pub at: Millis,
    /// "2 notes added, 5 tasks changed"
    pub what: String,
}

/// Functions that make it easy to write a note.
pub(crate) fn add_functions(conn: &Connection) -> Result<()> {
    let pure = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    let wrong = |error: serde_json::Error| rusqlite::Error::UserFunctionError(error.into());
    conn.create_scalar_function("markdown", 1, pure, move |values| serde_json::to_string(&blocks(&values.get::<String>(0)?)).map_err(wrong))?;
    conn.create_scalar_function("add_markdown", 2, pure, move |values| {
        let mut all: Vec<Block> = serde_json::from_str(&values.get::<String>(0)?).map_err(wrong)?;
        all.extend(blocks(&values.get::<String>(1)?));
        serde_json::to_string(&all).map_err(wrong)
    })?;
    conn.create_scalar_function("new_id", 0, FunctionFlags::SQLITE_UTF8, |_| Ok(Uuid::new_v4().to_string()))?;
    conn.create_scalar_function("now_ms", 0, FunctionFlags::SQLITE_UTF8, |_| Ok(std::time::UNIX_EPOCH.elapsed().map_or(0, |time| time.as_millis() as i64)))?;
    Ok(())
}

/// Chat bots put words around what they write. Only what is in their code blocks counts, if there are any.
fn without_words(text: &str) -> String {
    if !text.lines().any(|line| line.trim_start().starts_with("```")) {
        return text.into();
    }
    let (mut code, mut is_inside) = (String::new(), false);
    for line in text.lines() {
        // The text of a note may have code blocks of its own.
        if line.trim_start().starts_with("```") && !(is_inside && cut(&code).1) {
            is_inside = !is_inside;
            code += "\n";
        } else if is_inside {
            code += line;
            code.push('\n');
        }
    }
    code
}

/// Cuts at every semicolon that is not in a text or a comment. Also tells whether a text has no end.
fn cut(sql: &str) -> (Vec<&str>, bool) {
    let bytes = sql.as_bytes();
    let (mut all, mut start, mut at, mut is_open) = (Vec::new(), 0, 0, false);
    while at < bytes.len() {
        let rest = &sql.as_bytes()[at..];
        let find = |end: &[u8], skip: usize| rest[skip..].windows(end.len()).position(|part| part == end).map(|found| skip + found + end.len());
        let past = |end: &[u8], skip: usize| find(end, skip).unwrap_or(rest.len());
        at += match bytes[at] {
            quote @ (b'\'' | b'"' | b'`') => {
                is_open = find(&[quote], 1).is_none();
                past(&[quote], 1)
            }
            b'[' => past(b"]", 1),
            b'-' if rest.starts_with(b"--") => past(b"\n", 2),
            b'/' if rest.starts_with(b"/*") => past(b"*/", 2),
            b';' => {
                all.push(&sql[start..at]);
                start = at + 1;
                1
            }
            _ => 1,
        };
    }
    all.push(&sql[start..]);
    (all, is_open)
}

/// The first word, without the comments before it.
fn first_word(mut sql: &str) -> String {
    loop {
        sql = sql.trim_start();
        let end = if sql.starts_with("--") { "\n" } else if sql.starts_with("/*") { "*/" } else { break };
        sql = sql.split_once(end).map_or("", |(_, rest)| rest);
    }
    sql.chars().take_while(|letter| letter.is_alphanumeric()).collect::<String>().to_uppercase()
}

/// The commands in a text. Beginning and end of a transaction are left out, since everything is in one already.
pub(crate) fn commands(text: &str) -> Result<Vec<String>> {
    let text = without_words(text);
    let mut all = Vec::new();
    for command in cut(&text).0 {
        match first_word(command).as_str() {
            "" if command.trim().is_empty() || command.trim_start().starts_with(['-', '/']) => {}
            "BEGIN" | "COMMIT" | "END" => {}
            "SELECT" | "WITH" | "VALUES" | "EXPLAIN" | "INSERT" | "UPDATE" | "DELETE" | "REPLACE" => all.push(command.trim().to_owned()),
            "PRAGMA" | "ALTER" | "DROP" | "ATTACH" | "VACUUM" => return fail("Only what is in the tables can be changed here, not the tables themselves."),
            _ => return fail("This is not SQL. Send the chat bot the text of \"Copy the description for an AI\" together with your wish, and paste its answer here."),
        }
    }
    if all.is_empty() { fail("There is nothing to run.") } else { Ok(all) }
}

/// Whether this only reads, so that it does not need the way of [`Store::run`].
pub fn is_question(folder: &Path, text: &str) -> bool {
    let Ok(commands) = commands(text) else { return true };
    let is_reading = || -> Result<bool> {
        let conn = Connection::open_with_flags(folder.join("tasks.db"), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        add_functions(&conn)?;
        let is_reading = conn.prepare(&commands[0])?.readonly();
        Ok(is_reading)
    };
    // What is wrong is told either way.
    commands.len() == 1 && is_reading().unwrap_or(true)
}

fn may(context: AuthContext) -> Authorization {
    // Only the triggers of this module speak through another.
    let is_following = context.accessor.is_some();
    let is_open = |table: &str| is_following || OPEN.contains(&table);
    let is_fine = match context.action {
        AuthAction::Select | AuthAction::Recursive => true,
        AuthAction::Read { table_name, .. } => is_following || table_name != "settings",
        AuthAction::Function { function_name } => function_name != "load_extension",
        // What goes with a removed note or project asks under the same name as a command.
        AuthAction::Delete { table_name: "attachments" | "plans" } | AuthAction::Update { table_name: "notifications", column_name: "note_id" } => true,
        AuthAction::Insert { table_name } | AuthAction::Update { table_name, .. } | AuthAction::Delete { table_name } => is_open(table_name),
        _ => false,
    };
    if is_fine { Authorization::Allow } else { Authorization::Deny }
}

/// Triggers that write down how to take back every change.
fn watch(conn: &Connection, run: Millis) -> Result<String> {
    let mut sql = String::new();
    for table in OPEN.iter().chain(&FOLLOWING) {
        let mut query = conn.prepare("SELECT name, pk FROM pragma_table_info(?1)")?;
        let columns: Vec<(String, bool)> = query.query_map([table], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? > 0)))?.collect::<rusqlite::Result<_>>()?;
        let has_key = columns.iter().any(|(_, is_key)| *is_key);
        let names: Vec<&String> = columns.iter().map(|(name, _)| name).collect();
        let keys: Vec<&String> = columns.iter().filter(|(_, is_key)| *is_key || !has_key).map(|(name, _)| name).collect();
        // SQL that writes SQL: `"id" IS 'x' AND …`
        let equal = |names: &[&String], side: &str, between: &str, is: &str| names.iter().map(|name| format!("'\"{name}\" {is} ' || quote({side}.\"{name}\")")).collect::<Vec<_>>().join(&format!(" || '{between}' || "));
        let same = |side: &str| equal(&keys, side, " AND ", "IS");
        let item = |side: &str| keys.iter().map(|name| format!("quote({side}.\"{name}\")")).collect::<Vec<_>>().join(" || ',' || ");
        // What somebody did with it since then is not thrown away.
        let unless = match *table {
            "notes" => "' AND edited_at IS ' || new.edited_at || ' AND NOT EXISTS (SELECT 1 FROM attachments WHERE note_id = notes.id); UPDATE notes SET is_deleted = 1 WHERE ' || ".to_owned() + &same("new"),
            "projects" => "' AND NOT EXISTS (SELECT 1 FROM tasks WHERE project_id = projects.id AND note_id IS NULL) AND NOT EXISTS (SELECT 1 FROM time_log WHERE project_id = projects.id)'".into(),
            _ => "''".into(),
        };
        let mut trigger = |kind: &str, side: &str, undo: String| {
            let _ = writeln!(sql, "CREATE TEMP TRIGGER undo_{table}_{kind} AFTER {kind} ON main.{table} BEGIN INSERT INTO undo (run, tbl, kind, item, sql) VALUES ({run}, '{table}', '{kind}', {}, {undo}); END;", item(side));
        };
        trigger("INSERT", "new", format!("'DELETE FROM {table} WHERE ' || {} || {unless}", same("new")));
        // Only what still is the way the run left it goes back.
        let back: String = names.iter().filter(|name| !keys.contains(name)).map(|name| {
            format!(" || iif(old.\"{name}\" IS new.\"{name}\", '', ', \"{name}\" = CASE WHEN \"{name}\" IS ' || quote(new.\"{name}\") || ' THEN ' || quote(old.\"{name}\") || ' ELSE \"{name}\" END')")
        }).collect();
        trigger("UPDATE", "new", format!("'UPDATE {table} SET ' || {}{back} || ' WHERE ' || {}", equal(&keys, "old", ", ", "="), same("new")));
        let list = names.iter().map(|name| format!("\"{name}\"")).collect::<Vec<_>>().join(", ");
        let values = names.iter().map(|name| format!("quote(old.\"{name}\")")).collect::<Vec<_>>().join(" || ', ' || ");
        trigger("DELETE", "old", format!("'INSERT OR IGNORE INTO {table} ({list}) VALUES (' || {values} || ')'"));
    }
    // Their files would stay behind, and REPLACE would lose what belongs to a note.
    sql += "CREATE TEMP TRIGGER keep_notes BEFORE DELETE ON main.notes BEGIN SELECT RAISE(ABORT, 'Notes are not removed here. Set is_deleted = 1 to move one to the trash, and use ON CONFLICT … DO UPDATE instead of REPLACE.'); END;";
    Ok(sql)
}

fn unwatch() -> String {
    let all = OPEN.iter().chain(&FOLLOWING).flat_map(|table| ["INSERT", "UPDATE", "DELETE"].map(|kind| format!("DROP TRIGGER temp.undo_{table}_{kind};")));
    all.collect::<String>() + "DROP TRIGGER temp.keep_notes;"
}

impl Store {
    /// Does everything between a beginning and an end that takes it all back if something goes wrong.
    fn all_or_nothing<T>(&self, job: impl FnOnce() -> Result<T>) -> Result<T> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let result = job().and_then(|done| Ok(self.conn.execute_batch("COMMIT").map(|()| done)?));
        if result.is_err() && !self.conn.is_autocommit() {
            self.conn.execute_batch("ROLLBACK")?;
        }
        result
    }

    /// Runs SQL that may change notes, tasks and the like. Gives back what the last question in it found.
    pub fn run(&mut self, text: &str, now: Millis) -> Result<Option<Table>> {
        let commands = commands(text)?;
        add_functions(&self.conn)?;
        let result = self.all_or_nothing(|| {
            let last: Option<Millis> = self.conn.query_row("SELECT max(run) FROM undo", [], |row| row.get(0))?;
            let run = now.max(last.unwrap_or(0) + 1);
            self.conn.execute_batch(&watch(&self.conn, run)?)?;
            // So that REPLACE cannot get past the triggers.
            self.conn.pragma_update(None, "recursive_triggers", true)?;
            let start = Instant::now();
            self.conn.progress_handler(10_000, Some(move || start.elapsed() > LONGEST))?;
            self.conn.authorizer(Some(may))?;
            let result = self.run_all(&commands);
            // Before anything else, because taking it all back would be refused as well.
            self.conn.authorizer(None::<fn(AuthContext) -> Authorization>)?;
            self.conn.progress_handler(0, None::<fn() -> bool>)?;
            let table = result?;
            self.conn.execute_batch(&unwatch())?;
            self.check_all().map_err(|error| crate::Error(format!("Nothing was changed. {}", error.0)))?;
            self.conn.execute("DELETE FROM undo WHERE run NOT IN (SELECT DISTINCT run FROM undo ORDER BY run DESC LIMIT ?1)", [KEPT_RUNS])?;
            Ok(table)
        });
        self.conn.pragma_update(None, "recursive_triggers", false)?;
        result
    }

    fn run_all(&self, commands: &[String]) -> Result<Option<Table>> {
        let mut table = None;
        for (index, command) in commands.iter().enumerate() {
            let one = || -> Result<Option<Table>> {
                let mut query = self.conn.prepare(command)?;
                if query.column_count() > 0 {
                    return Ok(Some(read_table(&mut query, true)?));
                }
                query.execute([])?;
                Ok(None)
            };
            match one() {
                Ok(found) => table = found.or(table),
                Err(error) => {
                    let (text, start) = (explain(&error.0), command.split_whitespace().take(8).collect::<Vec<_>>().join(" "));
                    return fail(format!("Nothing was changed. Command {} of {} did not work: {text}\n{start} …", index + 1, commands.len()));
                }
            }
        }
        Ok(table)
    }

    /// Reads everything the way the app does, so that nothing gets in that it could not show.
    fn check_all(&self) -> Result<()> {
        let is_there = |sql: &str| -> Result<bool> { Ok(self.conn.query_row(&format!("SELECT EXISTS ({sql})"), [], |row| row.get(0))?) };
        for table in ["notes", "groups", "tags", "topics", "sources", "projects", "tasks", "milestones"] {
            if is_there(&format!("SELECT 1 FROM {table} WHERE id IS NULL"))? {
                return fail(format!("Something in \"{table}\" has no id. Use new_id()."));
            }
            let mut query = self.conn.prepare(&format!("SELECT id FROM {table}"))?;
            for id in query.query_map([], |row| row.get::<_, String>(0))? {
                let id = id?;
                check_id(&id).map_err(|_| crate::Error(format!("\"{id}\" cannot be an id. Use new_id(), or letters, digits, - and _.")))?;
            }
        }
        // Times in seconds would be in 1970.
        let is_seconds = |column: &str| format!("{column} BETWEEN 100000000 AND 100000000000");
        for (table, columns) in [("notes", &["created_at", "edited_at", "deadline", "reminder"][..]), ("tasks", &["created_at", "done_at"])] {
            for column in columns {
                if is_there(&format!("SELECT 1 FROM {table} WHERE {}", is_seconds(column)))? {
                    return fail(format!("{table}.{column} has to be in milliseconds, not seconds."));
                }
            }
        }
        if is_there("SELECT 1 FROM projects WHERE abs(start) > 1000000 OR abs(deadline) > 1000000 UNION ALL SELECT 1 FROM tasks WHERE abs(deadline) > 1000000 UNION ALL SELECT 1 FROM milestones WHERE abs(due) > 1000000")? {
            return fail("The days of projects, tasks and milestones are counted since 1970, not in milliseconds.");
        }
        self.load_notes("1", []).map_err(|error| crate::Error(format!("A note cannot be read then. Its body has to come from markdown('…'). {}", error.0)))?;
        (self.tags()?, self.groups()?, self.topics()?, self.sources(None)?);
        for project in self.projects()? {
            (self.milestones(&project.id)?, self.plans(&project.id)?);
        }
        for task in self.tasks(None)? {
            if !task.needs.is_empty() && self.leads_to(&task.needs, &task.id)? {
                return fail("Tasks would wait for each other.");
            }
        }
        Ok(())
    }

    /// The last run that was not undone.
    pub fn last_run(&self) -> Result<Option<Ran>> {
        let mut query = self.conn.prepare(
            "SELECT run, tbl, kind, count(DISTINCT item) FROM undo u WHERE run = (SELECT max(run) FROM undo)
             AND NOT (kind = 'UPDATE' AND EXISTS (SELECT 1 FROM undo o WHERE o.run = u.run AND o.tbl = u.tbl AND o.kind = 'INSERT' AND o.item = u.item))
             GROUP BY tbl, kind ORDER BY min(id)",
        )?;
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?;
        let rows: Vec<(Millis, String, String, i64)> = rows.collect::<rusqlite::Result<_>>()?;
        let Some(at) = rows.first().map(|row| row.0) else { return Ok(None) };
        let say = |(_, table, kind, count): &(Millis, String, String, i64)| {
            let one = match table.as_str() {
                "time_log" => "time entry",
                "note_tags" | "group_tags" | "project_items" => return None,
                table => table.trim_end_matches('s'),
            };
            let name = match (count, one) {
                (1, one) => one.to_owned(),
                (_, "time entry") => "time entries".into(),
                (_, one) => format!("{one}s"),
            };
            let done = match kind.as_str() {
                "INSERT" => "added",
                "UPDATE" => "changed",
                _ => "removed",
            };
            Some(format!("{count} {name} {done}"))
        };
        let what: Vec<String> = rows.iter().filter_map(say).collect();
        Ok(Some(Ran { at, what: if what.is_empty() { "tags or projects of notes changed".into() } else { what.join(", ") } }))
    }

    /// Takes the last run back. What was changed since then stays.
    pub fn undo_run(&mut self) -> Result<()> {
        self.all_or_nothing(|| {
            // Rows come back in any order, so they are only compared at the end.
            self.conn.pragma_update(None, "defer_foreign_keys", true)?;
            let mut query = self.conn.prepare("SELECT sql FROM undo WHERE run = (SELECT max(run) FROM undo) ORDER BY id DESC")?;
            let all: Vec<String> = query.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
            for sql in all {
                self.conn.execute_batch(&sql)?;
            }
            self.check_all()?;
            self.conn.execute("DELETE FROM undo WHERE run = (SELECT max(run) FROM undo)", [])?;
            Ok(())
        })
    }

    /// Everything a chat bot has to know to write SQL for [`Store::run`]. Nothing of the user is in it.
    pub fn description(&self) -> Result<String> {
        let mut text = String::from(GUIDE);
        for table in OPEN {
            let sql: String = self.conn.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1", params![table], |row| row.get(0))?;
            let _ = writeln!(text, "{sql};");
        }
        Ok(text + "```\n")
    }
}

fn explain(error: &str) -> String {
    let error = error.trim_start_matches("Database error: ");
    if error.contains("not authorized") || error.contains("prohibited") {
        return format!("only these tables can be changed: {}.", OPEN.join(", "));
    }
    match error {
        "interrupted" => "it took too long.".into(),
        _ if error.contains("FOREIGN KEY") => "it points to something that does not exist, like a note, group, tag or project that has to be created first.".into(),
        _ => error.into(),
    }
}

const GUIDE: &str = r#"You write SQL (SQLite) for my note and task app "Task Manager". I paste your answer into the app, which runs it. Answer with ONE ```sql code block that has everything, then at most a few sentences. If something important is unclear, ask me first.

# Rules
- Use only SELECT, INSERT, UPDATE and DELETE on the tables below. No CREATE, DROP, ALTER, PRAGMA or REPLACE. For "insert or change" use INSERT … ON CONFLICT (id) DO UPDATE.
- Everything runs as one transaction: if one command fails, nothing is changed. Leave out BEGIN and COMMIT.
- Write ' inside a text as ''.
- Never DELETE a note. Move it to the trash with UPDATE notes SET is_deleted = 1.
- You cannot see my data. Find existing things by name, ignoring upper and lower case: (SELECT id FROM groups WHERE name = 'Garden' COLLATE NOCASE LIMIT 1). If you are not sure of a name, give me a SELECT to run first; I will send you what it finds.
- When you change a note, also set edited_at = now_ms().

# Functions of the app
- new_id() makes an id for a new row. To use the same row again later, look it up by its name or title, or choose an id yourself from letters, digits, - and _ that nothing else will have.
- now_ms() is the time now, for created_at, edited_at and done_at.
- markdown('text') turns Markdown into the body of a note. Always use it for notes.body.
- add_markdown(body, 'text') adds Markdown to the end of a body: UPDATE notes SET body = add_markdown(body, '- [ ] Call Tom'), edited_at = now_ms() WHERE …

# Markdown in notes
Headings (#), **bold**, lists, links and code work. "- [ ] text" is a task with a check box, "- [x] text" one that is done. A Markdown table becomes a real table, and a cell that begins with [ ] gets a check box, which is good for shopping lists: | [ ] Screws | 20 |. [[Title of another note]] links to that note.

# Times and days
- notes.deadline, notes.reminder, created_at, edited_at and done_at are milliseconds since 1970. Local time: unixepoch('2027-01-31 18:00', 'utc') * 1000
- projects.start, projects.deadline, tasks.deadline and milestones.due are whole DAYS since 1970: unixepoch('2027-01-31') / 86400. Today: unixepoch(date('now', 'localtime')) / 86400

# What the tables are, and how they are connected
- notes: the notes. group_id -> groups.id (a note is in one group or none, NULL). priority: 0 none, 1 low, 2 medium, 3 high. is_deleted = 1 means in the trash. Leave out deadline_notified and reminder_notified; set them to 0 when you change a deadline or reminder.
- groups: folders for notes. One group has many notes.
- tags: name and color like '#3F7CAC'. A note can have many tags and a tag many notes.
- note_tags: note_id -> notes.id, tag_id -> tags.id. One row for each tag of a note.
- group_tags: group_id -> groups.id, tag_id -> tags.id. Tags that belong to a group.
- links: a -> notes.id, b -> notes.id. Two notes that are related. One row is enough for both directions.
- topics: subjects that the app finds in the text of notes by their name. aliases is a JSON list of other names. kind: person, project, technology or concept.
- sources: note_id -> notes.id. Where a note comes from. kind: web, file or note. target is the address, the path or the id of the other note.
- projects: something with tasks and a plan. hours is how many hours a day are worked on it, weekends = 1 if also on weekends.
- project_items: project_id -> projects.id and either note_id -> notes.id or group_id -> groups.id, the other one NULL. The check boxes in these notes become tasks of the project by themselves, so do not add them to tasks as well.
- tasks: tasks of a project. project_id -> projects.id. hours is how long it takes, progress goes from 0 to 100, needs is a JSON list of ids of tasks in the same project that have to be done first. position is the order. When you set progress to 100, set done_at too. note_id is only filled by the app: such a task follows its check box in that note, so change the note instead.
- milestones: project_id -> projects.id. A day on which something should be reached.
- time_log: project_id -> projects.id, task_id -> tasks.id. Time that was worked, start and stop in milliseconds.
A simple to-do list is a note with check boxes. Use projects and tasks only if I speak of a project or want it planned.

# Examples
```sql
-- A note in a group, which is created if it does not exist
INSERT INTO groups (id, name, created_at, edited_at)
SELECT new_id(), 'Garden', now_ms(), now_ms() WHERE NOT EXISTS (SELECT 1 FROM groups WHERE name = 'Garden' COLLATE NOCASE);

INSERT INTO notes (id, title, body, priority, deadline, group_id, created_at, edited_at)
VALUES (new_id(), 'Spring', markdown('Before it gets warm:

- [ ] Order seeds
- [ ] Clean the pots

| Buy | How many |
|---|---|
| [ ] Pots | 6 |
| [ ] Soil | 2 bags |'), 2, unixepoch('2027-03-01 18:00', 'utc') * 1000,
(SELECT id FROM groups WHERE name = 'Garden' COLLATE NOCASE LIMIT 1), now_ms(), now_ms());

-- A tag for it
INSERT INTO tags (id, name, color) SELECT new_id(), 'outside', '#3B8068' WHERE NOT EXISTS (SELECT 1 FROM tags WHERE name = 'outside' COLLATE NOCASE);
INSERT OR IGNORE INTO note_tags (note_id, tag_id)
SELECT (SELECT id FROM notes WHERE title = 'Spring' ORDER BY created_at DESC LIMIT 1), (SELECT id FROM tags WHERE name = 'outside' COLLATE NOCASE LIMIT 1);

-- A project with two tasks, the second waits for the first
INSERT INTO projects (id, name, start, deadline, created_at)
VALUES ('shed-7f3a', 'Build a shed', unixepoch(date('now', 'localtime')) / 86400, unixepoch('2027-05-01') / 86400, now_ms());
INSERT INTO tasks (id, project_id, title, hours, needs, position, created_at) VALUES
('shed-7f3a-1', 'shed-7f3a', 'Draw a plan', 3, '[]', 1, now_ms()),
('shed-7f3a-2', 'shed-7f3a', 'Build the floor', 8, '["shed-7f3a-1"]', 2, now_ms());
```

# The tables
```sql
"#;
