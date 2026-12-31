//! A small web server for other programs on this computer. Off until somebody turns it on.
//!
//! It only listens at 127.0.0.1, and every request needs the token from the settings.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use serde_json::{json, Value};
use chrono::{NaiveDate, NaiveDateTime};
use task_core::{blocks, decode, Block, BlockKind, Day, Happened, Millis, Note, NoteInput, Project, Query, Result, Store, Task, What};

pub const PORT: u16 = 9940;
const MAX_BODY: usize = 8 << 20;
const MAX_CONNECTIONS: usize = 16;

#[derive(Clone, Debug, Default)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub body: String,
    pub token: String,
}

#[derive(Debug, PartialEq)]
pub struct Answer(pub u16, pub Value);

/// Asks the thread that has the data.
pub type Ask = Arc<dyn Fn(Request, mpsc::Sender<Answer>) + Send + Sync>;

pub struct Server {
    port: u16,
    is_over: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    pub fn start(port: u16, ask: Ask) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let port = listener.local_addr()?.port();
        let is_over = Arc::new(AtomicBool::new(false));
        let over = is_over.clone();
        let thread = std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
            let open = Arc::new(AtomicUsize::new(0));
            for stream in listener.incoming() {
                if over.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(stream) = stream else { continue };
                if open.fetch_add(1, Ordering::Relaxed) >= MAX_CONNECTIONS {
                    open.fetch_sub(1, Ordering::Relaxed);
                    continue;
                }
                let (ask, count) = (ask.clone(), open.clone());
                std::thread::spawn(move || {
                    let _ = serve(stream, port, &ask);
                    count.fetch_sub(1, Ordering::Relaxed);
                });
            }
        })?;
        Ok(Self { port, is_over, thread: Some(thread) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.is_over.store(true, Ordering::Relaxed);
        // It waits for a connection, so it gets one.
        if TcpStream::connect_timeout(&([127, 0, 0, 1], self.port).into(), Duration::from_secs(1)).is_ok() {
            // The port has to be free when the next one starts.
            let _ = self.thread.take().map(std::thread::JoinHandle::join);
        }
    }
}

fn serve(mut stream: TcpStream, port: u16, ask: &Ask) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let answer = match read(&stream, port) {
        Ok(request) => {
            let (sender, receiver) = mpsc::channel();
            ask(request, sender);
            receiver.recv_timeout(Duration::from_secs(30)).unwrap_or(Answer(503, json!({ "error": "The app is busy." })))
        }
        Err(code) => Answer(code, json!({ "error": "This request makes no sense here." })),
    };
    let body = if answer.1.is_null() { String::new() } else { answer.1.to_string() };
    write!(stream, "HTTP/1.1 {} OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}", answer.0, body.len())
}

fn read(stream: &TcpStream, port: u16) -> std::result::Result<Request, u16> {
    let mut reader = BufReader::new(stream.take((MAX_BODY + 64 * 1024) as u64));
    let mut line = || -> std::result::Result<String, u16> {
        let mut line = String::new();
        reader.by_ref().take(16 * 1024).read_line(&mut line).map_err(|_| 400_u16)?;
        Ok(line.trim_end().to_owned())
    };
    let first = line()?;
    let mut parts = first.split(' ');
    let (method, target) = (parts.next().unwrap_or_default().to_owned(), parts.next().ok_or(400_u16)?.to_owned());
    let mut headers = HashMap::new();
    for _ in 0..100 {
        let line = line()?;
        let Some((name, value)) = line.split_once(':') else { break };
        headers.insert(name.trim().to_lowercase(), value.trim().to_owned());
    }
    // A page on the web could give its own name the address of this computer.
    let host = headers.get("host").map(String::as_str).unwrap_or_default();
    if host != format!("127.0.0.1:{port}") && host != format!("localhost:{port}") {
        return Err(403);
    }
    let length: usize = headers.get("content-length").map_or(Ok(0), |length| length.parse()).map_err(|_| 400_u16)?;
    if length > MAX_BODY {
        return Err(413);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).map_err(|_| 400_u16)?;
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let query = query.split('&').filter_map(|part| part.split_once('=')).map(|(name, value)| (decode(name), decode(value))).collect();
    let token = headers.get("authorization").and_then(|value| value.strip_prefix("Bearer ")).unwrap_or_default().to_owned();
    Ok(Request { method, path: path.to_owned(), query, body: String::from_utf8_lossy(&body).into_owned(), token })
}

