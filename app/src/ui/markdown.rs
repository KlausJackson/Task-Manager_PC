//! Shows Markdown the way it is meant while it stays text that can be edited.
//!
//! The signs that make something bold or a heading are always in the text. They are only invisible
//! in lines where the caret is not, so nothing has to be converted back and forth.

use std::ops::Range;

use egui::text::{LayoutJob, TextFormat};
use egui::{Align, Color32, FontFamily, Stroke};

use super::doc::{object_in, Line};
use super::theme::{bold, text, Colors};

/// How a part of a line looks.
#[derive(Clone, Copy, Default, PartialEq)]
struct Look {
    is_bold: bool,
    is_italic: bool,
    is_struck: bool,
    is_code: bool,
    is_marked: bool,
    is_link: bool,
    /// A sign and not a part of the text.
    is_sign: bool,
    /// 1 is found, 2 is the current one.
    found: u8,
}

/// What is painted next to the text of a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Decor {
    /// In place of the character with this number in the whole text.
    Bullet(usize),
    Quote,
    Rule,
    Code,
}

/// What the layout of a text depends on, besides the text itself.
#[derive(Clone, PartialEq, Default)]
pub struct Options {
    pub is_markdown: bool,
    /// The lines where all signs are visible.
    pub active: Option<Range<usize>>,
    /// Characters that were found, and which of them is the current one.
    pub found: Vec<Range<usize>>,
    pub current: usize,
    pub width: f32,
    pub heights: Vec<(u32, f32)>,
}

pub const LINE_HEIGHT: f32 = 32.0;
/// Tasks have a frame around them, which needs some space.
pub const TASK_HEIGHT: f32 = 34.0;
const SIZE: f32 = 16.0;

/// The level of a heading, and where its text begins.
pub fn heading(line: &str) -> Option<(usize, usize)> {
    let level = line.bytes().take_while(|byte| *byte == b'#').count();
    ((1..=6).contains(&level) && line[level..].starts_with(' ')).then_some((level, level + 1))
}

/// All headings outside of code: level, line and text.
pub fn headings(text: &str) -> Vec<(usize, usize, String)> {
    let mut is_code = false;
    let mut found = Vec::new();
    for (index, line) in text.split('\n').enumerate() {
        if line.trim_start().starts_with("```") {
            is_code = !is_code;
        } else if let Some((level, start)) = heading(line).filter(|_| !is_code) {
            let plain: String = line[start..].replace("**", "").replace("[[", "").replace("]]", "").replace(['`', '*'], "");
            if !plain.trim().is_empty() {
                found.push((level, index, plain.trim().to_owned()));
            }
        }
    }
    found
}

/// A place in the text that leads somewhere, as bytes of the line.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Note(String),
    Web(String),
}

pub fn links(line: &str) -> Vec<(Range<usize>, Range<usize>, Target)> {
    let mut found: Vec<(Range<usize>, Range<usize>, Target)> = Vec::new();
    let mut at = 0;
    while at < line.len() {
        let rest = &line[at..];
        if let Some(inside) = rest.strip_prefix("[[").and_then(|rest| rest.split_once("]]")).map(|(inside, _)| inside).filter(|inside| !inside.is_empty() && !inside.contains('[')) {
            let whole = at..at + inside.len() + 4;
            let shown = inside.find('|').map_or(at + 2, |bar| at + 2 + bar + 1);
            let title = inside.split('|').next().unwrap_or_default().trim();
            found.push((whole.clone(), shown..whole.end - 2, Target::Note(title.into())));
            at = whole.end;
        } else if let Some((label, url)) = rest.strip_prefix('[').and_then(|rest| {
            let (label, rest) = rest.split_once("](")?;
            let (url, _) = rest.split_once(')')?;
            (!label.contains(['[', ']']) && !label.is_empty() && !url.contains(' ')).then_some((label, url))
        }) {
            let whole = at..at + label.len() + url.len() + 4;
            found.push((whole.clone(), at + 1..at + 1 + label.len(), Target::Web(url.into())));
            at = whole.end;
        } else if rest.starts_with("https://") || rest.starts_with("http://") {
            let end = rest.find(|c: char| c.is_whitespace() || "<>\"".contains(c)).unwrap_or(rest.len());
            let url = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']']);
            found.push((at..at + url.len(), at..at + url.len(), Target::Web(url.into())));
            at += url.len().max(1);
        } else {
            at += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    found
}

