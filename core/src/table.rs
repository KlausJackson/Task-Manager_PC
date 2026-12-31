//! Tables inside a note. A cell is text, with a check box if somebody wants one.

use serde::{Deserialize, Serialize};

pub const MAX_COLUMNS: usize = 12;
pub const MAX_ROWS: usize = 500;

/// Written as plain text, or as `{ "done": false, "text": "" }` with a check box.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "Written", into = "Written")]
pub struct Cell {
    pub text: String,
    pub done: Option<bool>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Written {
    Text(String),
    Number(serde_json::Number),
    Check {
        #[serde(default)]
        done: bool,
        #[serde(default)]
        text: String,
    },
    Nothing(()),
}

impl From<Written> for Cell {
    fn from(written: Written) -> Self {
        match written {
            Written::Text(text) => Self { text, done: None },
            Written::Number(number) => Self { text: number.to_string(), done: None },
            Written::Check { done, text } => Self { text, done: Some(done) },
            Written::Nothing(()) => Self::default(),
        }
    }
}

impl From<Cell> for Written {
    fn from(cell: Cell) -> Self {
        match cell.done {
            Some(done) => Written::Check { done, text: cell.text },
            None => Written::Text(cell.text),
        }
    }
}

impl From<&str> for Cell {
    fn from(text: &str) -> Self {
        Self { text: text.into(), done: None }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    /// The first row names the columns.
    #[serde(default)]
    pub heading: bool,
    /// Widths somebody chose. The other columns follow their text.
    #[serde(default)]
    pub widths: Vec<Option<f32>>,
    pub rows: Vec<Vec<Cell>>,
}

impl Grid {
    pub fn new(rows: usize, columns: usize) -> Self {
        Self { heading: true, widths: vec![None; columns], rows: vec![vec![Cell::default(); columns]; rows] }
    }

    pub fn columns(&self) -> usize {
        self.widths.len()
    }

    pub fn cell(&self, row: usize, column: usize) -> Option<&Cell> {
        self.rows.get(row)?.get(column)
    }

    /// Every row gets the same number of cells. For tables from elsewhere.
    pub fn repair(&mut self) {
        let columns = self.rows.iter().map(Vec::len).max().unwrap_or(0).clamp(1, MAX_COLUMNS);
        self.rows.truncate(MAX_ROWS);
        if self.rows.is_empty() {
            self.rows.push(Vec::new());
        }
        self.rows.iter_mut().for_each(|row| row.resize(columns, Cell::default()));
        self.widths.resize(columns, None);
        self.widths.iter_mut().for_each(|width| *width = width.filter(|width| width.is_finite() && *width > 0.0));
    }

    /// A new row has a check box where the one next to it has one.
    pub fn insert_row(&mut self, at: usize) -> bool {
        if self.rows.len() >= MAX_ROWS {
            return false;
        }
        let at = at.min(self.rows.len());
        let first = usize::from(self.heading);
        let like = at.checked_sub(1).filter(|row| *row >= first).unwrap_or(at.max(first));
        let row = match self.rows.get(like) {
            Some(row) => row.iter().map(|cell| Cell { text: String::new(), done: cell.done.map(|_| false) }).collect(),
            None => vec![Cell::default(); self.columns()],
        };
        self.rows.insert(at, row);
        true
    }

    pub fn insert_column(&mut self, at: usize) -> bool {
        if self.columns() >= MAX_COLUMNS {
            return false;
        }
        let at = at.min(self.columns());
        self.widths.insert(at, None);
        self.rows.iter_mut().for_each(|row| row.insert(at, Cell::default()));
        true
    }

    /// The last one stays.
    pub fn remove_row(&mut self, at: usize) {
        if self.rows.len() > 1 && at < self.rows.len() {
            self.rows.remove(at);
        }
    }

    pub fn remove_column(&mut self, at: usize) {
        if self.columns() > 1 && at < self.columns() {
            self.widths.remove(at);
            self.rows.iter_mut().for_each(|row| drop(row.remove(at)));
        }
    }

    /// Check boxes for a whole column, or none if all of it has them. Not in the row that names it.
    pub fn toggle_checks(&mut self, column: usize) {
        let first = usize::from(self.heading && self.rows.len() > 1);
        let has_all = self.rows[first..].iter().all(|row| row[column].done.is_some());
        for row in &mut self.rows[first..] {
            row[column].done = if has_all { None } else { row[column].done.or(Some(false)) };
        }
    }

    /// Puts cells over the ones from here on. The table grows if it has to.
    pub fn fill(&mut self, row: usize, column: usize, cells: &[Vec<String>]) {
        for (y, line) in cells.iter().enumerate() {
            while self.rows.len() <= row + y {
                if !self.insert_row(self.rows.len()) {
                    return;
                }
            }
            for (x, text) in line.iter().enumerate() {
                if self.columns() <= column + x && !self.insert_column(self.columns()) {
                    break;
                }
                self.rows[row + y][column + x].text = text.clone();
            }
        }
    }