fn is_same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |all, (a, b)| all | (a ^ b)) == 0
}

/// Does what a request asks for. `changed` tells whether the window has to look again.
pub fn answer(store: &mut Store, request: &Request, now: Millis) -> (Answer, bool) {
    let settings = store.settings().unwrap_or_default();
    let is_token = |name: &str, given: &str| settings.get(name).is_some_and(|token| !token.is_empty() && is_same(token, given));
    let path: Vec<String> = request.path.split('/').filter(|part| !part.is_empty()).map(decode).collect();
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    let body: Value = serde_json::from_str(&request.body).unwrap_or(Value::Null);
    // Services that call webhooks can often only be given an address.
    let is_hook = matches!(*path, ["hooks", _]) && request.query.get("token").is_some_and(|token| is_token("apiToken", token));
    if !is_hook && !is_token("apiToken", &request.token) {
        return (Answer(401, json!({ "error": "The token is missing or wrong." })), false);
    }
    if let ["mcp"] = *path {
        return speak(store, request, &body, now);
    }
    let is_change = request.method != "GET";
    match route(store, request, &path, &body, now) {
        Ok(Some(value)) => (Answer(200, value), is_change),
        Ok(None) => (Answer(404, json!({ "error": "There is nothing at this address." })), false),
        Err(error) => (Answer(400, json!({ "error": error.to_string() })), false),
    }
}

/// The Model Context Protocol, over the same door.
fn speak(store: &mut Store, request: &Request, body: &Value, now: Millis) -> (Answer, bool) {
    if request.method != "POST" {
        return (Answer(405, json!({ "error": "Only POST." })), false);
    }
    if body.is_null() {
        return (Answer(400, crate::mcp::error(&Value::Null, -32700, "This is not JSON.")), false);
    }
    let mut has_changed = false;
    let answer = crate::mcp::handle(body, &mut |inner| {
        let (answer, is_change) = answer(store, &Request { token: request.token.clone(), ..inner }, now);
        has_changed |= is_change;
        answer
    });
    // Nothing to say: it was accepted.
    (answer.map_or(Answer(202, Value::Null), |answer| Answer(200, answer)), has_changed)
}

