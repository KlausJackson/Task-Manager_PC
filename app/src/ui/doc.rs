//! The text of a note while it is being edited.
//!
//! All blocks are lines of one text, so the mouse can select across them. What kind of line each
//! one is, is kept next to it.
//!
//! A drawing, mind map or embedded note is a line too. Its text is a single character that nobody can
//! type, a different one for each of them. So whatever happens to the text, moving, copying or
//! undoing, always says what happened to the drawing.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::rc::Rc;

use serde_json::Value;
use task_core::{Block, BlockKind, Drawing, Grid, MindMap};

/// Longer texts are stored as several blocks.
const MAX_BLOCK: usize = 15_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Text,
    /// `cells` says where in [`Doc::cells`] its columns are. 0 is nowhere.
    Task { checked: bool, cells: u32 },
    /// A further line of the task above.
    More,
    /// A drawing, mind map, table or embedded note with this number.
    Object(u32),
}

/// Characters without a meaning in any font.
const FIRST_OBJECT: u32 = 0xF_0000;
const LAST_OBJECT: u32 = 0xF_FFFD;

pub fn object_char(id: u32) -> char {
    char::from_u32(FIRST_OBJECT + id).unwrap_or('\u{F0000}')
}

fn object_id(c: char) -> Option<u32> {
    (FIRST_OBJECT..=LAST_OBJECT).contains(&u32::from(c)).then(|| u32::from(c) - FIRST_OBJECT)
}

/// The object that is all of a line.
pub fn object_in(line: &str) -> Option<u32> {
    let mut chars = line.trim_end_matches('\n').chars();
    chars.next().and_then(object_id).filter(|_| chars.next().is_none())
}

#[derive(Clone, Debug, PartialEq)]
pub enum Thing {
    Drawing(Drawing),
    Mindmap(MindMap),
    Table(Grid),
    /// The id of another note.
    Embed(String),
    /// Something this version cannot read. It is stored again as it was.
    Unreadable(BlockKind, String),
}

impl Thing {
    /// As JSON, which other notes, other programs and AIs can read.
    pub fn to_text(&self) -> String {
        let named = |kind: &str, value: serde_json::Result<Value>| {
            let mut all = serde_json::Map::from_iter([("type".to_owned(), kind.into())]);
            if let Ok(Value::Object(value)) = value {
                all.extend(value);
            }
            Value::Object(all).to_string()
        };
        match self {
            Thing::Drawing(art) => named("drawing", serde_json::to_value(art)),
            Thing::Mindmap(map) => named("mindmap", serde_json::to_value(map)),
            Thing::Table(table) => named("table", serde_json::to_value(table)),
            Thing::Embed(note) => named("note", Ok(serde_json::json!({ "note": note }))),
            Thing::Unreadable(_, text) => text.clone(),
        }
    }

