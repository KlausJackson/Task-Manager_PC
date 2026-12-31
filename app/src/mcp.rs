//! Lets AI apps work with the notes, over the Model Context Protocol.
//!
//! Every tool is a request to the local API, so both can do the same and one switch turns off both.
//! `task-manager.exe --mcp` speaks it over its standard input and output, for apps that start their servers.

use std::io::{BufRead, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};
use task_core::{encode, Store};

use crate::api::{self, Answer, Request};
use crate::system;

/// Starts only this, not the app.
pub const ARGUMENT: &str = "--mcp";
const VERSIONS: [&str; 4] = ["2025-06-18", "2025-11-25", "2025-03-26", "2024-11-05"];
const HINT: &str = "Notes, checklists and projects of the user in Task Manager. Look with search_notes before you change or repeat something. Text is Markdown: \"- [ ] milk\" is a task, and a Markdown table becomes a real table, with a check box in cells that begin with [ ]. For shopping lists use items with an amount, or a table.";

/// Name, what it does, its arguments and the ones that have to be there.
fn tools() -> Vec<(&'static str, &'static str, Value, &'static [&'static str])> {
    let text = |hint: &str| json!({ "type": "string", "description": hint });
    let words = |hint: &str| json!({ "type": "array", "items": { "type": "string" }, "description": hint });
    let items = json!({ "type": "array", "description": "Tasks with a check box, added at the end", "items": { "type": "object", "required": ["text"], "properties": {
        "text": { "type": "string" }, "amount": { "type": "string", "description": "How many, for example 6 or 2 m. Leave it out for an ordinary task" }, "done": { "type": "boolean" } } } });
    let time = |what: &str| json!({ "type": ["string", "null"], "description": format!("{what}, local time: 2027-01-31 or 2027-01-31 18:00. null takes it away") });
    let priority = json!({ "type": "string", "enum": ["none", "low", "medium", "high"] });
    let pinned = json!({ "type": "boolean" });
    vec![
        ("search_notes", "Finds notes by words in their title or text. Without words, the ones edited last.", json!({ "q": text("Words to find"), "group": text("Only in this group, by name"), "tag": text("Only with this tag, by name"), "limit": { "type": "integer", "minimum": 1, "maximum": 500 } }), &[]),
        ("read_note", "Everything in one note: its Markdown and its tasks.", json!({ "id": text("Id of the note") }), &["id"]),
        ("create_note", "Writes a new note.", json!({ "title": text("Title"), "text": text("Markdown"), "items": items, "group": text("Name of its group, which is made if it does not exist"), "project": text("Name of a project that takes its tasks"), "tags": words("Names of tags"), "priority": priority, "deadline": time("Deadline"), "reminder": time("When to remind"), "pinned": pinned }), &["title"]),
        ("change_note", "Changes a note. Only what is given changes.", json!({ "id": text("Id of the note"), "title": text("New title"), "append": text("Markdown to add at the end"), "text": text("Markdown in place of all text, tasks and tables. Not possible with drawings or mind maps inside"), "items": items, "check": words("Texts of tasks or table cells to check"), "uncheck": words("Texts of tasks or table cells to uncheck"), "group": json!({ "type": ["string", "null"], "description": "Name of a group, null for none" }), "project": text("Name of a project to add it to"), "tags": words("All tags it should have"), "priority": priority, "deadline": time("Deadline"), "reminder": time("When to remind"), "pinned": pinned }), &["id"]),
        ("trash_note", "Moves a note to the trash, where the user can restore it.", json!({ "id": text("Id of the note") }), &["id"]),
        ("list_groups", "All groups of notes.", json!({}), &[]),
        ("list_tags", "All tags.", json!({}), &[]),
        ("list_projects", "All projects.", json!({}), &[]),
        ("create_project", "Creates a project, which plans when its tasks will be done.", json!({ "name": text("Name"), "description": text("Description"), "deadline": time("Deadline") }), &["name"]),
        ("list_tasks", "Tasks of projects.", json!({ "project": text("Only of this project, by name or id") }), &[]),
        ("create_task", "Adds a task to a project. For a plain to-do list, use a note with items instead.", json!({ "project": text("Name or id of the project"), "title": text("What to do"), "hours": { "type": "number" }, "deadline": time("Deadline") }), &["project", "title"]),
        ("change_task", "Changes a task of a project.", json!({ "id": text("Id of the task"), "title": text("What to do"), "hours": { "type": "number" }, "progress": { "type": "integer", "minimum": 0, "maximum": 100 }, "done": { "type": "boolean" }, "deadline": time("Deadline") }), &["id"]),
    ]
}

