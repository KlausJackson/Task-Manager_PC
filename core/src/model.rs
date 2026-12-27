use serde::{Deserialize, Serialize};

/// Milliseconds since 1970 (UTC), the same as `Date.now()` in the UI.
pub type Millis = i64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockKind {
    Text,
    Checklist,
}

/// One paragraph or one task inside a note.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Block {
    #[serde(rename = "type")]
    pub kind: BlockKind,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub checked: bool,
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