fn paint(looks: &mut [Look], range: Range<usize>, change: impl Fn(&mut Look)) {
    looks[range].iter_mut().for_each(change);
}

fn inline(line: &str, from: usize, looks: &mut [Look]) {
    for (whole, shown, _) in links(line) {
        if whole.start < from {
            continue;
        }
        paint(looks, whole.start..shown.start, |look| look.is_sign = true);
        paint(looks, shown.end..whole.end, |look| look.is_sign = true);
        paint(looks, shown, |look| look.is_link = true);
    }
    // Code first, because nothing inside of it means anything.
    let mut at = from;
    while let Some(start) = line[at..].find('`').map(|start| at + start) {
        let Some(end) = line[start + 1..].find('`').map(|end| start + 1 + end) else { break };
        paint(looks, start..end + 1, |look| (look.is_code, look.is_sign) = (true, false));
        looks[start].is_sign = true;
        looks[end].is_sign = true;
        at = end + 1;
    }
    let signs: [(&str, fn(&mut Look)); 6] = [
        ("**", |look| look.is_bold = true),
        ("__", |look| look.is_bold = true),
        ("~~", |look| look.is_struck = true),
        ("==", |look| look.is_marked = true),
        ("*", |look| look.is_italic = true),
        ("_", |look| look.is_italic = true),
    ];
    for (sign, change) in signs {
        let is_free = |looks: &[Look], at: usize| !looks[at].is_code && !looks[at].is_sign && !looks[at].is_link;
        let mut at = from;
        while let Some(start) = line[at..].find(sign).map(|start| at + start) {
            at = start + sign.len();
            let before = line[..start].chars().next_back();
            // "2 * 3" and "snake_case" are not meant.
            let opens = line[at..].chars().next().is_some_and(|c| !c.is_whitespace()) && (!sign.starts_with('_') || !before.is_some_and(char::is_alphanumeric));
            // "***" belongs to the longer signs.
            let is_doubled = sign.len() == 1 && (line[at..].starts_with(sign) || line[..start].ends_with(sign));
            if !is_free(looks, start) || !opens || is_doubled {
                continue;
            }
            let end = line[at..].match_indices(sign).map(|(end, _)| at + end).find(|end| {
                let after = line[end + sign.len()..].chars().next();
                is_free(looks, *end) && *end > at && !line[..*end].ends_with(char::is_whitespace) && (!sign.starts_with('_') || !after.is_some_and(char::is_alphanumeric))
            });
            if let Some(end) = end {
                paint(looks, at..end, change);
                paint(looks, start..start + sign.len(), |look| look.is_sign = true);
                paint(looks, end..end + sign.len(), |look| look.is_sign = true);
                at = end + sign.len();
            }
        }
    }
}

/// The lines through finished tasks, for the rows between `top` and `bottom` of the text.
pub fn struck(galley: &egui::Galley, top: f32, bottom: f32) -> Vec<(Range<f32>, f32, Color32)> {
    let mut all: Vec<(Range<f32>, f32, Color32)> = Vec::new();
    let sections = &galley.job.sections;
    if sections.iter().all(|section| section.format.strikethrough == Stroke::NONE) {
        return all;
    }
    let (mut byte, mut section) = (0, 0);
    for row in &galley.rows {
        let start = byte;
        byte += row.glyphs.iter().map(|glyph| glyph.chr.len_utf8()).sum::<usize>() + usize::from(row.ends_with_newline);
        if row.rect().bottom() <= top || row.rect().top() >= bottom {
            continue;
        }
        let mut at = start;
        let mut is_going = false;
        for glyph in &row.glyphs {
            while section + 1 < sections.len() && sections[section].byte_range.end <= at {
                section += 1;
            }
            at += glyph.chr.len_utf8();
            let format = &sections[section].format;
            let is_struck = format.strikethrough != Stroke::NONE;
            let (left, right) = (row.pos.x + glyph.pos.x, row.pos.x + glyph.max_x());
            if is_struck && is_going {
                if let Some(last) = all.last_mut() {
                    last.0.end = right;
                }
            } else if is_struck {
                // The middle of the small letters.
                all.push((left..right, row.pos.y + glyph.pos.y - format.font_id.size * 0.27, format.strikethrough.color));
            }
            is_going = is_struck;
        }
    }
    all
}