    /// Check boxes, and how many of them are checked.
    pub fn checks(&self) -> (usize, usize) {
        let mut all = self.rows.iter().flatten().filter_map(|cell| cell.done);
        all.by_ref().fold((0, 0), |(done, count), is_done| (done + usize::from(is_done), count + 1))
    }

    pub fn text(&self) -> String {
        let line = |row: &Vec<Cell>| row.iter().map(|cell| cell.text.replace('\n', " ")).filter(|text| !text.trim().is_empty()).collect::<Vec<_>>().join(" | ");
        self.rows.iter().map(line).filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n")
    }

    /// The way Markdown writes it. Without a heading the first line is empty.
    pub fn to_markdown(&self) -> String {
        let write = |row: &Vec<Cell>| {
            let cells = row.iter().map(|cell| {
                let text = cell.text.replace('|', "\\|").replace('\n', "<br>");
                match cell.done {
                    Some(done) => format!("[{}] {text}", if done { "x" } else { " " }),
                    None => text,
                }
            });
            format!("| {} |", cells.collect::<Vec<_>>().join(" | "))
        };
        let mut lines: Vec<String> = self.rows.iter().map(write).collect();
        if !self.heading {
            lines.insert(0, format!("|{}", "  |".repeat(self.columns())));
        }
        lines.insert(1, format!("|{}", " --- |".repeat(self.columns())));
        lines.join("\n")
    }

