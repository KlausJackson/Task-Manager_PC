use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::{Drawing, Grid, MindMap};

/// Milliseconds since 1970 (UTC), the same as `Date.now()` in the UI.
pub type Millis = i64;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockKind {
    #[default]
    Text,
    Checklist,
    /// `text` is a [`crate::Drawing`] as JSON, `checked` whether its large preview is open.
    Drawing,
    /// The same with a [`crate::MindMap`].
    Mindmap,
    /// `text` is the id of another note whose content is shown here.
    Embed,
    /// `text` is a [`crate::Grid`] as JSON.
    Table,
}

/// One paragraph, task, drawing or mind map inside a note.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Block {
    #[serde(rename = "type")]
    pub kind: BlockKind,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub checked: bool,
    /// What is in the columns behind a task. The first is how many of it are needed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cells: Vec<String>,
}

impl Block {
    /// What somebody can read in it. Drawings and mind maps are stored as JSON, which nobody wants to find.
    pub fn plain(&self) -> Cow<'_, str> {
        match self.kind {
            BlockKind::Checklist if self.cells.iter().any(|cell| !cell.is_empty()) => {
                let cells: Vec<&str> = self.cells.iter().map(String::as_str).filter(|cell| !cell.is_empty()).collect();
                Cow::Owned(format!("{} ({})", self.text, cells.join(", ")))
            }
            BlockKind::Text | BlockKind::Checklist => Cow::Borrowed(&self.text),
            BlockKind::Table => Cow::Owned(self.table().map(|table| table.text()).unwrap_or_default()),
            BlockKind::Drawing => Cow::Owned(serde_json::from_str(&self.text).map(|art: Drawing| art.text()).unwrap_or_default()),
            BlockKind::Mindmap => Cow::Owned(serde_json::from_str(&self.text).map(|map: MindMap| map.text()).unwrap_or_default()),
            BlockKind::Embed => Cow::Borrowed(""),
        }
    }

    pub fn table(&self) -> Option<Grid> {
        (self.kind == BlockKind::Table).then(|| serde_json::from_str(&self.text).ok()).flatten()
    }

    /// The way Markdown writes it, which [`crate::blocks`] reads again.
    pub fn markdown(&self) -> Cow<'_, str> {
        match self.kind {
            BlockKind::Checklist => Cow::Owned(format!("- [{}] {}", if self.checked { "x" } else { " " }, self.text)),
            BlockKind::Table => Cow::Owned(self.table().map(|table| table.to_markdown()).unwrap_or_default()),
            _ => self.plain(),
        }
    }

    /// How many of its check boxes are checked, and how many there are.
    pub fn checks(&self) -> (usize, usize) {
        match self.kind {
            BlockKind::Checklist => (usize::from(self.checked), 1),
            BlockKind::Table => self.table().map_or((0, 0), |table| table.checks()),
            _ => (0, 0),
        }
    }

    /// Text and tasks, whose words are kept as they are.
    pub fn is_written(&self) -> bool {
        matches!(self.kind, BlockKind::Text | BlockKind::Checklist)
    }
}

/// Ordered, so that sorting by priority works.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    #[default]
    None,
    Low,
    Medium,
    High,
}

impl Priority {
    pub(crate) fn from_level(level: i64) -> Self {
        match level {
            1 => Self::Low,
            2 => Self::Medium,
            3 => Self::High,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: String,
    pub title: String,
    pub body: Vec<Block>,
    pub is_pinned: bool,
    pub priority: Priority,
    pub deadline: Option<Millis>,
    pub reminder: Option<Millis>,
    pub is_deleted: bool,
    pub created_at: Millis,
    pub edited_at: Millis,
    pub group_id: Option<String>,
    pub tag_ids: Vec<String>,
    pub attachments: Vec<Attachment>,
}

impl Note {
    /// The words of all blocks.
    pub fn plain(&self) -> String {
        let mut all = String::new();
        for block in &self.body {
            if !all.is_empty() {
                all.push('\n');
            }
            all.push_str(&block.plain());
        }
        all
    }

    /// `keywords` in lower case.
    pub fn matches(&self, keywords: &str) -> bool {
        self.title.to_lowercase().contains(keywords) || self.body.iter().any(|block| block.plain().to_lowercase().contains(keywords))
    }

    /// The title, or the first words of a note without one.
    pub fn label(&self) -> String {
        if !self.title.trim().is_empty() {
            return self.title.clone();
        }
        let first = self.body.iter().flat_map(|block| block.plain().lines().map(|line| line.trim().to_owned()).collect::<Vec<_>>()).find(|line| !line.is_empty());
        first.map_or("Untitled".into(), |line| line.chars().take(80).collect())
    }
}

/// What the editor saves. The id is created by the UI, so saving twice updates the same note.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NoteInput {
    pub id: String,
    pub title: String,
    pub body: Vec<Block>,
    pub is_pinned: bool,
    pub priority: Priority,
    pub deadline: Option<Millis>,
    pub reminder: Option<Millis>,
    pub group_id: Option<String>,
    pub tag_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub size: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub id: String,
    pub name: String,
    pub color: String,
    /// Notes (not in trash) and groups with this tag.
    pub note_count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: String,
    pub name: String,
    pub created_at: Millis,
    pub edited_at: Millis,
    pub tag_ids: Vec<String>,
    /// Notes in this group that are not in the trash.
    pub note_count: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SortField {
    Title,
    CreatedAt,
    #[default]
    EditedAt,
    Priority,
    Deadline,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Query {
    /// Found in the title or in the text of a block, ignoring case.
    pub keywords: String,
    /// The note has at least one of these tags. Empty means any note.
    pub tag_ids: Vec<String>,
    /// Only notes in this group.
    pub group_id: Option<String>,
    /// Only notes not in any group.
    pub ungrouped_only: bool,
    /// Only notes with this priority.
    pub priority: Option<Priority>,
    /// Only notes with a deadline in [deadline_from, deadline_to).
    pub deadline_from: Option<Millis>,
    pub deadline_to: Option<Millis>,
    /// Only notes with no deadline.
    pub deadline_none: bool,
    pub sort_by: SortField,
    pub ascending: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NotificationKind {
    Reminder,
    Deadline,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    pub id: i64,
    pub kind: NotificationKind,
    pub title: String,
    pub body: String,
    pub note_id: Option<String>,
    pub is_read: bool,
    pub created_at: Millis,
}