/// Lays out a text. Also returns what to paint around which line.
pub fn layout(content: &str, lines: &[Line], options: &Options, c: &Colors) -> (LayoutJob, Vec<(usize, Decor)>) {
    let mut job = LayoutJob::default();
    let mut decor = Vec::new();
    let mut above = Line::Text;
    let mut is_in_code = false;
    let mut chars = 0;
    let mut next_found = 0;
    for (index, (line, kind)) in content.split_inclusive('\n').zip(lines).enumerate() {
        let char_count = line.chars().count();
        let start_char = chars;
        chars += char_count;
        if let Some(object) = object_in(line) {
            let height = options.heights.iter().find(|(id, _)| *id == object).map_or(LINE_HEIGHT, |(_, height)| *height);
            job.append(line, 0.0, TextFormat { font_id: text(SIZE), color: Color32::TRANSPARENT, line_height: Some(height), ..Default::default() });
            above = Line::Text;
            continue;
        }
        // Further lines of a task look like the task.
        above = if *kind == Line::More { above } else { *kind };
        let is_done = matches!(above, Line::Task { checked: true, .. });
        let is_active = !options.is_markdown || options.active.as_ref().is_some_and(|active| active.contains(&index));
        let mut looks = vec![Look::default(); line.len()];
        let mut size = SIZE;
        let mut is_heading = false;
        let trimmed = line.trim();

        if options.is_markdown {
            let indent = line.len() - line.trim_start().len();
            let is_fence = trimmed.starts_with("```");
            if is_fence || is_in_code {
                decor.push((index, Decor::Code));
                paint(&mut looks, 0..line.len(), |look| (look.is_code, look.is_sign) = (true, is_fence));
                is_in_code ^= is_fence;
            } else if let Some((level, start)) = heading(line) {
                size = [28.0, 24.0, 20.0, 18.0, 17.0, 16.0][level - 1];
                is_heading = true;
                inline(line, start, &mut looks);
                paint(&mut looks, 0..start, |look| look.is_sign = true);
            } else if trimmed.len() >= 3 && ["---", "***", "___"].iter().any(|rule| trimmed.starts_with(rule)) && trimmed.bytes().all(|byte| byte == trimmed.as_bytes()[0]) {
                paint(&mut looks, 0..line.trim_end().len(), |look| look.is_sign = true);
                if !is_active {
                    decor.push((index, Decor::Rule));
                }
            } else if trimmed.starts_with('>') {
                decor.push((index, Decor::Quote));
                let start = indent + 1 + usize::from(line[indent + 1..].starts_with(' '));
                inline(line, start, &mut looks);
                paint(&mut looks, indent..start, |look| look.is_sign = true);
                paint(&mut looks, start..line.len(), |look| look.is_italic = true);
            } else if ["- ", "* ", "+ "].iter().any(|sign| line[indent..].starts_with(sign)) {
                inline(line, indent + 2, &mut looks);
                if !is_active {
                    decor.push((index, Decor::Bullet(start_char + indent)));
                }
            } else {
                inline(line, 0, &mut looks);
            }
        } else {
            // References mean something also without Markdown.
            for (_, shown, _) in links(line).into_iter().filter(|(.., target)| matches!(target, Target::Note(_))) {
                paint(&mut looks, shown, |look| look.is_link = true);
            }
        }

        while options.found.get(next_found).is_some_and(|found| found.start < chars) {
            let found = &options.found[next_found];
            let byte = |index: usize| line.char_indices().nth(index - start_char).map_or(line.len(), |(byte, _)| byte);
            let mark = if next_found == options.current { 2 } else { 1 };
            paint(&mut looks, byte(found.start)..byte(found.end), |look| look.found = mark);
            next_found += 1;
        }

        let is_bullet = decor.last().is_some_and(|(line, what)| *line == index && matches!(what, Decor::Bullet(_)));
        let bullet = is_bullet.then(|| line.len() - line.trim_start().len());
        let least = if matches!(kind, Line::Task { .. }) { TASK_HEIGHT } else { LINE_HEIGHT };
        let line_height = least.max((size * 1.6).round()) + if is_heading && size > 18.0 { 6.0 } else { 0.0 };
        let mut start = 0;
        while start < line.len() {
            let look = looks[start];
            let is_dot = bullet == Some(start);
            let mut end = start + 1;
            while end < line.len() && (looks[end] == look && bullet != Some(end) && !is_dot || !line.is_char_boundary(end)) {
                end += 1;
            }
            let is_hidden = look.is_sign && !is_active && look.found == 0;
            let font = match () {
                // Too small to be seen, but the caret can still pass through it.
                _ if is_hidden => text(0.1),
                _ if look.is_code => egui::FontId::new(size - 1.5, FontFamily::Name("code".into())),
                _ if is_heading || look.is_bold => bold(size),
                _ => text(size),
            };
            let color = match () {
                _ if is_hidden || is_dot => Color32::TRANSPARENT,
                _ if look.is_sign || is_done => c.muted,
                _ if look.is_link => c.primary,
                _ => c.text,
            };
            let struck = is_done || look.is_struck;
            let format = TextFormat {
                font_id: font,
                color,
                background: match look.found {
                    2 => c.warn.gamma_multiply(0.75),
                    1 => c.warn.gamma_multiply(0.3),
                    _ if look.is_marked && !look.is_sign => c.warn.gamma_multiply(0.35),
                    _ if look.is_code && !is_hidden && !is_in_code => c.hover_strong,
                    _ => Color32::TRANSPARENT,
                },
                italics: look.is_italic && !is_hidden,
                // Without a width egui draws nothing: in a tall line it would be too low. See [`struck`].
                strikethrough: if struck && !is_hidden { Stroke::new(0.0, c.muted) } else { Stroke::NONE },
                line_height: Some(line_height),
                valign: Align::Center,
                ..Default::default()
            };
            job.append(&line[start..end], 0.0, format);
            start = end;
        }
    }
    if job.sections.is_empty() || content.ends_with('\n') {
        job.append("", 0.0, TextFormat { font_id: text(SIZE), color: c.text, line_height: Some(LINE_HEIGHT), valign: Align::Center, ..Default::default() });
    }
    job.wrap.max_width = options.width;
    (job, decor)
}