fn route(store: &mut Store, request: &Request, path: &[&str], body: &Value, now: Millis) -> Result<Option<Value>> {
    let text = |name: &str| body[name].as_str().unwrap_or_default().to_owned();
    Ok(Some(match (request.method.as_str(), path) {
        ("GET", ["notes"]) => {
            let get = |name: &str| request.query.get(name).filter(|value| !value.is_empty());
            let mut query = Query { keywords: get("q").cloned().unwrap_or_default(), ..Default::default() };
            if let Some(name) = get("group") {
                let Some(group) = store.groups()?.into_iter().find(|group| is_named(&group.id, &group.name, name)) else { return wrong(format!("There is no group \"{name}\".")) };
                query.group_id = Some(group.id);
            }
            if let Some(name) = get("tag") {
                let Some(tag) = store.tags()?.into_iter().find(|tag| is_named(&tag.id, &tag.name, name)) else { return wrong(format!("There is no tag \"{name}\".")) };
                query.tag_ids = vec![tag.id];
            }
            let limit = get("limit").and_then(|limit| limit.parse().ok()).unwrap_or(usize::MAX);
            let notes: Vec<Value> = store.search(&query)?.iter().take(limit).map(|note| json!({ "id": note.id, "title": note.label(), "editedAt": note.edited_at })).collect();
            json!(notes)
        }
        ("GET", ["notes", id]) => whole(store, &store.note(id)?)?,
        ("POST", ["notes"]) => {
            let mut input = NoteInput { id: uuid::Uuid::new_v4().to_string(), ..Default::default() };
            let note = write_note(store, &mut input, body, now)?;
            whole(store, &note)?
        }
        ("PATCH", ["notes", id]) => {
            let note = store.note(id)?;
            if note.is_deleted {
                return wrong("This note is in the trash.".into());
            }
            let mut input = NoteInput { id: note.id, title: note.title, body: note.body, is_pinned: note.is_pinned, priority: note.priority, deadline: note.deadline, reminder: note.reminder, tag_ids: note.tag_ids, group_id: note.group_id };
            let note = write_note(store, &mut input, body, now)?;
            whole(store, &note)?
        }
        ("DELETE", ["notes", id]) => {
            store.note(id)?;
            store.move_to_trash(id, now)?;
            json!({ "id": id })
        }
        ("POST", ["groups"]) => {
            let id = group(store, &text("name"), now)?;
            json!({ "id": id, "name": store.group(&id)?.name })
        }
        ("POST", ["projects"]) => {
            let project = Project { name: text("name"), description: text("description"), start: day_of(now), deadline: day(&body["deadline"])?, hours: 6.0, ..Default::default() };
            if project.name.trim().is_empty() {
                return wrong("The project needs a name.".into());
            }
            json!({ "id": store.save_project(&project, now)?, "name": project.name })
        }
        ("GET", ["tasks"]) => {
            let wanted = request.query.get("project").filter(|name| !name.is_empty()).map(|name| project(store, name)).transpose()?;
            // Checklists may have changed since somebody looked at the project.
            for project in store.projects()?.iter().filter(|project| wanted.as_ref().is_none_or(|wanted| wanted.id == project.id)) {
                store.take_tasks(&project.id, now)?;
            }
            store.tasks(wanted.as_ref().map(|project| project.id.as_str()))?.iter().map(show_task).collect()
        }
        ("POST", ["tasks"]) => {
            let mut task = Task { project_id: project(store, &text("project"))?.id, ..Default::default() };
            change_task(&mut task, body, now)?;
            let id = store.save_task(&task, now)?;
            store.task(&id)?.as_ref().map(show_task).unwrap_or_default()
        }
        ("PATCH", ["tasks", id]) => {
            let Some(mut task) = store.task(id)? else { return Ok(None) };
            change_task(&mut task, body, now)?;
            store.save_task(&task, now)?;
            show_task(&task)
        }
        ("DELETE", ["tasks", id]) => {
            if store.task(id)?.is_none() {
                return Ok(None);
            }
            store.delete_task(id, now)?;
            json!({ "id": id })
        }
        ("GET", ["tags"]) => store.tags()?.iter().map(|tag| json!({ "id": tag.id, "name": tag.name })).collect(),
        ("GET", ["groups"]) => store.groups()?.iter().map(|group| json!({ "id": group.id, "name": group.name })).collect(),
        ("GET", ["projects"]) => store.projects()?.iter().map(|project| json!({ "id": project.id, "name": project.name, "description": project.description, "deadlineDay": project.deadline })).collect(),
        ("GET", ["workflows"]) => store.flows()?.iter().map(|flow| json!({ "id": flow.id, "name": flow.name, "on": flow.is_on })).collect(),
        ("POST", ["workflows", name, "run"]) => {
            let Some(flow) = store.flows()?.into_iter().find(|flow| flow.id == *name || flow.name == *name) else { return Ok(None) };
            store.happen(Happened { what: What::Manual(flow.id), note: body["note"].as_str().map(str::to_owned), depth: 0 });
            json!({ "started": true })
        }
        ("POST" | "GET", ["hooks", name]) => {
            let data = if request.method == "GET" { request.query.get("data").cloned().unwrap_or_default() } else { request.body.clone() };
            store.happen(Happened { what: What::Webhook(name.to_string(), data), note: None, depth: 0 });
            json!({ "received": true })
        }
        _ => return Ok(None),
    }))
}