    /// Reads the way Markdown writes tables, which is how AIs answer.
    pub fn from_markdown(text: &str) -> Option<Self> {
        let lines: Vec<&str> = text.trim().lines().map(str::trim).collect();
        let is_rule = |line: &str| line.contains('-') && line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '));
        if lines.len() < 2 || !lines.iter().all(|line| line.starts_with('|')) || !is_rule(lines[1]) {
            return None;
        }
        let read = |line: &str| -> Vec<Cell> {
            let line = line.trim_start_matches('|').replace("\\|", "\u{1}");
            let line = line.strip_suffix('|').unwrap_or(&line);
            line.split('|').map(|cell| {
                let cell = cell.trim().replace('\u{1}', "|").replace("<br>", "\n");
                let check = [("[ ]", false), ("[]", false), ("[x]", true), ("[X]", true)].into_iter().find_map(|(sign, done)| Some((cell.strip_prefix(sign)?, done)));
                match check {
                    Some((rest, done)) => Cell { text: rest.trim().into(), done: Some(done) },
                    None => Cell { text: cell, done: None },
                }
            }).collect()
        };
        let mut table = Self { heading: true, widths: Vec::new(), rows: lines.iter().enumerate().filter(|(index, _)| *index != 1).map(|(_, line)| read(line)).collect() };
        if table.rows.len() > 1 && table.rows[0].iter().all(|cell| cell.text.is_empty() && cell.done.is_none()) {
            table.rows.remove(0);
            table.heading = false;
        }
        table.repair();
        Some(table)
    }
}

/// The lines of a cell, as the widths of their words.
pub type Words = Vec<Vec<f32>>;

fn rows_of(words: &Words, space: f32, width: f32) -> usize {
    words.iter().map(|line| {
        let mut rows = 1;
        let mut x = 0.0_f32;
        for word in line {
            if x > 0.0 && x + space + word > width {
                rows += 1;
                x = 0.0;
            }
            x += word + if x > 0.0 { space } else { 0.0 };
        }
        rows
    }).sum::<usize>().max(1)
}

/// The least width at which a cell needs fewer rows than now.
fn next_width(words: &Words, space: f32, width: f32) -> Option<f32> {
    let now = rows_of(words, space, width);
    let mut high = words.iter().map(|line| line.iter().sum::<f32>() + space * line.len() as f32).fold(0.0, f32::max);
    if high <= width || rows_of(words, space, high) >= now {
        return None;
    }
    let mut low = width;
    while high - low > 0.5 {
        let middle = (low + high) / 2.0;
        if rows_of(words, space, middle) < now { high = middle } else { low = middle }
    }
    Some(high)
}

/// Widths for the columns that make a table as low as possible. `cells` has the rows of every column.
pub fn best_widths(cells: &[Vec<Words>], space: f32, room: f32) -> Vec<f32> {
    let mut widths: Vec<f32> = cells.iter().map(|column| column.iter().flatten().flatten().copied().fold(0.0, f32::max)).collect();
    let mut left = room - widths.iter().sum::<f32>();
    let height = |rows: &[Vec<usize>]| {
        let highest = |row: usize| rows.iter().map(|column| column[row]).max().unwrap_or(1);
        // Rows count most. Fewer lines in a cell that is not the highest are a step on the way.
        (0..rows.first().map_or(0, Vec::len)).map(highest).sum::<usize>() * 1000 + rows.iter().flatten().sum::<usize>()
    };
    let count = |column: usize, width: f32| -> Vec<usize> { cells[column].iter().map(|words| rows_of(words, space, width)).collect() };
    let mut rows: Vec<Vec<usize>> = widths.iter().enumerate().map(|(column, width)| count(column, *width)).collect();
    while left > 0.5 {
        let now = height(&rows);
        let mut best: Option<(f32, usize, f32)> = None;
        for column in 0..cells.len() {
            let mut steps: Vec<f32> = cells[column].iter().filter_map(|words| next_width(words, space, widths[column])).filter(|width| width - widths[column] <= left).collect();
            steps.sort_by(f32::total_cmp);
            steps.dedup_by(|a, b| (*a - *b).abs() < 1.0);
            for width in steps.into_iter().take(12) {
                let old = std::mem::replace(&mut rows[column], count(column, width));
                let gain = now.saturating_sub(height(&rows)) as f32 / (width - widths[column]).max(0.5);
                rows[column] = old;
                if gain > best.map_or(0.0, |best| best.0) {
                    best = Some((gain, column, width));
                }
            }
        }
        let Some((_, column, width)) = best else { break };
        left -= width - widths[column];
        widths[column] = width;
        rows[column] = count(column, width);
    }
    widths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_short_json() {
        let mut table = Grid::new(1, 2);
        table.rows[0][0] = "Servo".into();
        table.rows[0][1].done = Some(true);
        let json = serde_json::to_string(&table).unwrap();
        assert!(json.contains(r#"["Servo",{"done":true,"text":""}]"#), "{json}");
        assert_eq!(serde_json::from_str::<Grid>(&json).unwrap(), table);
        let mut table: Grid = serde_json::from_str(r#"{"rows":[["a",2,null],["b"]]}"#).unwrap();
        table.repair();
        assert_eq!((table.columns(), table.rows[0][1].text.as_str(), table.rows[1].len()), (3, "2", 3));
    }

    #[test]
    fn markdown_becomes_a_table() {
        let table = Grid::from_markdown("| Item | Buy |\n|---|:--:|\n| [ ] Servo | 6 |\n| [x] Fan \\| 40 | 1 |").unwrap();
        assert_eq!(table.rows.len(), 3);
        assert_eq!(table.rows[1][0], Cell { text: "Servo".into(), done: Some(false) });
        assert_eq!(table.rows[2][0].text, "Fan | 40");
        assert_eq!(table.checks(), (1, 2));
        for is_heading in [true, false] {
            let table = Grid { heading: is_heading, ..table.clone() };
            assert_eq!(Grid::from_markdown(&table.to_markdown()), Some(table));
        }
        assert!(Grid::from_markdown("| only one line |").is_none());
        assert!(Grid::from_markdown("text\n|---|").is_none());
    }

    #[test]
    fn rows_and_columns_come_and_go() {
        let mut table = Grid::new(2, 2);
        table.toggle_checks(0);
        assert_eq!((table.rows[0][0].done, table.rows[1][0].done), (None, Some(false)), "not the heading");
        table.insert_row(2);
        table.insert_row(1);
        assert!(table.rows[1..].iter().all(|row| row[0].done == Some(false)));
        table.fill(3, 1, &[vec!["a".into(), "b".into()], vec!["c".into()]]);
        assert_eq!((table.rows.len(), table.columns()), (5, 3));
        assert_eq!(table.cell(4, 1).unwrap().text, "c");
        (0..9).for_each(|_| table.remove_row(0));
        (0..9).for_each(|_| table.remove_column(0));
        assert_eq!((table.rows.len(), table.columns()), (1, 1));
    }

    #[test]
    fn the_best_widths_need_the_fewest_lines() {
        let word = 40.0;
        let cell = |words: usize| vec![vec![word; words]];
        // The long column gets the room, the short ones only what they need.
        let widths = best_widths(&[vec![cell(1), cell(1)], vec![cell(8), cell(6)], vec![cell(2), cell(1)]], 5.0, 500.0);
        assert!(widths.iter().sum::<f32>() <= 500.0);
        assert!(widths[0] <= 41.0 && widths[1] >= 260.0 && widths[2] >= 84.0, "{widths:?}");
        // Two equal columns that only help together.
        let widths = best_widths(&[vec![cell(2)], vec![cell(2)]], 5.0, 200.0);
        assert!(widths.iter().all(|width| *width >= 85.0), "{widths:?}");
        assert_eq!(best_widths(&[vec![cell(3)]], 5.0, 10.0), [40.0], "never narrower than a word");
    }
}
