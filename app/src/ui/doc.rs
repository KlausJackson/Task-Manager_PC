//! The text of a note while it is being edited.
//!
//! All blocks are lines of one text, so the mouse can select across them. What kind of line each
//! one is, is kept next to it.

use std::ops::RangeInclusive;

use task_core::{Block, BlockKind};

/// Longer texts are stored as several blocks.
const MAX_BLOCK: usize = 15_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Text,
    Task { checked: bool },
    /// A further line of the task above.
    More,
}

impl Line {
    pub fn is_task(self) -> bool {
        self != Line::Text
    }

    /// What Enter creates below.
    fn next(self) -> Self {
        if self.is_task() { Line::Task { checked: false } } else { Line::Text }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
    pub text: String,
    /// Exactly one for every line of `text`.
    pub lines: Vec<Line>,
}

impl Doc {
    pub fn new(blocks: &[Block]) -> Self {
        let mut text = Vec::new();
        let mut lines = Vec::new();
        for block in blocks {
            for (i, line) in block.text.split('\n').enumerate() {
                text.push(line);
                lines.push(match block.kind {
                    BlockKind::Text => Line::Text,
                    BlockKind::Checklist if i == 0 => Line::Task { checked: block.checked },
                    BlockKind::Checklist => Line::More,
                });
            }
        }
        if lines.is_empty() {
            lines.push(Line::Text);
        }
        Self { text: text.join("\n"), lines }
    }

    pub fn blocks(&self) -> Vec<Block> {
        let mut blocks: Vec<Block> = Vec::new();
        for (text, line) in self.text.split('\n').zip(&self.lines) {
            let continues = blocks.last().is_some_and(|last| match line {
                Line::Task { .. } => false,
                Line::Text => last.kind == BlockKind::Text && last.text.len() + text.len() < MAX_BLOCK,
                Line::More => true,
            });
            match blocks.last_mut().filter(|_| continues) {
                Some(last) => {
                    last.text.push('\n');
                    last.text.push_str(text);
                }
                None => blocks.push(Block {
                    kind: if line.is_task() { BlockKind::Checklist } else { BlockKind::Text },
                    text: text.into(),
                    checked: *line == Line::Task { checked: true },
                }),
            }
        }
        if blocks.iter().all(|block| block.kind == BlockKind::Text && block.text.is_empty()) {
            blocks.clear();
        }
        blocks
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
        let to_text = lines.iter().all(|line| line.is_task());
        for line in lines {
            *line = match *line {
                _ if to_text => Line::Text,
                Line::Text => Line::Task { checked: false },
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
    pub fn follow_edit(&mut self, before: &str, caret: Option<usize>) {
        if self.text == before {
            return;
        }
        self.lines = lines_after(before, &self.lines, &self.text, caret.map(|caret| self.byte(caret)));
        self.repair();
    }

    /// A second line of a task needs a task above it.
    fn repair(&mut self) {
        let mut above = Line::Text;
        for line in &mut self.lines {
            if *line == Line::More && above == Line::Text {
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
    const OPEN: Line = Line::Task { checked: false };
    const DONE: Line = Line::Task { checked: true };

    fn doc(lines: &[(&str, Line)]) -> Doc {
        Doc {
            text: lines.iter().map(|(text, _)| *text).collect::<Vec<_>>().join("\n"),
            lines: lines.iter().map(|(_, line)| *line).collect(),
        }
    }

    /// Replaces the selected characters, like typing does.
    fn edit(doc: &mut Doc, from: usize, to: usize, with: &str) {
        let before = doc.text.clone();
        doc.text.replace_range(doc.byte(from)..doc.byte(to), with);
        doc.follow_edit(&before, Some(from + with.chars().count()));
        assert_eq!(doc.text.split('\n').count(), doc.lines.len());
    }

    #[test]
    fn blocks_survive_a_round_trip() {
        let block = |kind, text: &str, checked| Block { kind, text: text.into(), checked };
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
        let blocks = Doc { lines: vec![TEXT; 1000], text: text.clone() }.blocks();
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