fn wrong<T>(text: String) -> Result<T> {
    Err(task_core::Error(text))
}

/// Puts what a request says into a note and stores it. What it does not mention stays.
fn write_note(store: &mut Store, input: &mut NoteInput, body: &Value, now: Millis) -> Result<Note> {
    // Read first, so that a mistake leaves no new group or tag behind.
    let has = |name: &str| body.get(name).is_some();
    if let Some(title) = body["title"].as_str() {
        input.title = title.into();
    }
    if let Some(text) = body["text"].as_str() {
        if input.body.iter().any(|block| matches!(block.kind, BlockKind::Drawing | BlockKind::Mindmap | BlockKind::Embed)) {
            return wrong("This note has a drawing, a mind map or another note inside, which new text would remove. Use \"append\", or \"check\" and \"uncheck\".".into());
        }
        let old = std::mem::replace(&mut input.body, blocks(text));
        // Text cannot say an amount, so tasks that are still there keep theirs.
        for block in input.body.iter_mut().filter(|block| block.kind == BlockKind::Checklist) {
            if let Some(same) = old.iter().find(|other| other.kind == BlockKind::Checklist && other.text == block.text) {
                block.cells.clone_from(&same.cells);
            }
        }
    }
    if let Some(more) = body["append"].as_str() {
        input.body.extend(blocks(more));
    }
    input.body.extend(items(&body["items"])?);
    for (name, done) in [("check", true), ("uncheck", false)] {
        let texts = match &body[name] {
            Value::Array(all) => all.iter().filter_map(Value::as_str).collect(),
            Value::String(one) => vec![one.as_str()],
            _ => Vec::new(),
        };
        for text in texts {
            check(&mut input.body, text, done)?;
        }
    }
    if let Some(is_pinned) = body["pinned"].as_bool() {
        input.is_pinned = is_pinned;
    }
    if let Some(priority) = body.get("priority").filter(|priority| !priority.is_null()) {
        input.priority = serde_json::from_value(priority.clone()).map_err(|_| task_core::Error("A priority is none, low, medium or high.".into()))?;
    }
    if has("deadline") {
        input.deadline = moment(&body["deadline"], (23, 59))?;
    }
    if has("reminder") {
        input.reminder = moment(&body["reminder"], (9, 0))?;
    }
    let project = body["project"].as_str().filter(|name| !name.trim().is_empty()).map(|name| project(store, name)).transpose()?;
    if let Some(tags) = body["tags"].as_array() {
        input.tag_ids = tags.iter().filter_map(Value::as_str).map(|name| tag(store, name)).collect::<Result<_>>()?;
    }
    if has("group") {
        input.group_id = body["group"].as_str().filter(|name| !name.trim().is_empty()).map(|name| group(store, name, now)).transpose()?;
    }
    let note = store.save_note(input.clone(), now)?;
    if let Some(mut project) = project.filter(|project| !project.note_ids.contains(&note.id)) {
        project.note_ids.push(note.id.clone());
        store.save_project(&project, now)?;
    }
    Ok(note)
}

/// Tasks: only their text, or `{ "text", "amount", "done", "cells" }`.
fn items(value: &Value) -> Result<Vec<Block>> {
    let as_text = |value: &Value| match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    };
    value.as_array().into_iter().flatten().map(|item| {
        let text = item.as_str().or(item["text"].as_str()).unwrap_or_default().trim().to_owned();
        if text.is_empty() {
            return wrong("Every item needs a text.".into());
        }
        let mut cells = vec![as_text(&item["amount"])];
        cells.extend(item["cells"].as_array().into_iter().flatten().take(4).map(as_text));
        if cells.iter().all(String::is_empty) {
            cells.clear();
        }
        Ok(Block { kind: BlockKind::Checklist, text, checked: item["done"].as_bool().unwrap_or(false), cells })
    }).collect()
}