/// The request of the local API that does what a tool promises.
fn request(name: &str, arguments: &Value) -> Option<Request> {
    let id = || encode(arguments["id"].as_str().unwrap_or_default());
    let (method, path) = match name {
        "search_notes" => ("GET", "/notes".to_owned()),
        "read_note" => ("GET", format!("/notes/{}", id())),
        "create_note" => ("POST", "/notes".into()),
        "change_note" => ("PATCH", format!("/notes/{}", id())),
        "trash_note" => ("DELETE", format!("/notes/{}", id())),
        "list_groups" => ("GET", "/groups".into()),
        "list_tags" => ("GET", "/tags".into()),
        "list_projects" => ("GET", "/projects".into()),
        "create_project" => ("POST", "/projects".into()),
        "list_tasks" => ("GET", "/tasks".into()),
        "create_task" => ("POST", "/tasks".into()),
        "change_task" => ("PATCH", format!("/tasks/{}", id())),
        _ => return None,
    };
    let mut request = Request { method: method.into(), path, ..Default::default() };
    if method == "GET" {
        let as_text = |value: &Value| value.as_str().map_or_else(|| value.to_string(), str::to_owned);
        request.query = arguments.as_object().into_iter().flatten().filter(|(name, value)| *name != "id" && !value.is_null()).map(|(name, value)| (name.clone(), as_text(value))).collect();
    } else {
        request.body = arguments.to_string();
    }
    Some(request)
}