/// Finds words without looking at case. Returns the characters they are at.
pub fn find(content: &str, words: &str) -> Vec<Range<usize>> {
    // One character for each, so that the numbers still fit the text.
    let fold = |text: &str| text.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect::<Vec<char>>();
    let (content, words) = (fold(content), fold(words));
    let mut found = Vec::new();
    if words.is_empty() {
        return found;
    }
    let mut at = 0;
    while at + words.len() <= content.len() {
        if content[at..at + words.len()] == words[..] {
            found.push(at..at + words.len());
            at += words.len();
        } else {
            at += 1;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signs(line: &str) -> String {
        let mut looks = vec![Look::default(); line.len()];
        inline(line, 0, &mut looks);
        line.char_indices().filter(|(at, _)| !looks[*at].is_sign).map(|(_, c)| c).collect()
    }

    #[test]
    fn signs_disappear_and_text_stays() {
        for (line, plain) in [
            ("a **bold** word", "a bold word"),
            ("*một* _hai_ ~~ba~~ ==bốn==", "một hai ba bốn"),
            ("2 * 3 * 4 and snake_case_name", "2 * 3 * 4 and snake_case_name"),
            ("`**code**` stays", "**code** stays"),
            ("see [[Note|this]] or [[Đà Lạt]]", "see this or Đà Lạt"),
            ("[site](https://a.b/c_d_e) https://a.b/x_y_z.", "site https://a.b/x_y_z."),
            ("**open", "**open"),
            ("****", "****"),
        ] {
            assert_eq!(signs(line), plain);
        }
    }

    #[test]
    fn headings_make_the_contents() {
        let text = "# One\ntext\n```\n# not this\n```\n### **Three** [[x]]\n#tag\n## ";
        assert_eq!(headings(text), [(1, 0, "One".into()), (3, 5, "Three x".into())]);
    }

    #[test]
    fn words_are_found_in_any_language() {
        assert_eq!(find("Đà Lạt, đà lạt, ĐÀ", "đà"), [0..2, 8..10, 16..18]);
        assert_eq!(find("aaaa", "aa").len(), 2);
        assert!(find("a", "").is_empty());
    }

    #[test]
    fn the_layout_keeps_every_character() {
        let content = "# Đầu\n- **a** `b`\n> c\n```\nx\n```\n---\n";
        let c = super::super::theme::of(true);
        for active in [None, Some(0..3)] {
            let options = Options { is_markdown: true, active, found: find(content, "a"), width: 300.0, ..Default::default() };
            let (job, _) = layout(content, &vec![Line::Text; 8], &options, &c);
            assert_eq!(job.text, content);
        }
    }
}