/// Checks the task or the cell with this text.
fn check(body: &mut [Block], text: &str, done: bool) -> Result<()> {
    let wanted = text.trim().to_lowercase();
    // The first that is not that way yet, because a text can be there twice.
    let mut is_there = false;
    for block in body {
        if block.kind == BlockKind::Checklist && block.text.trim().to_lowercase() == wanted {
            if block.checked != done {
                block.checked = done;
                return Ok(());
            }
            is_there = true;
        } else if let Some(mut table) = block.table() {
            for cell in table.rows.iter_mut().flatten().filter(|cell| cell.done.is_some() && cell.text.trim().to_lowercase() == wanted) {
                is_there = true;
                if cell.done != Some(done) {
                    cell.done = Some(done);
                    block.text = serde_json::to_string(&table)?;
                    return Ok(());
                }
            }
        }
    }
    if is_there { Ok(()) } else { wrong(format!("There is no check box with the text \"{text}\".")) }
}

/// "2027-01-31", "2027-01-31 18:00", the same with a time zone, or milliseconds.
fn moment(value: &Value, usual: (u32, u32)) -> Result<Option<Millis>> {
    let text = match value {
        Value::Null => return Ok(None),
        Value::Number(number) => return Ok(number.as_i64()),
        value => value.as_str().unwrap_or_default().trim(),
    };
    if text.is_empty() {
        return Ok(None);
    }
    if let Ok(time) = chrono::DateTime::parse_from_rfc3339(text) {
        return Ok(Some(time.timestamp_millis()));
    }
    let time = ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"].iter().find_map(|format| NaiveDateTime::parse_from_str(text, format).ok());
    let time = time.or_else(|| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?.and_hms_opt(usual.0, usual.1, 0));
    match time.and_then(|time| time.and_local_timezone(chrono::Local).earliest()) {
        Some(time) => Ok(Some(time.timestamp_millis())),
        None => wrong(format!("\"{text}\" is no time. Write it like 2027-01-31 or 2027-01-31 18:00.")),
    }
}

fn day_of(time: Millis) -> Day {
    let date = chrono::DateTime::from_timestamp_millis(time).unwrap_or_default().with_timezone(&chrono::Local).date_naive();
    (date - NaiveDate::default()).num_days()
}

fn day(value: &Value) -> Result<Option<Day>> {
    Ok(moment(value, (12, 0))?.map(day_of))
}

fn change_task(task: &mut Task, body: &Value, now: Millis) -> Result<()> {
    if let Some(title) = body["title"].as_str() {
        task.title = title.into();
    }
    if let Some(hours) = body["hours"].as_f64() {
        task.hours = hours.clamp(0.0, 10_000.0) as f32;
    }
    if let Some(progress) = body["progress"].as_u64() {
        task.progress = progress.min(100) as u8;
    }
    if let Some(done) = body["done"].as_bool().filter(|done| *done != task.is_done()) {
        task.progress = if done { 100 } else { 0 };
    }
    task.done_at = if task.is_done() { task.done_at.or(Some(now)) } else { None };
    if body.get("deadline").is_some() {
        task.deadline = day(&body["deadline"])?;
    }
    Ok(())
}

fn show_day(day: Option<Day>) -> Option<String> {
    Some((NaiveDate::default() + chrono::TimeDelta::days(day?.clamp(-100_000, 1_000_000))).to_string())
}

fn show_task(task: &Task) -> Value {
    json!({ "id": task.id, "project": task.project_id, "note": task.note_id, "title": task.title, "hours": task.hours, "progress": task.progress, "done": task.is_done(), "deadline": show_day(task.deadline) })
}