/// Answers one message. Those without an id want no answer.
pub fn handle(message: &Value, ask: &mut dyn FnMut(Request) -> Answer) -> Option<Value> {
    if let Some(all) = message.as_array() {
        let answers: Vec<Value> = all.iter().filter(|one| one.is_object()).filter_map(|one| handle(one, ask)).collect();
        return (!answers.is_empty()).then(|| json!(answers));
    }
    let id = message.get("id").filter(|id| !id.is_null())?;
    let Some(method) = message["method"].as_str() else {
        return message.get("result").or(message.get("error")).is_none().then(|| error(id, -32600, "This is no request."));
    };
    let result = match method {
        "initialize" => {
            let wanted = message["params"]["protocolVersion"].as_str().unwrap_or_default();
            let version = VERSIONS.iter().find(|version| **version == wanted).unwrap_or(&VERSIONS[0]);
            json!({ "protocolVersion": version, "capabilities": { "tools": {} }, "serverInfo": { "name": "task-manager", "title": "Task Manager", "version": env!("CARGO_PKG_VERSION") }, "instructions": HINT })
        }
        "ping" => json!({}),
        "tools/list" => {
            let all: Vec<Value> = tools().into_iter().map(|(name, hint, properties, required)| {
                let is_reading = ["search_", "read_", "list_"].iter().any(|start| name.starts_with(start));
                json!({ "name": name, "description": hint, "inputSchema": { "type": "object", "properties": properties, "required": required }, "annotations": { "readOnlyHint": is_reading, "destructiveHint": matches!(name, "trash_note" | "change_note"), "openWorldHint": false } })
            }).collect();
            json!({ "tools": all })
        }
        "tools/call" => {
            let name = message["params"]["name"].as_str().unwrap_or_default();
            let none = json!({});
            let arguments = message["params"].get("arguments").filter(|arguments| arguments.is_object()).unwrap_or(&none);
            let Some((.., required)) = tools().into_iter().find(|tool| tool.0 == name) else { return Some(error(id, -32602, &format!("There is no tool \"{name}\"."))) };
            let missing = required.iter().find(|name| arguments[**name].as_str().is_none_or(|text| text.trim().is_empty()));
            let answer = match (missing, request(name, arguments)) {
                (Some(missing), _) => Answer(400, json!({ "error": format!("\"{missing}\" is missing.") })),
                (None, Some(request)) => ask(request),
                (None, None) => return Some(error(id, -32602, "There is no such tool.")),
            };
            let is_error = answer.0 >= 400;
            let text = answer.1["error"].as_str().filter(|_| is_error).map_or_else(|| answer.1.to_string(), str::to_owned);
            json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
        }
        _ => return Some(error(id, -32601, "This server cannot do that.")),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

pub fn error(id: &Value, code: i32, text: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": text } })
}

/// Reads messages line by line until the app that started this closes the pipe.
pub fn run(folder: &Path) -> std::io::Result<()> {
    let mut known = None;
    let mut output = std::io::stdout().lock();
    for line in std::io::stdin().lock().split(b'\n') {
        let line = line?;
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let answer = match serde_json::from_slice::<Value>(&line) {
            Ok(message) => handle(&message, &mut |request| pass_on(folder, &mut known, &request)),
            Err(_) => Some(error(&Value::Null, -32700, "This is not JSON.")),
        };
        if let Some(answer) = answer {
            writeln!(output, "{answer}")?;
            output.flush()?;
        }
    }
    Ok(())
}

/// Gives a request to the app that has the data. It is started if it does not run.
fn pass_on(folder: &Path, known: &mut Option<(u16, String)>, request: &Request) -> Answer {
    let failed = |text: String| Answer(503, json!({ "error": text }));
    if let Some((port, token)) = known {
        // Only what never arrived or was refused is tried again, so nothing is done twice.
        match send(*port, token, request) {
            Ok(answer) if answer.0 != 401 => return answer,
            Err(error) if !is_closed(&error) => return failed(format!("Task Manager did not answer: {error}")),
            _ => {}
        }
    }
    let settings = match Store::open(folder).and_then(|store| store.settings()) {
        Ok(settings) => settings,
        Err(error) => return failed(error.to_string()),
    };
    if settings.get("api").is_none_or(|value| value != "true") {
        return failed("Task Manager does not let other programs in. The user can turn that on in the app: Automation, Other programs, Let other programs in.".into());
    }
    let port = settings.get("apiPort").and_then(|port| port.parse().ok()).unwrap_or(api::PORT);
    let token = settings.get("apiToken").cloned().unwrap_or_default();
    let mut has_started = false;
    for _ in 0..60 {
        match send(port, &token, request) {
            Ok(answer) => {
                *known = Some((port, token));
                return answer;
            }
            Err(error) if !is_closed(&error) => return failed(format!("Task Manager did not answer: {error}")),
            Err(_) if !has_started => {
                has_started = true;
                if let Err(error) = system::start_in_tray(folder) {
                    return failed(format!("Task Manager could not be started: {error}"));
                }
            }
            Err(_) => {}
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    failed("Task Manager does not answer.".into())
}

/// Nobody listens there, so the request was not seen by anybody.
fn is_closed(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotConnected
}

fn send(port: u16, token: &str, request: &Request) -> std::io::Result<Answer> {
    let address = ([127, 0, 0, 1], port).into();
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2)).map_err(|error| std::io::Error::new(std::io::ErrorKind::NotConnected, error))?;
    stream.set_read_timeout(Some(Duration::from_secs(40)))?;
    let query: Vec<String> = request.query.iter().map(|(name, value)| format!("{}={}", encode(name), encode(value))).collect();
    let (method, path, body) = (&request.method, &request.path, &request.body);
    let target = if query.is_empty() { path.clone() } else { format!("{path}?{}", query.join("&")) };
    let head = format!("{method} {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    stream.write_all(&[head.as_bytes(), body.as_bytes()].concat())?;
    let mut all = Vec::new();
    stream.read_to_end(&mut all)?;
    let all = String::from_utf8_lossy(&all);
    let read = || {
        let (head, body) = all.split_once("\r\n\r\n")?;
        Some(Answer(head.split(' ').nth(1)?.parse().ok()?, serde_json::from_str(body).ok()?))
    };
    read().ok_or_else(|| std::io::ErrorKind::InvalidData.into())
}

/// What an app like Claude Desktop wants in its settings.
pub fn config() -> String {
    let exe = std::env::current_exe().unwrap_or_default().display().to_string();
    format!("{:#}", json!({ "mcpServers": { "task-manager": { "command": exe, "args": [ARGUMENT] } } }))
}

/// The line that adds it to Claude Code.
pub fn command() -> String {
    format!("claude mcp add --scope user task-manager -- \"{}\" {ARGUMENT}", std::env::current_exe().unwrap_or_default().display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_requests() {
        let mut asked = Vec::new();
        let mut call = |message: Value| handle(&message, &mut |request| {
            asked.push(format!("{} {} {:?} {}", request.method, request.path, request.query, request.body));
            Answer(200, json!({ "ok": true }))
        });
        assert_eq!(call(json!({ "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-03-26" } })).unwrap()["result"]["protocolVersion"], "2025-03-26");
        assert!(call(json!({ "method": "notifications/initialized" })).is_none());
        assert_eq!(call(json!({ "id": 2, "method": "nothing" })).unwrap()["error"]["code"], -32601);
        let all = call(json!({ "id": 3, "method": "tools/list" })).unwrap()["result"]["tools"].as_array().unwrap().clone();
        for tool in &all {
            let arguments = json!({ "id": "a/b", "title": "t", "name": "n", "project": "p" });
            let answer = call(json!({ "id": 4, "method": "tools/call", "params": { "name": tool["name"], "arguments": arguments } })).unwrap();
            assert_eq!(answer["result"]["isError"], false, "{tool}");
        }
        assert_eq!(call(json!({ "id": 5, "method": "tools/call", "params": { "name": "read_note" } })).unwrap()["result"]["isError"], true);
        assert_eq!(call(json!({ "id": 5, "method": "tools/call", "params": { "name": "x" } })).unwrap()["error"]["code"], -32602);
        assert_eq!(asked.len(), all.len());
        assert!(asked.iter().any(|line| line.starts_with("GET /notes/a%2Fb ")), "{asked:?}");
    }
}
