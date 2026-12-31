//! Questions about the data itself: statistics, own boards and files of the computer.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use rusqlite::types::ValueRef;
use rusqlite::{params, Connection, OpenFlags};
use uuid::Uuid;

use crate::change::{add_functions, commands};
use crate::{fail, Millis, Result, Store};

const MAX_ROWS: usize = 1000;
const MAX_FILES: usize = 200_000;
const MAX_TEXT: u64 = 2 << 20;

// -------------------------------------------------------------------- SQL

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// There was more than fits.
    pub is_cut: bool,
}

/// Answers a question in SQL. The data cannot be changed with it.
pub fn ask(folder: &Path, sql: &str) -> Result<Table> {
    let conn = Connection::open_with_flags(folder.join("tasks.db"), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.pragma_update(None, "query_only", true)?;
    add_functions(&conn)?;
    let commands = commands(sql)?;
    let mut query = conn.prepare(&commands[0])?;
    if commands.len() > 1 || !query.readonly() || query.column_count() == 0 {
        return fail("Only one question is possible here, which starts with SELECT.");
    }
    read_table(&mut query, false)
}

/// With `to_end` all is gone through, because it may also change something.
pub(crate) fn read_table(query: &mut rusqlite::Statement, to_end: bool) -> Result<Table> {
    let columns: Vec<String> = query.column_names().into_iter().map(str::to_owned).collect();
    let mut table = Table { columns, ..Default::default() };
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        if table.rows.len() == MAX_ROWS {
            table.is_cut = true;
            if to_end {
                continue;
            }
            break;
        }
        let cell = |index| -> Result<String> {
            Ok(match row.get_ref(index)? {
                ValueRef::Null => String::new(),
                ValueRef::Integer(number) => number.to_string(),
                ValueRef::Real(number) => format!("{number:.2}"),
                ValueRef::Text(text) => String::from_utf8_lossy(text).chars().take(2000).collect(),
                ValueRef::Blob(data) => format!("{} bytes", data.len()),
            })
        };
        table.rows.push((0..table.columns.len()).map(cell).collect::<Result<_>>()?);
    }
    Ok(table)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Look {
    #[default]
    Number,
    Bars,
    Columns,
    Table,
}

impl Look {
    pub const ALL: [(Look, &str); 4] = [(Look::Number, "Number"), (Look::Bars, "Bars"), (Look::Columns, "Columns"), (Look::Table, "Table")];
}

/// A part of the user's own board.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Widget {
    pub id: String,
    pub name: String,
    pub look: Look,
    pub sql: String,
}