    /// The other way around. AIs like to put it between lines with ```.
    pub fn from_text(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix("```").and_then(|rest| rest.split_once('\n')?.1.trim_end().strip_suffix("```")).unwrap_or(text).trim();
        if let Some(table) = Grid::from_markdown(text) {
            return Some(Thing::Table(table));
        }
        if !text.starts_with('{') || !text.ends_with('}') {
            return None;
        }
        let value: Value = serde_json::from_str(text).ok()?;
        match value["type"].as_str()? {
            "drawing" => serde_json::from_value(value).ok().filter(|art: &Drawing| art.shapes.iter().all(|shape| !shape.points.is_empty())).map(Thing::Drawing),
            "mindmap" => {
                let mut map: MindMap = serde_json::from_value(value).ok()?;
                map.repair();
                Some(Thing::Mindmap(map))
            }
            "table" => {
                let mut table: Grid = serde_json::from_value(value).ok()?;
                table.repair();
                Some(Thing::Table(table))
            }
            "note" => Some(Thing::Embed(value["note"].as_str()?.into())),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    pub thing: Thing,
    /// The large preview is open.
    pub is_open: bool,
}

impl Object {
    fn read(block: &Block) -> Self {
        let broken = || Thing::Unreadable(block.kind, block.text.clone());
        let thing = match block.kind {
            BlockKind::Drawing => serde_json::from_str(&block.text).map_or_else(|_| broken(), Thing::Drawing),
            BlockKind::Mindmap => serde_json::from_str(&block.text).map_or_else(|_| broken(), Thing::Mindmap),
            BlockKind::Table => serde_json::from_str(&block.text).map_or_else(|_| broken(), |mut table: Grid| {
                table.repair();
                Thing::Table(table)
            }),
            _ => Thing::Embed(block.text.clone()),
        };
        Self { thing, is_open: block.checked }
    }

    fn block(&self) -> Block {
        let json = |value: serde_json::Result<String>| value.unwrap_or_default();
        let (kind, text) = match &self.thing {
            Thing::Drawing(art) => (BlockKind::Drawing, json(serde_json::to_string(art))),
            Thing::Mindmap(map) => (BlockKind::Mindmap, json(serde_json::to_string(map))),
            Thing::Table(table) => (BlockKind::Table, json(serde_json::to_string(table))),
            Thing::Embed(note) => (BlockKind::Embed, note.clone()),
            Thing::Unreadable(kind, text) => (*kind, text.clone()),
        };
        Block { kind, text, checked: self.is_open, ..Default::default() }
    }
}

impl Line {
    pub fn is_task(self) -> bool {
        matches!(self, Line::Task { .. } | Line::More)
    }

    /// What Enter creates below.
    fn next(self) -> Self {
        if self.is_task() { Line::Task { checked: false, cells: 0 } } else { Line::Text }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
    pub text: String,
    /// Exactly one for every line of `text`.
    pub lines: Vec<Line>,
    /// Shared with the steps of undo, so a drawing is in memory once and not once per step.
    pub objects: BTreeMap<u32, Rc<Object>>,
    /// The columns behind tasks. Those of a task that is gone are left out when saving.
    pub cells: BTreeMap<u32, Vec<String>>,
}

impl Doc {
    pub fn new(blocks: &[Block]) -> Self {
        let mut text: Vec<String> = Vec::new();
        let mut lines = Vec::new();
        let mut objects = BTreeMap::new();
        let mut cells = BTreeMap::new();
        for block in blocks {
            if !block.is_written() {
                let id = objects.len() as u32;
                objects.insert(id, Rc::new(Object::read(block)));
                text.push(object_char(id).to_string());
                lines.push(Line::Object(id));
                continue;
            }
            for (i, line) in block.text.split('\n').enumerate() {
                text.push(line.replace(|c| object_id(c).is_some(), ""));
                lines.push(match block.kind {
                    BlockKind::Checklist if i == 0 => {
                        let id = if block.cells.is_empty() { 0 } else { cells.len() as u32 + 1 };
                        if id > 0 {
                            cells.insert(id, block.cells.clone());
                        }
                        Line::Task { checked: block.checked, cells: id }
                    }
                    BlockKind::Checklist => Line::More,
                    _ => Line::Text,
                });
            }
        }
        if lines.is_empty() {
            lines.push(Line::Text);
        }
        Self { text: text.join("\n"), lines, objects, cells }
    }

    pub fn blocks(&self) -> Vec<Block> {
        let mut blocks: Vec<Block> = Vec::new();
        for (text, line) in self.text.split('\n').zip(&self.lines) {
            if let Line::Object(id) = line {
                blocks.extend(self.objects.get(id).map(|object| object.block()));
                continue;
            }
            let continues = blocks.last().is_some_and(|last| match line {
                Line::Task { .. } => false,
                Line::Text => last.kind == BlockKind::Text && last.text.len() + text.len() < MAX_BLOCK,
                Line::More => blocks.last().is_some_and(|last| last.kind == BlockKind::Checklist),
                Line::Object(_) => false,
            });
            match blocks.last_mut().filter(|_| continues) {
                Some(last) => {
                    last.text.push('\n');
                    last.text.push_str(text);
                }
                None => blocks.push(Block {
                    kind: if line.is_task() { BlockKind::Checklist } else { BlockKind::Text },
                    text: text.into(),
                    checked: matches!(line, Line::Task { checked: true, .. }),
                    cells: self.cells_of(*line).to_vec(),
                }),
            }
        }
        if blocks.iter().all(|block| block.kind == BlockKind::Text && block.text.is_empty()) {
            blocks.clear();
        }
        blocks
    }

    fn cells_of(&self, line: Line) -> &[String] {
        match line {
            Line::Task { cells, .. } => self.cells.get(&cells).map_or(&[], Vec::as_slice),
            _ => &[],
        }
    }

    pub fn cell(&self, line: usize, column: usize) -> &str {
        self.lines.get(line).and_then(|line| self.cells_of(*line).get(column)).map_or("", String::as_str)
    }

    pub fn set_cell(&mut self, line: usize, column: usize, text: String) {
        let next = self.cells.keys().next_back().map_or(1, |last| last + 1);
        let Some(Line::Task { cells, .. }) = self.lines.get_mut(line) else { return };
        if *cells == 0 {
            *cells = next;
        }
        let all = self.cells.entry(*cells).or_default();
        if all.len() <= column {
            all.resize(column + 1, String::new());
        }
        all[column] = text;
        if all.iter().all(String::is_empty) && all.len() == 1 {
            all.clear();
        }
    }

    /// How many columns there are behind tasks. The first is always there.
    pub fn columns(&self) -> usize {
        self.lines.iter().map(|line| self.cells_of(*line).len()).max().unwrap_or(0).max(1)
    }

    /// Gives all tasks this many columns.
    pub fn set_columns(&mut self, count: usize) {
        for line in 0..self.lines.len() {
            if matches!(self.lines[line], Line::Task { .. }) {
                let mut last = self.cell(line, count - 1).to_owned();
                self.set_cell(line, count - 1, std::mem::take(&mut last));
                if let Line::Task { cells, .. } = self.lines[line] {
                    self.cells.entry(cells).and_modify(|all| if count == 1 && all[0].is_empty() { all.clear() } else { all.truncate(count) });
                }
            }
        }
    }

    /// Makes one table of these tasks.
    pub fn tasks_to_table(&mut self, range: RangeInclusive<usize>) {
        let columns = self.columns() + 1;
        let mut table = Grid { heading: false, widths: vec![None; columns], rows: Vec::new() };
        for line in range.clone() {
            match self.lines[line] {
                Line::Task { checked, .. } => {
                    let mut row = vec![task_core::Cell { text: self.line_text(line).into(), done: Some(checked) }];
                    row.extend((0..columns - 1).map(|column| self.cell(line, column).into()));
                    table.rows.push(row);
                }
                Line::More => {
                    let more = self.line_text(line).to_owned();
                    if let Some(row) = table.rows.last_mut() {
                        row[0].text += &format!("\n{more}");
                    }
                }
                _ => return,
            }
        }
        if table.rows.is_empty() || table.rows.len() > task_core::MAX_ROWS {
            return;
        }
        let mut all: Vec<String> = self.text.split('\n').map(str::to_owned).collect();
        all.splice(range.clone(), [String::new()]);
        self.lines.splice(range.clone(), [Line::Text]);
        self.text = all.join("\n");
        self.insert_object(*range.start(), Object { thing: Thing::Table(table), is_open: true });
    }

    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// The byte where the character with this number starts.
    pub fn byte(&self, char_index: usize) -> usize {
        self.text.char_indices().nth(char_index).map_or(self.text.len(), |(byte, _)| byte)
    }

    /// The line of a caret position, which is counted in characters.
    pub fn line_at(&self, char_index: usize) -> usize {
        newlines(&self.text[..self.byte(char_index)])
    }

    /// The caret position where a line starts.
    pub fn start_of(&self, line: usize) -> usize {
        self.text.split('\n').take(line).map(|text| text.chars().count() + 1).sum()
    }

    pub fn line_text(&self, line: usize) -> &str {
        self.text.split('\n').nth(line).unwrap_or_default()
    }

    /// Turns lines into tasks, or into text if all of them are tasks already.
    pub fn toggle_tasks(&mut self, range: RangeInclusive<usize>) {
        let lines = &mut self.lines[range];
        let to_text = lines.iter().all(|line| line.is_task() || matches!(line, Line::Object(_)));
        for line in lines {
            *line = match *line {
                Line::Object(id) => Line::Object(id),
                _ if to_text => Line::Text,
                Line::Text => Line::Task { checked: false, cells: 0 },
                task => task,
            };
        }
        self.repair();
    }

    /// Moves lines so that they start before what is now line `to`. Returns where they start afterwards.
    pub fn move_lines(&mut self, range: RangeInclusive<usize>, to: usize) -> usize {
        let (start, count) = (*range.start(), range.end() - range.start() + 1);
        if to >= start && to <= start + count {
            return start;
        }
        let mut all: Vec<(String, Line)> =
            self.text.split('\n').map(str::to_owned).zip(self.lines.iter().copied()).collect();
        let moved: Vec<_> = all.drain(range).collect();
        let target = if to > start { to - count } else { to };
        all.splice(target..target, moved);
        self.lines = all.iter().map(|(_, line)| *line).collect();
        self.text = all.into_iter().map(|(text, _)| text).collect::<Vec<_>>().join("\n");
        self.repair();
        target
    }

    /// Follows an edit that changed `before` into the current text and left the caret at `caret`.
    /// Returns where the caret has to go, because objects may have got lines of their own again.
    pub fn follow_edit(&mut self, before: &str, caret: usize) -> usize {
        if self.text == before {
            return caret;
        }
        self.lines = lines_after(before, &self.lines, &self.text, Some(self.byte(caret)));
        let caret = self.separate(caret);
        self.repair();
        caret
    }

    /// Puts an object into a line of its own below this one. Returns its number.
    pub fn insert_object(&mut self, line: usize, object: Object) -> u32 {
        let id = self.objects.keys().next_back().map_or(0, |last| last + 1);
        self.objects.insert(id, Rc::new(object));
        let mut all: Vec<String> = self.text.split('\n').map(str::to_owned).collect();
        let mut at = (line + 1).min(all.len());
        while self.lines.get(at) == Some(&Line::More) {
            at += 1; // not into the middle of a task
        }
        // An empty line is taken over.
        if self.lines[at - 1] == Line::Text && all[at - 1].is_empty() {
            at -= 1;
            all.remove(at);
            self.lines.remove(at);
        }
        all.insert(at, object_char(id).to_string());
        self.lines.insert(at, Line::Object(id));
        if at + 1 == all.len() {
            // There is always a place to write below it.
            all.push(String::new());
            self.lines.push(Line::Text);
        }
        self.text = all.join("\n");
        id
    }

    pub fn remove_object(&mut self, object: u32) {
        let Some(line) = self.line_of(object) else { return };
        let mut all: Vec<&str> = self.text.split('\n').collect();
        all.remove(line);
        self.lines.remove(line);
        if all.is_empty() {
            all.push("");
            self.lines.push(Line::Text);
        }
        self.text = all.join("\n");
        self.repair();
    }

    /// Text that is about to be pasted. Drawings and mind maps in it, written as JSON, become objects.
    pub fn take_things(&mut self, text: &str) -> String {
        let mut add = |thing: Thing| {
            let id = self.objects.keys().next_back().map_or(0, |last| last + 1);
            self.objects.insert(id, Rc::new(Object { thing, is_open: false }));
            object_char(id).to_string()
        };
        if let Some(thing) = Thing::from_text(text) {
            return add(thing);
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let mut all = Vec::new();
        let mut at = 0;
        while at < lines.len() {
            // A Markdown table is several lines.
            let end = at + lines[at..].iter().take_while(|line| line.trim_start().starts_with('|')).count();
            let table = (end > at + 1).then(|| Thing::from_text(&lines[at..end].join("\n"))).flatten();
            let (thing, next) = if table.is_some() { (table, end) } else { (Thing::from_text(lines[at]), at + 1) };
            all.push(thing.map_or_else(|| lines[at].to_owned(), &mut add));
            at = next;
        }
        all.join("\n")
    }

    /// Text that was copied here, with JSON for everything that is not text.
    pub fn give_things(&self, text: &str) -> String {
        text.split('\n').map(|line| match object_in(line).and_then(|id| self.objects.get(&id)) {
            Some(object) => object.thing.to_text(),
            None => line.to_owned(),
        }).collect::<Vec<_>>().join("\n")
    }

    pub fn line_of(&self, object: u32) -> Option<usize> {
        self.lines.iter().position(|line| *line == Line::Object(object))
    }

    /// Every object is alone in its line, and every line of an object has one.
    fn separate(&mut self, caret: usize) -> usize {
        let has_object = self.text.chars().any(|c| object_id(c).is_some());
        if !has_object && !self.lines.iter().any(|line| matches!(line, Line::Object(_))) {
            return caret;
        }
        let mut text = String::new();
        let mut lines = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let (mut read, mut written) = (0, 0);
        let mut new_caret = None;
        for (index, (line, kind)) in self.text.split('\n').zip(&self.lines).enumerate() {
            if index > 0 {
                text.push('\n');
                written += 1;
            }
            let mut kind = if matches!(kind, Line::Object(_)) { Line::Text } else { *kind };
            let mut is_after_object = false;
            let mut is_empty = true;
            for c in line.chars() {
                if read == caret {
                    new_caret = Some(written);
                }
                read += 1;
                let c = match object_id(c) {
                    // Pasted from another note, where it stood for something else.
                    Some(id) if !self.objects.contains_key(&id) => continue,
                    Some(id) => {
                        let id = if seen.insert(id) { id } else {
                            let copy = self.objects.keys().next_back().map_or(0, |last| last + 1);
                            self.objects.insert(copy, self.objects[&id].clone());
                            seen.insert(copy);
                            copy
                        };
                        if !is_empty {
                            if !is_after_object {
                                lines.push(kind);
                            }
                            text.push('\n');
                            written += 1;
                        }
                        kind = Line::Text;
                        lines.push(Line::Object(id));
                        is_after_object = true;
                        object_char(id)
                    }
                    None => {
                        if is_after_object {
                            text.push('\n');
                            written += 1;
                            is_after_object = false;
                        }
                        c
                    }
                };
                is_empty = false;
                text.push(c);
                written += 1;
            }
            if !is_after_object {
                lines.push(kind);
            }
            if read == caret {
                new_caret.get_or_insert(written);
            }
            read += 1; // the end of the line
        }
        (self.text, self.lines) = (text, lines);
        new_caret.unwrap_or(written)
    }

    /// A second line of a task needs a task above it.
    fn repair(&mut self) {
        let mut above = Line::Text;
        for line in &mut self.lines {
            if *line == Line::More && !above.is_task() {
                *line = Line::Text;
            }
            above = *line;
        }
    }
}

/// The kinds of the lines of `new`, given those of `old` and the byte where the caret ended up.
pub fn lines_after(old: &str, lines: &[Line], new: &str, caret: Option<usize>) -> Vec<Line> {
    // The caret is at the end of what was typed. Comparing alone cannot tell which of two equal
    // neighboring lines is the new one.
    let unchanged_after = caret
        .map(|caret| &new[caret..])
        .filter(|rest| old.ends_with(rest))
        .map_or_else(|| common(old.chars().rev(), new.chars().rev()), str::len);
    let old_end = old.len() - unchanged_after;
    let new_end = new.len() - unchanged_after;
    let start = common(old[..old_end].chars(), new[..new_end].chars());

    let first = newlines(&old[..start]);
    let last = first + newlines(&old[start..old_end]);
    let added = newlines(&new[start..new_end]);
    let at_line_start = start == 0 || old.as_bytes()[start - 1] == b'\n';

    let mut result = lines[..first].to_vec();
    if at_line_start && old_end == start && added > 0 && new[..new_end].ends_with('\n') {
        // Enter in front of a line pushes that line down. Nothing was added to it.
        result.extend(std::iter::repeat_n(lines[first].next(), added));
        result.push(lines[first]);
    } else {
        let is_rest_of_last = at_line_start && old_end < old.len() && old.as_bytes()[old_end] != b'\n';
        let kept = if is_rest_of_last { lines[last] } else { lines[first] };
        result.push(kept);
        result.extend(std::iter::repeat_n(kept.next(), added));
    }
    result.extend_from_slice(&lines[last + 1..]);
    result
}

fn newlines(text: &str) -> usize {
    text.bytes().filter(|byte| *byte == b'\n').count()
}

/// How many bytes two texts have in common.
fn common(a: impl Iterator<Item = char>, b: impl Iterator<Item = char>) -> usize {
    a.zip(b).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: Line = Line::Text;
    const OPEN: Line = Line::Task { checked: false, cells: 0 };
    const DONE: Line = Line::Task { checked: true, cells: 0 };

    fn doc(lines: &[(&str, Line)]) -> Doc {
        Doc {
            text: lines.iter().map(|(text, _)| *text).collect::<Vec<_>>().join("\n"),
            lines: lines.iter().map(|(_, line)| *line).collect(),
            objects: BTreeMap::new(),
            cells: BTreeMap::new(),
        }
    }

    /// Replaces the selected characters, like typing does.
    fn edit(doc: &mut Doc, from: usize, to: usize, with: &str) -> usize {
        let before = doc.text.clone();
        doc.text.replace_range(doc.byte(from)..doc.byte(to), with);
        let caret = doc.follow_edit(&before, from + with.chars().count());
        assert_eq!(doc.text.split('\n').count(), doc.lines.len());
        for (text, line) in doc.text.split('\n').zip(&doc.lines) {
            assert_eq!(object_in(text).map(Line::Object), Some(*line).filter(|line| matches!(line, Line::Object(_))), "{doc:?}");
        }
        caret
    }

    #[test]
    fn objects_keep_their_line() {
        let art = |text: &str| Object { thing: Thing::Embed(text.into()), is_open: false }.block();
        let written = |text: &str| Block { kind: BlockKind::Text, text: text.into(), checked: false, ..Default::default() };
        let blocks = vec![written("ab"), art("x"), written("cd")];
        let whole = Doc::new(&blocks);
        assert_eq!(whole.blocks(), blocks);

        let mut d = whole.clone();
        assert_eq!(edit(&mut d, 2, 3, ""), 2, "deleting the line break before it changes nothing");
        assert_eq!(d.blocks(), blocks);
        assert_eq!(edit(&mut d, 4, 4, "new"), 8, "typing behind it goes into the next line");
        assert_eq!(d.blocks(), [written("ab"), art("x"), written("new\ncd")]);
        edit(&mut d, 3, 3, "before");
        assert_eq!(d.blocks()[0], written("ab\nbefore"));

        let mut d = whole.clone();
        edit(&mut d, 3, 4, "");
        assert_eq!(d.blocks(), [written("ab\n\ncd")], "it can be deleted like a letter");

        let mut d = whole.clone();
        let copied: String = d.text.chars().skip(2).take(3).collect();
        edit(&mut d, 7, 7, &copied);
        assert_eq!(d.blocks(), [written("ab"), art("x"), written("cd"), art("x"), written("")]);
        let ids: Vec<_> = d.lines.iter().filter(|line| matches!(line, Line::Object(_))).collect();
        assert_ne!(ids[0], ids[1], "a copy is changed on its own");

        let mut other = doc(&[("text", TEXT)]);
        edit(&mut other, 4, 4, &copied);
        assert_eq!(other.blocks(), [written("text\n\n")], "it means nothing in another note");
    }

    #[test]
    fn objects_are_inserted_below_a_line() {
        let art = || Object { thing: Thing::Embed("x".into()), is_open: false };
        let mut d = doc(&[("", TEXT)]);
        d.insert_object(0, art());
        assert_eq!(d.lines, [Line::Object(0), TEXT]);
        let mut d = doc(&[("a", OPEN), ("b", Line::More), ("c", TEXT)]);
        d.insert_object(0, art());
        assert_eq!(d.lines, [OPEN, Line::More, Line::Object(0), TEXT]);
        d.toggle_tasks(0..=3);
        assert_eq!(d.lines, [OPEN, Line::More, Line::Object(0), OPEN]);
        assert_eq!(d.move_lines(2..=2, 0), 0);
        assert_eq!(d.lines[0], Line::Object(0));
    }

    #[test]
    fn tasks_keep_their_columns() {
        let mut d = doc(&[("milk", OPEN), ("bread", OPEN), ("note", TEXT)]);
        d.set_cell(0, 0, "2".into());
        d.set_cell(1, 0, "1".into());
        edit(&mut d, 4, 4, "\n");
        assert_eq!((d.cell(0, 0), d.cell(1, 0), d.cell(2, 0)), ("2", "", "1"), "a new task has none yet");
        d.move_lines(2..=2, 0);
        assert_eq!((d.cell(0, 0), d.cell(1, 0)), ("1", "2"));
        let blocks = d.blocks();
        assert_eq!(blocks[0].cells, ["1"]);
        assert_eq!(Doc::new(&blocks).blocks(), blocks);
        d.set_columns(3);
        assert_eq!((d.columns(), d.cell(0, 0)), (3, "1"));
        d.set_columns(1);
        assert_eq!((d.columns(), d.cell(0, 0)), (1, "1"));
        d.tasks_to_table(0..=2);
        assert_eq!((d.lines.len(), d.line_text(1)), (2, "note"));
        let Thing::Table(table) = &d.objects[&0].thing else { panic!() };
        assert_eq!((table.rows.len(), table.rows[1][1].text.as_str(), table.rows[1][0].done), (3, "2", Some(false)));
        assert_eq!(Thing::from_text(&d.objects[&0].thing.to_text()).as_ref(), Some(&d.objects[&0].thing));
    }

    #[test]
    fn blocks_survive_a_round_trip() {
        let block = |kind, text: &str, checked| Block { kind, text: text.into(), checked, ..Default::default() };
        let blocks = vec![
            block(BlockKind::Text, "Một\n\nhai", false),
            block(BlockKind::Checklist, "task\nmore", true),
            block(BlockKind::Checklist, "", false),
            block(BlockKind::Text, "end", false),
        ];
        assert_eq!(Doc::new(&blocks).blocks(), blocks);
        assert!(Doc::new(&[]).blocks().is_empty());
    }

    #[test]
    fn long_texts_become_several_blocks() {
        let text = vec!["x".repeat(100); 1000].join("\n");
        let blocks = Doc { lines: vec![TEXT; 1000], text: text.clone(), objects: BTreeMap::new(), cells: BTreeMap::new() }.blocks();
        assert!(blocks.len() > 1 && blocks.iter().all(|block| block.text.len() <= MAX_BLOCK));
        assert_eq!(Doc::new(&blocks).text, text);
    }

    #[test]
    fn enter_continues_the_list() {
        let mut d = doc(&[("a", DONE), ("", TEXT), ("b", TEXT)]);
        edit(&mut d, 1, 1, "\n");
        assert_eq!(d.lines, [DONE, OPEN, TEXT, TEXT], "the new line belongs to the task, not to the empty text");
    }

    #[test]
    fn enter_in_front_of_a_task_pushes_it_down() {
        let mut d = doc(&[("a", TEXT), ("b", DONE)]);
        edit(&mut d, 2, 2, "\n");
        assert_eq!(d.lines, [TEXT, OPEN, DONE]);
    }

    #[test]
    fn splitting_and_joining() {
        let mut d = doc(&[("abcd", DONE), ("e", TEXT)]);
        edit(&mut d, 2, 2, "\n");
        assert_eq!((d.text.as_str(), d.lines.as_slice()), ("ab\ncd\ne", &[DONE, OPEN, TEXT][..]));
        edit(&mut d, 2, 3, "");
        assert_eq!((d.text.as_str(), d.lines.as_slice()), ("abcd\ne", &[DONE, TEXT][..]));
    }

    #[test]
    fn deleting_an_empty_line_keeps_the_task_below() {
        let mut d = doc(&[("", TEXT), ("task", DONE)]);
        edit(&mut d, 0, 1, "");
        assert_eq!(d.lines, [DONE]);
    }

    #[test]
    fn pasting_lines_into_a_task_makes_tasks() {
        let mut d = doc(&[("a", OPEN), ("z", TEXT)]);
        edit(&mut d, 1, 1, "b\nđá\nd");
        assert_eq!((d.text.as_str(), d.lines.as_slice()), ("ab\nđá\nd\nz", &[OPEN, OPEN, OPEN, TEXT][..]));
        let end = d.text.chars().count();
        edit(&mut d, 0, end, "");
        assert_eq!(d.lines.len(), 1);
    }

    #[test]
    fn lines_can_be_moved_together() {
        let mut d = doc(&[("a", TEXT), ("b", OPEN), ("c", DONE), ("d", TEXT)]);
        assert_eq!(d.move_lines(1..=2, 0), 0);
        assert_eq!((d.text.as_str(), d.lines.as_slice()), ("b\nc\na\nd", &[OPEN, DONE, TEXT, TEXT][..]));
        assert_eq!(d.move_lines(0..=0, 4), 3);
        assert_eq!(d.text, "c\na\nd\nb");
        assert_eq!(d.move_lines(1..=2, 2), 1, "onto itself");
    }

    #[test]
    fn conversion_applies_to_all_selected_lines() {
        let mut d = doc(&[("a", TEXT), ("b", DONE), ("c", Line::More)]);
        d.toggle_tasks(0..=1);
        assert_eq!(d.lines, [OPEN, DONE, Line::More]);
        d.toggle_tasks(0..=1);
        assert_eq!(d.lines, [TEXT, TEXT, TEXT], "a second line cannot stay without its task");
    }

    #[test]
    fn carets_are_counted_in_characters() {
        let d = doc(&[("đường", TEXT), ("b", TEXT)]);
        assert_eq!((d.line_at(5), d.line_at(6), d.start_of(1)), (0, 1, 6));
    }
}