fn whole(store: &Store, note: &Note) -> Result<Value> {
    let tags: Vec<String> = store.tags()?.into_iter().filter(|tag| note.tag_ids.contains(&tag.id)).map(|tag| tag.name).collect();
    let group = note.group_id.as_ref().and_then(|id| store.group(id).ok()).map(|group| group.name);
    let markdown: Vec<_> = note.body.iter().map(Block::markdown).collect();
    let items: Vec<Value> = note.body.iter().filter(|block| block.kind == BlockKind::Checklist).map(|block| json!({ "text": block.text, "done": block.checked, "amount": block.cells.first(), "cells": block.cells.get(1..) })).collect();
    let show = |time: Option<Millis>| time.and_then(chrono::DateTime::from_timestamp_millis).map(|time| time.with_timezone(&chrono::Local).to_rfc3339());
    Ok(json!({
        "id": note.id, "title": note.title, "text": note.plain(), "markdown": markdown.join("\n"), "items": items, "tags": tags, "pinned": note.is_pinned, "priority": note.priority,
        "deadline": show(note.deadline), "reminder": show(note.reminder), "group": note.group_id, "groupName": group, "inTrash": note.is_deleted, "createdAt": note.created_at, "editedAt": note.edited_at,
    }))
}

/// By id, or by name without looking at upper and lower case.
fn is_named(id: &str, name: &str, wanted: &str) -> bool {
    id == wanted || name.trim().to_lowercase() == wanted.trim().to_lowercase()
}

fn project(store: &Store, name: &str) -> Result<Project> {
    match store.projects()?.into_iter().find(|project| is_named(&project.id, &project.name, name)) {
        Some(project) => Ok(project),
        None => wrong(format!("There is no project \"{name}\".")),
    }
}

fn group(store: &mut Store, name: &str, now: Millis) -> Result<String> {
    match store.groups()?.into_iter().find(|group| is_named(&group.id, &group.name, name)) {
        Some(group) => Ok(group.id),
        None => Ok(store.save_group(None, name, Vec::new(), now)?.id),
    }
}

fn tag(store: &Store, name: &str) -> Result<String> {
    match store.tags()?.into_iter().find(|tag| tag.name.to_lowercase() == name.trim().to_lowercase()) {
        Some(tag) => Ok(tag.id),
        None => store.save_tag(None, name, "#3F7CAC"),
    }
}