impl Store {
    pub fn widgets(&self) -> Result<Vec<Widget>> {
        let mut query = self.conn.prepare("SELECT id, name, look, sql FROM widgets ORDER BY position, id")?;
        let widgets = query.query_map([], |row| {
            let look: String = row.get(2)?;
            let look = Look::ALL.iter().find(|(_, name)| *name == look).map_or(Look::Table, |(look, _)| *look);
            Ok(Widget { id: row.get(0)?, name: row.get(1)?, look, sql: row.get(3)? })
        })?;
        Ok(widgets.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_widget(&self, widget: &Widget) -> Result<()> {
        if widget.name.trim().is_empty() || widget.sql.trim().is_empty() {
            return fail("A widget needs a name and a question.");
        }
        let id = if widget.id.is_empty() { Uuid::new_v4().to_string() } else { widget.id.clone() };
        let look = Look::ALL.iter().find(|(look, _)| *look == widget.look).map_or("Table", |(_, name)| name);
        self.conn.execute(
            "INSERT INTO widgets (id, name, look, sql, position) VALUES (?1, ?2, ?3, ?4, (SELECT ifnull(max(position), 0) + 1 FROM widgets))
             ON CONFLICT (id) DO UPDATE SET name = ?2, look = ?3, sql = ?4",
            params![id, widget.name.trim(), look, widget.sql.trim()],
        )?;
        Ok(())
    }

    pub fn delete_widget(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM widgets WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Changes places with the one before.
    pub fn move_widget_up(&self, id: &str) -> Result<()> {
        let ids: Vec<String> = self.widgets()?.into_iter().map(|widget| widget.id).collect();
        let Some(at) = ids.iter().position(|other| other == id).filter(|at| *at > 0) else { return Ok(()) };
        for (position, id) in ids.iter().enumerate() {
            let position = if position == at { at - 1 } else if position == at - 1 { at } else { position };
            self.conn.execute("UPDATE widgets SET position = ?2 WHERE id = ?1", params![id, position as i64])?;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------- files

#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub path: String,
    pub scanned_at: Option<Millis>,
    pub files: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FoundFile {
    pub path: String,
    pub size: i64,
    pub changed: Millis,
}

impl Store {
    pub fn folders(&self) -> Result<Vec<Folder>> {
        let mut query = self.conn.prepare("SELECT path, scanned_at, (SELECT count(*) FROM files WHERE folder = path) FROM folders ORDER BY path")?;
        let folders = query.query_map([], |row| Ok(Folder { path: row.get(0)?, scanned_at: row.get(1)?, files: row.get::<_, i64>(2)? as usize }))?;
        Ok(folders.collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_folder(&self, path: &str) -> Result<()> {
        // The files first, so that what is known of their words goes with them.
        self.conn.execute("DELETE FROM files WHERE folder = ?1", [path])?;
        self.conn.execute("DELETE FROM folders WHERE path = ?1", [path])?;
        Ok(())
    }

    /// Reads the names of all files in a folder, and the words of those with text. Only what changed is read again.
    pub fn scan(&mut self, folder: &str, now: Millis) -> Result<usize> {
        if !Path::new(folder).is_dir() {
            return fail(format!("There is no folder {folder}."));
        }
        self.conn.execute("INSERT OR IGNORE INTO folders (path) VALUES (?1)", [folder])?;
        let mut known: std::collections::HashMap<String, (i64, i64, i64)> = {
            let mut query = self.conn.prepare("SELECT path, id, size, changed FROM files WHERE folder = ?1")?;
            let rows = query.query_map([folder], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?))))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut waiting = vec![PathBuf::from(folder)];
        let mut count = 0;
        let mut seen: HashSet<String> = HashSet::new();
        // Written in parts, so that the rest of the app is never locked out for long.
        while !waiting.is_empty() && count < MAX_FILES {
            let tx = self.conn.transaction()?;
            let mut part = 0;
            while let Some(next) = waiting.pop() {
                for entry in fs::read_dir(&next).into_iter().flatten().flatten() {
                    let Ok(kind) = entry.file_type() else { continue };
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if kind.is_dir() {
                        if !name.starts_with('.') && !matches!(name.as_str(), "node_modules" | "target" | "$RECYCLE.BIN" | "System Volume Information" | "__pycache__") {
                            waiting.push(entry.path());
                        }
                        continue;
                    }
                    // Links could lead in circles.
                    let Some(data) = kind.is_file().then(|| entry.metadata().ok()).flatten() else { continue };
                    let path = entry.path().to_string_lossy().into_owned();
                    let size = data.len() as i64;
                    let changed = data.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map_or(0, |time| time.as_millis() as i64);
                    count += 1;
                    let old = known.remove(&path);
                    if !seen.insert(path.clone()) || old.is_some_and(|(_, old_size, old_changed)| (old_size, old_changed) == (size, changed)) {
                        continue;
                    }
                    if let Some((id, ..)) = old {
                        tx.execute("DELETE FROM files WHERE id = ?1", [id])?;
                    }
                    let words = if has_text(&path) && data.len() <= MAX_TEXT { fs::read(entry.path()).map(|text| String::from_utf8_lossy(&text).into_owned()).unwrap_or_default() } else { String::new() };
                    // The same file may be in another folder that is known.
                    if tx.execute("INSERT OR IGNORE INTO files (folder, path, size, changed) VALUES (?1, ?2, ?3, ?4)", params![folder, path, size, changed])? > 0 {
                        tx.execute("INSERT INTO file_words (rowid, path, content) VALUES (?1, ?2, ?3)", params![tx.last_insert_rowid(), path, words])?;
                    }
                    part += 1;
                }
                if part > 200 {
                    break;
                }
            }
            tx.commit()?;
        }
        for (id, ..) in known.into_values() {
            self.conn.execute("DELETE FROM files WHERE id = ?1", [id])?;
        }
        self.conn.execute("UPDATE folders SET scanned_at = ?2 WHERE path = ?1", params![folder, now])?;
        Ok(count)
    }

    /// Files with all of these words in their name or text. The last word may be unfinished.
    pub fn find_files(&self, words: &str) -> Result<Vec<FoundFile>> {
        let words: Vec<String> = words.split(|letter: char| !letter.is_alphanumeric()).filter(|word| !word.is_empty()).map(|word| format!("\"{word}\"*")).collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = self.conn.prepare(
            "SELECT f.path, f.size, f.changed FROM file_words w JOIN files f ON f.id = w.rowid WHERE file_words MATCH ?1 ORDER BY bm25(file_words, 8.0, 1.0) LIMIT 100",
        )?;
        let files = query.query_map([words.join(" ")], |row| Ok(FoundFile { path: row.get(0)?, size: row.get(1)?, changed: row.get(2)? }))?;
        Ok(files.collect::<rusqlite::Result<_>>()?)
    }
}

fn has_text(path: &str) -> bool {
    const KINDS: [&str; 34] = [
        "txt", "md", "markdown", "rst", "org", "csv", "tsv", "json", "yaml", "yml", "toml", "ini", "cfg", "xml", "html", "htm", "css", "js", "ts", "jsx", "tsx", "py", "rs", "c", "h", "cpp", "hpp", "cs", "java", "go", "sh", "ps1",
        "sql", "tex",
    ];
    Path::new(path).extension().is_some_and(|kind| KINDS.contains(&kind.to_string_lossy().to_lowercase().as_str()))
}
