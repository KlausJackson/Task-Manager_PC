//! Workflows: something happens, conditions are checked, and steps are done.
//!
//! Steps that only change data are done here. The slow ones (scripts, web requests, AI) are handed to the app as
//! a [`Job`], and the run goes on with what came out of it.

use std::collections::VecDeque;

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::Grid;
use crate::{fail, Block, BlockKind, Millis, Note, NoteInput, Priority, Result, Store};

/// A chain of workflows that start each other ends here.
pub const MAX_DEPTH: u8 = 5;
const MAX_LOG: usize = 100;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "on")]
pub enum Trigger {
    /// Only by hand or from another workflow.
    #[default]
    Manual,
    NoteCreated,
    NoteChanged,
    TaskDone,
    TagAdded { tag: String },
    ReminderDue,
    Every { minutes: u32 },
    /// `days` from Monday on; none means every day.
    Daily { hour: u8, minute: u8, days: Vec<u8> },
    /// `pattern` is a part of the file name, like ".pdf".
    File { folder: String, pattern: String },
    Webhook { name: String },
    After { flow: String },
    Start,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Field {
    #[default]
    Title,
    Text,
    Tag,
    Group,
    Priority,
    OpenTasks,
    File,
    Payload,
    Output,
}

impl Field {
    pub const ALL: [(Field, &str); 9] = [
        (Field::Title, "Title"), (Field::Text, "Text"), (Field::Tag, "Tags"), (Field::Group, "Group"), (Field::Priority, "Priority"),
        (Field::OpenTasks, "Open tasks"), (Field::File, "File"), (Field::Payload, "Data received"), (Field::Output, "Last result"),
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Test {
    #[default]
    Contains,
    Lacks,
    Is,
    Over,
    Under,
}

impl Test {
    pub const ALL: [(Test, &str); 5] = [(Test::Contains, "contains"), (Test::Lacks, "does not contain"), (Test::Is, "is"), (Test::Over, "is more than"), (Test::Under, "is less than")];
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    pub field: Field,
    pub test: Test,
    pub value: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    Python,
    JavaScript,
}

/// Texts may have {title}, {text}, {file}, {payload}, {output}, {date} and {time} in them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do")]
pub enum Step {
    CreateNote { title: String, text: String },
    Append { text: String },
    AddTask { text: String },
    AddTag { tag: String },
    RemoveTag { tag: String },
    SetGroup { group: String },
    SetPriority { priority: Priority },
    Pin,
    Trash,
    Remind { minutes: u32 },
    Notify { text: String },
    Script { language: Language, code: String },
    Request { method: String, url: String, body: String },
    Ai { prompt: String },
    Open { target: String },
    Run { flow: String },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Flow {
    #[serde(skip)]
    pub id: String,
    #[serde(skip)]
    pub name: String,
    #[serde(skip)]
    pub is_on: bool,
    #[serde(skip)]
    pub next_at: Option<Millis>,
    pub trigger: Trigger,
    /// One condition is enough.
    pub any: bool,
    pub conditions: Vec<Condition>,
    pub steps: Vec<Step>,
    /// Done when the conditions are not met.
    pub otherwise: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    NoteCreated,
    NoteChanged,
    TaskDone,
    TagAdded(String),
    ReminderDue,
    /// With the path.
    File(String),
    /// With the name of the hook and the data.
    Webhook(String, String),
    After(String),
    Start,
    Manual(String),
    /// The time of this workflow has come.
    Time(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Happened {
    pub what: What,
    pub note: Option<String>,
    /// How many workflows led to it.
    pub depth: u8,
}

/// What steps know about.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Context {
    pub note: Option<String>,
    pub file: String,
    pub payload: String,
    /// What the last script, request or AI said.
    pub output: String,
}

#[derive(Clone, Debug)]
pub struct Run {
    pub flow: String,
    pub name: String,
    pub context: Context,
    steps: VecDeque<Step>,
    log: Vec<String>,
    is_ok: bool,
    depth: u8,
    started_at: Millis,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    /// The context is given to the script as JSON.
    Script { language: Language, code: String, input: String },
    Request { method: String, url: String, body: String },
    Ai { prompt: String },
    Notify { title: String, text: String, note: Option<String> },
    Open { target: String },
}

pub enum Next {
    Done,
    Wait(Job),
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunLog {
    pub flow: String,
    pub started_at: Millis,
    pub is_ok: bool,
    pub log: String,
}

impl Run {
    /// Goes into the history below the step it belongs to.
    pub fn came(&mut self, result: std::result::Result<String, String>) {
        match result {
            Ok(output) => {
                if !output.trim().is_empty() {
                    self.log.push(format!("  {}", output.trim().chars().take(400).collect::<String>()));
                }
                self.context.output = output;
            }
            Err(e) => {
                self.log.push(format!("  Failed: {e}"));
                self.is_ok = false;
                // What comes next may need the result.
                self.steps.clear();
            }
        }
    }
}

impl Condition {
    fn holds(&self, value: &str) -> bool {
        let (value, wanted) = (value.trim().to_lowercase(), self.value.trim().to_lowercase());
        let number = |text: &str| text.parse::<f64>().ok();
        match self.test {
            Test::Contains => value.contains(&wanted),
            Test::Lacks => !value.contains(&wanted),
            Test::Is => value == wanted,
            Test::Over => number(&value).zip(number(&wanted)).is_some_and(|(a, b)| a > b),
            Test::Under => number(&value).zip(number(&wanted)).is_some_and(|(a, b)| a < b),
        }
    }
}

impl Trigger {
    fn fits(&self, id: &str, what: &What) -> bool {
        match (self, what) {
            (_, What::Manual(flow) | What::Time(flow)) => flow == id,
            (Trigger::NoteCreated, What::NoteCreated) | (Trigger::NoteChanged, What::NoteChanged) | (Trigger::TaskDone, What::TaskDone) => true,
            (Trigger::ReminderDue, What::ReminderDue) | (Trigger::Start, What::Start) => true,
            (Trigger::TagAdded { tag }, What::TagAdded(added)) => tag.is_empty() || tag.eq_ignore_ascii_case(added),
            (Trigger::File { folder, pattern }, What::File(path)) => {
                let (path, folder) = (path.replace('/', "\\").to_lowercase(), folder.replace('/', "\\").to_lowercase());
                let folder = folder.trim_end_matches('\\');
                !folder.is_empty() && path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('\\')) && path.rsplit('\\').next().is_some_and(|name| name.contains(&pattern.to_lowercase()))
            }
            (Trigger::Webhook { name }, What::Webhook(called, _)) => name == called,
            (Trigger::After { flow }, What::After(done)) => flow == done,
            _ => false,
        }
    }

    /// When a workflow with a time is next. `local` is what the clock on the wall is ahead of UTC.
    pub fn next(&self, now: Millis, local: Millis) -> Option<Millis> {
        const DAY: Millis = 86_400_000;
        match self {
            Trigger::Every { minutes } => Some(now + (*minutes).max(1) as Millis * 60_000),
            Trigger::Daily { hour, minute, days } => {
                let wall = now + local;
                let today = wall.div_euclid(DAY);
                (0..8).map(|ahead| today + ahead).find_map(|day| {
                    let at = day * DAY + (*hour as Millis * 60 + *minute as Millis) * 60_000;
                    // The first day of all was a Thursday.
                    let fits = days.is_empty() || days.contains(&((day + 3).rem_euclid(7) as u8));
                    (fits && at > wall).then_some(at - local)
                })
            }
            _ => None,
        }
    }
}

impl Store {
    pub fn flows(&self) -> Result<Vec<Flow>> {
        let mut query = self.conn.prepare("SELECT id, name, is_on, next_at, data FROM workflows ORDER BY created_at")?;
        let mut rows = query.query([])?;
        let mut flows = Vec::new();
        while let Some(row) = rows.next()? {
            // One from a newer version is shown without its steps, and does nothing.
            let known = serde_json::from_str::<Flow>(&row.get::<_, String>(4)?).ok();
            let is_known = known.is_some();
            flows.push(Flow { id: row.get(0)?, name: row.get(1)?, is_on: row.get::<_, bool>(2)? && is_known, next_at: row.get(3)?, ..known.unwrap_or_default() });
        }
        Ok(flows)
    }

    pub fn save_flow(&self, flow: &Flow, now: Millis, local: Millis) -> Result<String> {
        if flow.name.trim().is_empty() {
            return fail("The workflow needs a name");
        }
        if flow.steps.is_empty() && flow.otherwise.is_empty() {
            return fail("The workflow has no steps yet");
        }
        let id = if flow.id.is_empty() { Uuid::new_v4().to_string() } else { flow.id.clone() };
        let next = if flow.is_on { flow.trigger.next(now, local) } else { None };
        self.conn.execute(
            "INSERT INTO workflows (id, name, is_on, data, next_at, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (id) DO UPDATE SET name = ?2, is_on = ?3, data = ?4, next_at = ?5",
            params![id, flow.name.trim(), flow.is_on, serde_json::to_string(flow)?, next, now],
        )?;
        Ok(id)
    }

    pub fn delete_flow(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM workflows WHERE id = ?1", [id])?;
        Ok(())
    }

    /// When the next workflow with a time has to start.
    pub fn next_flow(&self) -> Result<Option<Millis>> {
        Ok(self.conn.query_row("SELECT min(next_at) FROM workflows WHERE is_on = 1", [], |row| row.get(0))?)
    }

    /// The workflows whose time has come. Each is only told once, also if several times were missed.
    pub fn claim_flows(&self, now: Millis, local: Millis) -> Result<Vec<Happened>> {
        let mut due = Vec::new();
        for flow in self.flows()?.into_iter().filter(|flow| flow.is_on && flow.next_at.is_some_and(|at| at <= now)) {
            self.conn.execute("UPDATE workflows SET next_at = ?2 WHERE id = ?1", params![flow.id, flow.trigger.next(now, local)])?;
            due.push(Happened { what: What::Time(flow.id), note: None, depth: 0 });
        }
        Ok(due)
    }

    /// The newest first.
    pub fn runs(&self, flow: Option<&str>, count: usize) -> Result<Vec<RunLog>> {
        let mut query = self.conn.prepare("SELECT w.name, r.started_at, r.is_ok, r.log FROM runs r JOIN workflows w ON w.id = r.workflow_id WHERE ?1 IS NULL OR w.id = ?1 ORDER BY r.id DESC LIMIT ?2")?;
        let runs = query.query_map(params![flow, count as i64], |row| Ok(RunLog { flow: row.get(0)?, started_at: row.get(1)?, is_ok: row.get(2)?, log: row.get(3)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(runs)
    }

    /// Notes what happened for the workflows. Nothing is kept if there are none.
    pub(crate) fn tell(&self, what: What, note: Option<&str>) {
        let happened = Happened { what, note: note.map(str::to_owned), depth: self.depth.get() };
        let mut all = self.happened.borrow_mut();
        if !all.contains(&happened) && all.len() < 1000 {
            all.push(happened);
        }
    }

    /// The same from outside.
    pub fn happen(&self, happened: Happened) {
        self.happened.borrow_mut().push(happened);
    }

    /// What happened since the last time.
    pub fn take_happened(&self) -> Vec<Happened> {
        self.happened.take()
    }

    /// The runs that something starts.
    pub fn start_runs(&self, happened: &Happened, now: Millis) -> Result<Vec<Run>> {
        if happened.depth >= MAX_DEPTH {
            return Ok(Vec::new());
        }
        let is_by_hand = matches!(happened.what, What::Manual(_));
        let mut runs = Vec::new();
        for flow in self.flows()?.into_iter().filter(|flow| (flow.is_on || is_by_hand) && flow.trigger.fits(&flow.id, &happened.what)) {
            let mut context = Context { note: happened.note.clone(), ..Default::default() };
            match &happened.what {
                What::File(path) => context.file = path.clone(),
                What::Webhook(_, data) => context.payload = data.clone(),
                _ => {}
            }
            let is_met = self.is_met(&flow, &context)?;
            let steps = if is_met { flow.steps } else { flow.otherwise };
            if steps.is_empty() {
                continue;
            }
            runs.push(Run { flow: flow.id, name: flow.name, context, steps: steps.into(), log: if is_met { vec![] } else { vec!["The conditions were not met.".into()] }, is_ok: true, depth: happened.depth, started_at: now });
        }
        Ok(runs)
    }

    fn is_met(&self, flow: &Flow, context: &Context) -> Result<bool> {
        if flow.conditions.is_empty() {
            return Ok(true);
        }
        let note = context.note.as_ref().and_then(|id| self.note(id).ok());
        let mut results = Vec::new();
        for condition in &flow.conditions {
            let of_note = |value: &dyn Fn(&Note) -> String| note.as_ref().map(value).unwrap_or_default();
            let value = match condition.field {
                Field::Title => of_note(&|note| note.title.clone()),
                Field::Text => of_note(&|note| note.plain()),
                Field::Tag => {
                    let ids = note.as_ref().map(|note| note.tag_ids.clone()).unwrap_or_default();
                    let names: Vec<String> = self.tags()?.into_iter().filter(|tag| ids.contains(&tag.id)).map(|tag| tag.name).collect();
                    names.join(", ")
                }
                Field::Group => {
                    let id = note.as_ref().and_then(|note| note.group_id.clone());
                    id.and_then(|id| self.group(&id).ok()).map(|group| group.name).unwrap_or_default()
                }
                Field::Priority => of_note(&|note| format!("{:?}", note.priority)),
                Field::OpenTasks => of_note(&|note| note.body.iter().filter(|block| block.kind == BlockKind::Checklist && !block.checked).count().to_string()),
                Field::File => context.file.clone(),
                Field::Payload => context.payload.clone(),
                Field::Output => context.output.clone(),
            };
            results.push(condition.holds(&value));
        }
        Ok(if flow.any { results.contains(&true) } else { !results.contains(&false) })
    }

    /// Does steps until something slow comes, or until the end. `clock` is the date and the time as people read them.
    pub fn advance(&mut self, run: &mut Run, now: Millis, clock: (&str, &str)) -> Next {
        // What the steps change can start other workflows, but not forever.
        let before = self.depth.replace(run.depth + 1);
        let next = loop {
            let Some(step) = run.steps.pop_front() else {
                self.finish(run);
                break Next::Done;
            };
            match self.do_step(run, &step, now, clock) {
                Ok(None) => {}
                Ok(Some(job)) => break Next::Wait(job),
                Err(e) => run.came(Err(e.to_string())),
            }
        };
        self.depth.set(before);
        next
    }

    fn finish(&self, run: &Run) {
        self.tell(What::After(run.flow.clone()), run.context.note.as_deref());
        // The workflow may have been deleted meanwhile, then nobody needs its history.
        let _ = self.conn.execute("INSERT INTO runs (workflow_id, started_at, is_ok, log) VALUES (?1, ?2, ?3, ?4)", params![run.flow, run.started_at, run.is_ok, run.log.join("\n")]);
        let _ = self.conn.execute(
            "DELETE FROM runs WHERE workflow_id = ?1 AND id NOT IN (SELECT id FROM runs WHERE workflow_id = ?1 ORDER BY id DESC LIMIT ?2)",
            params![run.flow, MAX_LOG as i64],
        );
    }

    fn do_step(&mut self, run: &mut Run, step: &Step, now: Millis, clock: (&str, &str)) -> Result<Option<Job>> {
        let note = run.context.note.as_ref().and_then(|id| self.note(id).ok()).filter(|note| !note.is_deleted);
        let context = run.context.clone();
        let fill = |text: &str| fill(text, note.as_ref(), &context, clock);
        let id = || note.as_ref().map(|note| note.id.clone()).ok_or_else(|| crate::Error("There is no note to work on".into()));
        let mut say = |text: String| run.log.push(text);
        match step {
            Step::CreateNote { title, text } => {
                let title = fill(title);
                say(format!("Created the note \"{title}\""));
                let body = blocks(&fill(text));
                let new = self.save_note(NoteInput { id: Uuid::new_v4().to_string(), title, body, ..Default::default() }, now)?;
                run.context.note = Some(new.id);
            }
            Step::Append { text } => {
                let mut body = note.as_ref().map(|note| note.body.clone()).unwrap_or_default();
                body.extend(blocks(&fill(text)));
                self.update_note("body = ?2, edited_at = ?3", params![id()?, serde_json::to_string(&body)?, now])?;
                say("Added text".into());
            }
            Step::AddTask { text } => {
                let mut body = note.as_ref().map(|note| note.body.clone()).unwrap_or_default();
                body.push(Block { kind: BlockKind::Checklist, text: fill(text), checked: false, ..Default::default() });
                self.update_note("body = ?2, edited_at = ?3", params![id()?, serde_json::to_string(&body)?, now])?;
                say("Added a task".into());
            }
            Step::AddTag { tag } | Step::RemoveTag { tag } => {
                let is_new = matches!(step, Step::AddTag { .. });
                let name = fill(tag);
                let known = self.tags()?.into_iter().find(|other| other.name.to_lowercase() == name.trim().to_lowercase()).map(|tag| tag.id);
                let tag = match known {
                    Some(tag) => tag,
                    None if is_new => self.save_tag(None, &name, "#3F7CAC")?,
                    None => return Ok(None),
                };
                self.toggle_tag_note(&tag, &id()?, is_new)?;
                say(format!("{} the tag {name}", if is_new { "Added" } else { "Removed" }));
            }
            Step::SetGroup { group } => {
                let name = fill(group);
                let known = self.groups()?.into_iter().find(|other| other.name.to_lowercase() == name.trim().to_lowercase()).map(|group| group.id);
                let group = match known {
                    Some(group) => group,
                    None => self.save_group(None, &name, vec![], now)?.id,
                };
                self.set_note_group(&id()?, Some(&group), now)?;
                say(format!("Moved to the group {name}"));
            }
            Step::SetPriority { priority } => {
                self.update_note("priority = ?2, edited_at = ?3", params![id()?, *priority as i64, now])?;
                say(format!("Priority {priority:?}"));
            }
            Step::Pin => {
                self.set_pinned(&id()?, true, now)?;
                say("Pinned".into());
            }
            Step::Trash => {
                self.move_to_trash(&id()?, now)?;
                say("Moved to the trash".into());
            }
            Step::Remind { minutes } => {
                self.update_note("reminder = ?2, reminder_notified = 0", params![id()?, now + *minutes as Millis * 60_000])?;
                say(format!("Reminder in {minutes} minutes"));
            }
            Step::Notify { text } => {
                let text = fill(text);
                say(format!("Told you: {text}"));
                return Ok(Some(Job::Notify { title: run.name.clone(), text, note: note.map(|note| note.id) }));
            }
            Step::Script { language, code } => {
                say(format!("Ran a {language:?} script"));
                let input = serde_json::json!({
                    "note": note.as_ref().map(|note| serde_json::json!({ "id": note.id, "title": note.title, "text": note.plain() })),
                    "file": context.file, "payload": context.payload, "output": context.output, "date": clock.0, "time": clock.1,
                });
                return Ok(Some(Job::Script { language: *language, code: code.clone(), input: input.to_string() }));
            }
            Step::Request { method, url, body } => {
                let url = fill_with(url, note.as_ref(), &context, clock, &|text| encode(text));
                say(format!("{method} {url}"));
                // In JSON the texts must not end the string they are in.
                let is_json = body.trim_start().starts_with(['{', '[']);
                let body = fill_with(body, note.as_ref(), &context, clock, &|text| if is_json { let quoted = serde_json::Value::from(text).to_string(); quoted[1..quoted.len() - 1].to_owned() } else { text.to_owned() });
                return Ok(Some(Job::Request { method: method.clone(), url, body }));
            }
            Step::Ai { prompt } => {
                say("Asked the AI".into());
                return Ok(Some(Job::Ai { prompt: fill(prompt) }));
            }
            Step::Open { target } => {
                // What comes from outside must not choose what is opened.
                say(format!("Opened {target}"));
                return Ok(Some(Job::Open { target: target.clone() }));
            }
            Step::Run { flow } => {
                self.tell(What::Manual(flow.clone()), note.as_ref().map(|note| note.id.as_str()));
                say("Started another workflow".into());
            }
        }
        Ok(None)
    }
}

/// Lines of text; those with "- [ ]" become tasks, and Markdown tables become tables.
pub fn blocks(text: &str) -> Vec<Block> {
    let mut all: Vec<Block> = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut at = 0;
    let mut is_in_code = false;
    while let Some(&line) = lines.get(at) {
        let is_row = |line: &&&str| line.trim_start().starts_with('|');
        let end = at + lines[at..].iter().take_while(is_row).count();
        if let Some(table) = (!is_in_code && end > at + 1).then(|| Grid::from_markdown(&lines[at..end].join("\n"))).flatten() {
            let text = serde_json::to_string(&table).unwrap_or_default();
            all.push(Block { kind: BlockKind::Table, text, checked: true, ..Default::default() });
            at = end;
            continue;
        }
        at += 1;
        is_in_code ^= line.trim_start().starts_with("```");
        let task = line.trim_start().strip_prefix("- [").and_then(|rest| rest.split_once("] ")).filter(|(mark, _)| matches!(*mark, " " | "x" | "X" | ""));
        match (task, all.last_mut()) {
            (Some((mark, text)), _) => all.push(Block { kind: BlockKind::Checklist, text: text.into(), checked: mark.eq_ignore_ascii_case("x"), ..Default::default() }),
            (None, Some(last)) if last.kind == BlockKind::Text => {
                last.text.push('\n');
                last.text.push_str(line);
            }
            _ => all.push(Block { kind: BlockKind::Text, text: line.into(), checked: false, ..Default::default() }),
        }
    }
    all
}

fn fill(text: &str, note: Option<&Note>, context: &Context, clock: (&str, &str)) -> String {
    fill_with(text, note, context, clock, &str::to_owned)
}

/// Goes through the text once, so that what is put in is never looked at again.
fn fill_with(text: &str, note: Option<&Note>, context: &Context, clock: (&str, &str), change: &dyn Fn(&str) -> String) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        result.push_str(&rest[..start]);
        rest = &rest[start..];
        let name = rest.find('}').map(|end| &rest[1..end]);
        let value = match name {
            Some("title") => Some(note.map(|note| note.label()).unwrap_or_default()),
            Some("text") => Some(note.map(|note| note.plain()).unwrap_or_default()),
            Some("file") => Some(context.file.clone()),
            Some("payload") => Some(context.payload.clone()),
            Some("output") => Some(context.output.trim().to_owned()),
            Some("date") => Some(clock.0.to_owned()),
            Some("time") => Some(clock.1.to_owned()),
            _ => None,
        };
        match (value, name) {
            (Some(value), Some(name)) => {
                result.push_str(&change(&value));
                rest = &rest[name.len() + 2..];
            }
            _ => {
                result.push('{');
                rest = &rest[1..];
            }
        }
    }
    result + rest
}

/// For an address on the web.
pub fn encode(text: &str) -> String {
    text.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) { (byte as char).to_string() } else { format!("%{byte:02X}") }).collect()
}

/// The way back. Broken parts stay as they are.
pub fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut result = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = bytes.get(at + 1..at + 3).and_then(|two| std::str::from_utf8(two).ok()).and_then(|two| u8::from_str_radix(two, 16).ok());
        match (bytes[at], hex) {
            (b'%', Some(byte)) => {
                result.push(byte);
                at += 2;
            }
            (b'+', _) => result.push(b' '),
            (byte, _) => result.push(byte),
        }
        at += 1;
    }
    String::from_utf8_lossy(&result).into_owned()
}

impl Store {
    /// Counts something for the activity of the hour.
    pub fn count(&self, kind: &str, now: Millis) -> Result<()> {
        self.conn.execute("INSERT INTO activity (hour, kind, count) VALUES (?1, ?2, 1) ON CONFLICT (hour, kind) DO UPDATE SET count = count + 1", params![now / 3_600_000, kind])?;
        Ok(())
    }

    /// Hour since 1970, kind and count.
    pub fn activity(&self, since: Millis) -> Result<Vec<(i64, String, i64)>> {
        let mut query = self.conn.prepare("SELECT hour, kind, count FROM activity WHERE hour >= ?1 ORDER BY hour")?;
        let found = query.query_map([since / 3_600_000], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(found)
    }

    pub fn flow_name(&self, id: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT name FROM workflows WHERE id = ?1", [id], |row| row.get(0)).optional()?)
    }
}