/// A part of a web page as a note that knows where it comes from.
pub fn clip(store: &mut Store, title: &str, url: &str, text: &str, now: Millis) -> Result<Note> {
    let title: String = if title.trim().is_empty() { url } else { title }.trim().chars().take(300).collect();
    let tag_ids = vec![tag(store, "Clipped")?];
    let note = store.save_note(NoteInput { id: uuid::Uuid::new_v4().to_string(), title: title.clone(), body: blocks(text), tag_ids, ..Default::default() }, now)?;
    if url.starts_with("http://") || url.starts_with("https://") {
        store.add_source(&note.id, "web", url, &title, now)?;
    }
    Ok(note)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn only_who_has_the_token_gets_in() {
        let folder = std::env::temp_dir().join(format!("task-api-{}", uuid::Uuid::new_v4()));
        let store = Store::open(&folder).unwrap();
        store.set_setting("apiToken", "secret").unwrap();
        let store = Arc::new(Mutex::new(store));
        let shared = store.clone();
        let server = Server::start(0, Arc::new(move |request, reply| drop(reply.send(answer(&mut shared.lock().unwrap(), &request, 5).0)))).unwrap();
        let port = server.port();
        let call = |head: &str, body: &str, host: &str| {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(stream, "{head} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Length: {}\r\nAuthorization: Bearer {}\r\n\r\n{body}", body.len(), if head.contains("evil") { "x" } else { "secret" }).unwrap();
            let mut all = String::new();
            stream.read_to_string(&mut all).unwrap();
            let (head, body) = all.split_once("\r\n\r\n").unwrap();
            (head[9..12].parse::<u16>().unwrap(), serde_json::from_str::<Value>(body).unwrap())
        };
        let (code, note) = call("POST /notes", r#"{"title": "Hi", "text": "One\n- [ ] Two", "tags": ["New"]}"#, "127.0.0.1");
        assert_eq!((code, note["tags"][0].as_str()), (200, Some("New")));
        let path = format!("/notes/{}", note["id"].as_str().unwrap());
        assert!(call(&format!("PATCH {path}"), r#"{"append": "Three"}"#, "localhost").1["text"].as_str().unwrap().contains("Three"));
        assert_eq!(call("GET /notes?q=thr%65e", "", "127.0.0.1").1.as_array().unwrap().len(), 1);
        assert_eq!(call("GET /notes?evil", "", "127.0.0.1").0, 401);
        assert_eq!(call("GET /notes", "", "pages.example").0, 403);
        assert_eq!(call("GET /nothing", "", "127.0.0.1").0, 404);
        clip(&mut store.lock().unwrap(), "Page", "https://example.com", "x", 5).unwrap();
        assert_eq!(store.lock().unwrap().sources(None).unwrap().len(), 1);
        // Everything a shopping list needs.
        let (code, list) = call("POST /notes", r#"{"title": "Buy", "text": "| Item | Buy |\n|---|---|\n| [ ] Servo | 6 |", "items": [{"text": "Tape", "amount": 2}, "Glue"], "group": "Workshop", "priority": "high", "deadline": "2027-02-01 18:00"}"#, "127.0.0.1");
        assert_eq!((code, list["groupName"].as_str(), list["items"][0]["amount"].as_str(), list["priority"].as_str()), (200, Some("Workshop"), Some("2"), Some("high")), "{list}");
        assert!(list["deadline"].as_str().unwrap().starts_with("2027-02-01T18:00"));
        let buy = format!("/notes/{}", list["id"].as_str().unwrap());
        let list = call(&format!("PATCH {buy}"), r#"{"check": ["servo", "Tape"], "group": null}"#, "127.0.0.1").1;
        assert!(list["markdown"].as_str().unwrap().contains("| [x] Servo | 6 |") && list["items"][0]["done"] == true && list["group"].is_null(), "{list}");
        let list = call(&format!("PATCH {buy}"), r#"{"text": "- [ ] Tape\n- [ ] Wire"}"#, "127.0.0.1").1;
        assert_eq!((list["items"][0]["amount"].as_str(), list["items"].as_array().unwrap().len()), (Some("2"), 2));
        for wrong in [r#"{"check": "nothing"}"#, r#"{"deadline": "soon"}"#, r#"{"priority": 7}"#, r#"{"items": [{}]}"#, r#"{"project": "none"}"#] {
            assert_eq!(call(&format!("PATCH {buy}"), wrong, "127.0.0.1").0, 400, "{wrong}");
        }
        assert_eq!(call("GET /notes?group=workshop", "", "127.0.0.1").1.as_array().unwrap().len(), 0);
        // Projects and their tasks.
        assert_eq!(call("POST /projects", r#"{"name": "Shed", "deadline": "2027-03-01"}"#, "127.0.0.1").0, 200);
        let (_, task) = call("POST /tasks", r#"{"project": "shed", "title": "Paint", "hours": 3, "deadline": "2027-02-01"}"#, "127.0.0.1");
        assert_eq!((task["hours"].as_f64(), task["deadline"].as_str()), (Some(3.0), Some("2027-02-01")), "{task}");
        assert_eq!(call(&format!("PATCH /tasks/{}", task["id"].as_str().unwrap()), r#"{"done": true}"#, "127.0.0.1").1["progress"], 100);
        call(&format!("PATCH {buy}"), r#"{"project": "Shed"}"#, "127.0.0.1");
        assert_eq!(call("GET /tasks?project=Shed", "", "127.0.0.1").1.as_array().unwrap().len(), 3);
        // The same for AI apps.
        let (_, answer) = call("POST /mcp", r#"{"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "search_notes", "arguments": {"q": "wire"}}}"#, "127.0.0.1");
        assert!(answer["result"]["content"][0]["text"].as_str().unwrap().contains("Buy"), "{answer}");
        assert_eq!(call("POST /mcp?evil", "{}", "127.0.0.1").0, 401);
        assert_eq!(call(&format!("DELETE {path}"), "", "127.0.0.1").0, 200);
        drop(server);
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
        drop(store);
        let _ = std::fs::remove_dir_all(folder);
    }
}
