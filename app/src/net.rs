//! Everything that takes long: web requests, scripts and AI. Runs on threads of its own.
//!
//! Requests go through the curl that is a part of Windows, so the app carries no TLS of its own.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use task_core::Language;

const NO_WINDOW: u32 = 0x0800_0000;
const MAX_OUTPUT: u64 = 16 << 20;
const SCRIPT_TIME: u64 = 120;

pub type Outcome = Result<String, String>;

fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    command.creation_flags(NO_WINDOW);
    command
}

/// Runs a program to its end. It is stopped after `seconds`.
fn run(mut command: Command, input: Vec<u8>, seconds: u64) -> Result<(bool, String, String), String> {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let (mut stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    std::thread::spawn(move || {
        // A program that does not want its input closes it.
        let _ = stdin.as_mut().map(|stdin| stdin.write_all(&input));
    });
    fn read(from: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut all = Vec::new();
            let _ = from.map(|from| from.take(MAX_OUTPUT).read_to_end(&mut all));
            all
        })
    }
    let (stdout, stderr) = (read(stdout), read(stderr));
    let start = Instant::now();
    let mut pause = 5;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if start.elapsed().as_secs() >= seconds {
            end(&mut child);
            return Err(format!("It took longer than {seconds} seconds and was stopped."));
        }
        std::thread::sleep(Duration::from_millis(pause));
        pause = (pause * 2).min(200);
    };
    let text = |thread: std::thread::JoinHandle<Vec<u8>>| String::from_utf8_lossy(&thread.join().unwrap_or_default()).into_owned();
    Ok((status.success(), text(stdout), text(stderr)))
}

/// Also ends what the program started.
fn end(child: &mut Child) {
    let _ = command("taskkill.exe").args(["/PID", &child.id().to_string(), "/T", "/F"]).output();
    let _ = child.wait();
}

// ------------------------------------------------------------------- web

#[derive(Default)]
pub struct Call<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub body: Option<&'a str>,
    pub key: &'a str,
    pub seconds: u64,
}

/// In quotes for the settings that curl reads, where nothing can end the quotes.
fn quoted(text: &str) -> String {
    let mut result = String::from("\"");
    for letter in text.chars() {
        match letter {
            '"' | '\\' => result.extend(['\\', letter]),
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '\t' => result.push_str("\\t"),
            '\0' => {}
            _ => result.push(letter),
        }
    }
    result + "\""
}

fn settings(call: &Call) -> Result<String, String> {
    let url = call.url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("The address has to start with http:// or https://".into());
    }
    let seconds = if call.seconds == 0 { 60 } else { call.seconds };
    let mut all = format!("silent\nshow-error\nlocation\ngloboff\nmax-redirs = 5\nconnect-timeout = 10\nmax-time = {seconds}\nproto = \"=http,https\"\nproto-redir = \"=http,https\"\nurl = {}\n", quoted(url));
    all += "write-out = \"\\n%{http_code}\"\n";
    if !call.method.is_empty() {
        all += &format!("request = {}\n", quoted(call.method));
    }
    // The key is not on the command line, where other programs could read it.
    if !call.key.is_empty() {
        all += &format!("header = {}\n", quoted(&format!("Authorization: Bearer {}", call.key)));
    }
    if let Some(body) = call.body.filter(|body| !body.is_empty()) {
        let kind = if body.trim_start().starts_with(['{', '[']) { "application/json" } else { "text/plain; charset=utf-8" };
        all += &format!("header = \"Content-Type: {kind}\"\ndata-raw = {}\n", quoted(body));
    }
    Ok(all)
}

pub fn request(call: &Call) -> Outcome {
    let settings = settings(call)?;
    let curl = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_default().join("System32/curl.exe");
    let mut curl = command(curl);
    // "-q" leaves out settings that the user has for curl.
    curl.args(["-q", "-K", "-"]);
    let is_local = ["http://127.0.0.1", "http://localhost", "http://[::1]"].iter().any(|own| call.url.starts_with(own));
    if is_local {
        curl.args(["--noproxy", "*"]);
    }
    let (is_ok, output, error) = run(curl, settings.into_bytes(), call.seconds.max(60) + 15)?;
    if !is_ok {
        let error = error.trim().trim_start_matches("curl: ").to_owned();
        return Err(if error.is_empty() { "The server did not answer.".into() } else { error });
    }
    let (body, code) = output.rsplit_once('\n').unwrap_or(("", &output));
    match code.parse::<u16>() {
        Ok(200..=299) => Ok(body.to_owned()),
        _ => Err(format!("The server answered {code}: {}", body.trim().chars().take(300).collect::<String>())),
    }
}

/// Title and text of a page, without what is around it.
pub fn read_page(url: &str) -> Result<(String, String), String> {
    let html = request(&Call { url, ..Default::default() })?;
    let (title, text) = page_text(&html);
    if text.trim().is_empty() {
        return Err("The page has no text that can be read without running it.".into());
    }
    Ok((if title.is_empty() { url.into() } else { title }, text))
}

/// Keeps headings and lists the way notes write them.
pub fn page_text(html: &str) -> (String, String) {
    // Pages often mark where their content is.
    let lower = html.to_ascii_lowercase();
    let part = |tag: &str| {
        let start = lower.find(&format!("<{tag}"))?;
        let end = lower.rfind(&format!("</{tag}>"))?;
        (end > start + 200).then(|| &html[start..end])
    };
    let title = lower.find("<title").and_then(|start| {
        let start = start + lower[start..].find('>')? + 1;
        Some(entities(html[start..start + lower[start..].find("</title")?].trim()))
    });
    let mut text = String::new();
    let mut skip: Option<String> = None;
    let mut rest = part("article").or_else(|| part("main")).unwrap_or(html);
    while !rest.is_empty() {
        let next = rest.find('<').unwrap_or(rest.len());
        if skip.is_none() {
            let words = entities(&rest[..next]);
            let starts = words.starts_with(char::is_whitespace);
            let ends = words.ends_with(char::is_whitespace);
            let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
            let is_line_start = text.is_empty() || text.ends_with(['\n', ' ']);
            if (starts || words.is_empty() && ends) && !is_line_start {
                text.push(' ');
            }
            text.push_str(&words);
            if ends && !words.is_empty() {
                text.push(' ');
            }
        }
        rest = &rest[next..];
        if rest.is_empty() {
            break;
        }
        if rest.starts_with("<!--") {
            rest = rest.find("-->").map_or("", |end| &rest[end + 3..]);
            continue;
        }
        let end = rest.find('>').map_or(rest.len(), |end| end + 1);
        let tag = rest[1..end].trim_end_matches('>');
        rest = &rest[end..];
        let (is_end, name) = tag.strip_prefix('/').map_or((false, tag), |tag| (true, tag));
        let name = name.split(|letter: char| !letter.is_ascii_alphanumeric()).next().unwrap_or_default().to_ascii_lowercase();
        if let Some(other) = &skip {
            if is_end && name == *other {
                skip = None;
            }
            continue;
        }
        let break_line = |text: &mut String, count: usize| {
            text.truncate(text.trim_end_matches([' ']).len());
            while !text.is_empty() && text.len() - text.trim_end_matches('\n').len() < count {
                text.push('\n');
            }
        };
        match name.as_str() {
            // Code has signs that only look like tags.
            "script" | "style" if !is_end => {
                let end = format!("</{name}");
                rest = (0..rest.len().saturating_sub(end.len())).find(|at| rest.as_bytes()[*at..*at + end.len()].eq_ignore_ascii_case(end.as_bytes())).map_or("", |at| &rest[at..]);
            }
            "noscript" | "svg" | "nav" | "head" | "footer" | "aside" | "form" | "template" | "button" | "iframe" if !is_end && !tag.ends_with('/') => skip = Some(name),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                break_line(&mut text, 2);
                if !is_end {
                    text.push_str(&"#".repeat(name[1..].parse().unwrap_or(1)));
                    text.push(' ');
                }
            }
            "li" if !is_end => {
                break_line(&mut text, 1);
                text.push_str("- ");
            }
            "p" | "blockquote" | "table" | "ul" | "ol" | "pre" | "figure" => break_line(&mut text, 2),
            "div" | "br" | "tr" | "section" | "header" | "li" => break_line(&mut text, 1),
            "td" | "th" if is_end => text.push_str("  "),
            _ => {}
        }
    }
    (title.unwrap_or_default(), text.trim().to_owned())
}

fn entities(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        result.push_str(&rest[..start]);
        rest = &rest[start..];
        let name = rest.char_indices().take(12).find(|(_, letter)| *letter == ';').map(|(end, _)| &rest[1..end]);
        let letter = name.and_then(|name| match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "ndash" => Some('–'),
            "mdash" => Some('—'),
            "hellip" => Some('…'),
            "rsquo" => Some('’'),
            "lsquo" => Some('‘'),
            "ldquo" => Some('“'),
            "rdquo" => Some('”'),
            "copy" => Some('©'),
            _ => {
                let number = name.strip_prefix('#')?;
                let number = number.strip_prefix(['x', 'X']).map_or_else(|| number.parse().ok(), |hex| u32::from_str_radix(hex, 16).ok());
                number.and_then(char::from_u32)
            }
        });
        match (letter, name) {
            (Some(letter), Some(name)) => {
                result.push(letter);
                rest = &rest[name.len() + 2..];
            }
            _ => {
                result.push('&');
                rest = &rest[1..];
            }
        }
    }
    result + rest
}

// --------------------------------------------------------------- scripts

/// Runs a script with the Python or Node that is installed. What it prints is the result.
pub fn script(language: Language, code: &str, input: &str) -> Outcome {
    let (programs, ending): (&[&str], _) = match language {
        Language::Python => (&["python", "py"], "py"),
        Language::JavaScript => (&["node"], "cjs"),
    };
    let path = std::env::temp_dir().join(format!("task-manager-{}.{ending}", uuid::Uuid::new_v4()));
    std::fs::write(&path, code).map_err(|e| e.to_string())?;
    let mut result = Err(format!("{language:?} is not installed, or Windows does not find it."));
    for program in programs {
        let mut command = command(program);
        command.arg(&path).env("PYTHONUTF8", "1").current_dir(std::env::temp_dir());
        match run(command, input.as_bytes().to_vec(), SCRIPT_TIME) {
            Ok((true, output, _)) => result = Ok(output),
            // The Microsoft Store has a Python that only says that it is not there.
            Ok((false, _, error)) if error.contains("Microsoft Store") => continue,
            Ok((false, output, error)) => {
                let error = if error.trim().is_empty() { output } else { error };
                let lines: Vec<&str> = error.trim().lines().collect();
                result = Err(lines[lines.len().saturating_sub(6)..].join("\n"));
            }
            Err(error) if error.contains("longer") => result = Err(error),
            Err(_) => continue,
        }
        break;
    }
    let _ = std::fs::remove_file(path);
    result
}

// -------------------------------------------------------------------- AI

/// A server that speaks like the one of OpenAI: llama.cpp, LM Studio, Ollama or one on the web.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ai {
    pub url: String,
    pub model: String,
    pub key: String,
}

impl Ai {
    pub fn new(settings: &std::collections::HashMap<String, String>) -> Self {
        let get = |name: &str| settings.get(name).cloned().unwrap_or_default();
        let url = get("aiUrl");
        Self { url: if url.is_empty() { LOCAL.into() } else { url }, model: get("aiModel"), key: get("aiKey") }
    }

    fn at(&self, path: &str) -> String {
        let base = self.url.trim().trim_end_matches('/');
        format!("{}/v1/{path}", base.trim_end_matches("/v1"))
    }

    pub fn models(&self) -> Result<Vec<String>, String> {
        let answer = request(&Call { url: &self.at("models"), key: &self.key, seconds: 10, ..Default::default() })?;
        let answer: Value = serde_json::from_str(&answer).map_err(|_| "This is not an AI server.")?;
        Ok(answer["data"].as_array().into_iter().flatten().filter_map(|model| Some(model["id"].as_str()?.to_owned())).collect())
    }

    /// The same, and starts the server for it if it has to.
    pub fn find_models(&self) -> Result<Vec<String>, String> {
        let _use = InUse::new();
        self.ready()?;
        self.models()
    }

    /// Starts the server of this computer if nobody answers and there is one to start. Belongs to an `InUse`.
    fn ready(&self) -> Result<(), String> {
        let is_local = ["http://127.0.0.1", "http://localhost"].iter().any(|own| self.url.starts_with(own));
        if !is_local || request(&Call { url: &self.at("models"), key: &self.key, seconds: 4, ..Default::default() }).is_ok() {
            return Ok(());
        }
        if self.url.trim_end_matches('/') != LOCAL || !has_llama() {
            return Err(format!("No AI server answers at {}.", self.url));
        }
        // Several questions at once start only one.
        let mut server = server();
        if server.llama.is_none() || self.models().is_err() {
            server.llama = None;
            server.llama = Some(start_llama(&self.url)?);
        }
        Ok(())
    }

    fn chosen(&self) -> Result<String, String> {
        match self.model.trim() {
            "" => self.models()?.into_iter().next().ok_or("The AI server has no model.".into()),
            model => Ok(model.into()),
        }
    }

    /// Messages are who says it ("system", "user", "assistant") and what.
    pub fn chat(&self, messages: &[(&str, &str)]) -> Outcome {
        let _use = InUse::new();
        self.ready()?;
        let messages: Vec<Value> = messages.iter().map(|(role, text)| json!({ "role": role, "content": text })).collect();
        let body = json!({ "model": self.chosen()?, "messages": messages, "temperature": 0.2, "stream": false }).to_string();
        let answer = request(&Call { method: "POST", url: &self.at("chat/completions"), body: Some(&body), key: &self.key, seconds: 900, ..Default::default() })?;
        let answer: Value = serde_json::from_str(&answer).map_err(|_| "The AI server sent something else than an answer.")?;
        let text = answer["choices"][0]["message"]["content"].as_str().ok_or("The AI did not answer.")?;
        // Some models think aloud first.
        let text = text.rsplit_once("</think>").map_or(text, |(_, text)| text).trim();
        if text.is_empty() { Err("The AI gave an empty answer.".into()) } else { Ok(text.into()) }
    }
}

/// Where a llama server that the app starts listens.
pub const LOCAL: &str = "http://127.0.0.1:9931";

/// The server that the app started, and how many questions need it right now.
struct Server {
    users: usize,
    llama: Option<Llama>,
}

static SERVER: Mutex<Server> = Mutex::new(Server { users: 0, llama: None });

fn server() -> MutexGuard<'static, Server> {
    SERVER.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// While one of these is there, the server stays on. It ends with the last one, so between two questions
/// it takes no memory at all.
pub struct InUse(());

impl InUse {
    pub fn new() -> Self {
        server().users += 1;
        InUse(())
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        let mut server = server();
        server.users -= 1;
        if server.users == 0 {
            server.llama = None;
        }
    }
}

/// Before the app ends.
pub fn stop_llama() {
    if let Ok(mut server) = SERVER.try_lock() {
        server.llama = None;
    }
}

/// The server of the Llama app or of llama.cpp. It ends together with this.
struct Llama(Child);

impl Drop for Llama {
    fn drop(&mut self) {
        end(&mut self.0);
    }
}

pub fn has_llama() -> bool {
    llama().is_some()
}

fn llama() -> Option<PathBuf> {
    let folders = std::env::var_os("PATH").unwrap_or_default();
    let mut names = std::env::split_paths(&folders).flat_map(|folder| ["llama.exe", "llama-server.exe"].map(|name| folder.join(name)));
    // The Llama app is there as a link that cannot be read, only started.
    names.find(|path| path.symlink_metadata().is_ok())
}

fn start_llama(url: &str) -> Result<Llama, String> {
    let program = llama().ok_or("No llama program was found. Install the Llama app or llama.cpp.")?;
    let port = url.trim_end_matches('/').rsplit(':').next().and_then(|port| port.parse::<u16>().ok()).ok_or("The address needs a port, like http://127.0.0.1:9931")?;
    let mut command = command(&program);
    if program.file_name().is_some_and(|name| name == "llama.exe") {
        command.arg("serve");
    }
    command.args(["--host", "127.0.0.1", "--port", &port.to_string(), "--jinja", "--models-max", "1", "--parallel", "1", "--reasoning-budget", "0"]);
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    if home.join(".llama/models").is_dir() {
        command.arg("--models-dir").arg(home.join(".llama/models"));
    }
    // The Llama app may keep its models elsewhere and only tells itself.
    let app = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default().join("Packages/HuggingFaceInc.LlamaApp_et8rgxdxvrbdj/LocalCache/Local/Llama/settings.json");
    let folder = std::fs::read_to_string(app).ok().and_then(|text| serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok()).and_then(|settings| Some(settings["CacheDirectory"].as_str()?.to_owned()));
    if let Some(folder) = folder.filter(|folder| !folder.is_empty()) {
        command.env("HF_HUB_CACHE", folder);
    }
    let child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    // Also if the app is killed.
    crate::system::end_with_app(&child);
    let mut llama = Llama(child);
    let ai = Ai { url: url.into(), ..Default::default() };
    for _ in 0..80 {
        std::thread::sleep(Duration::from_millis(500));
        if ai.models().is_ok() {
            return Ok(llama);
        }
        if llama.0.try_wait().is_ok_and(|status| status.is_some()) {
            return Err("The llama server ended right away. An older version may not know how to serve several models.".into());
        }
    }
    Err("The llama server did not answer within a minute.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_become_text() {
        let html = "<html><head><title>A &amp; B</title><style>x</style></head><body><nav>Menu</nav><h2>One</h2><p>Some <b>bold</b>\n text&#33; &unknown; & more</p><ul><li>a</li><li>b</li></ul><script>if (a < b) {}</script><!-- <p>no</p> --><div>End</div></body>";
        let (title, text) = page_text(html);
        assert_eq!(title, "A & B");
        assert_eq!(text, "## One\n\nSome bold text! &unknown; & more\n\n- a\n- b\n\nEnd");
        page_text("<p <<>> &#xZZ; <title");
        page_text("é<title>ü");
    }

    #[test]
    fn nothing_leaves_the_quotes_of_the_settings() {
        let all = settings(&Call { url: "http://x/\"\noutput = \"c:\\a", body: Some("a\"\\\nb"), ..Default::default() }).unwrap();
        assert!(all.contains(r#"url = "http://x/\"\noutput = \"c:\\a""#));
        assert!(all.contains(r#"data-raw = "a\"\\\nb""#));
        assert!(settings(&Call { url: "file:///c:/a", ..Default::default() }).is_err());
    }

    #[test]
    fn scripts_get_their_input() {
        let python = script(Language::Python, "import json,sys\nprint(json.load(sys.stdin)['title'].upper())", r#"{"title": "đi chợ"}"#);
        assert_eq!(python.unwrap().trim(), "ĐI CHỢ");
        let node = script(Language::JavaScript, "const d = JSON.parse(require('fs').readFileSync(0)); console.log(d.a + 1)", r#"{"a": 2}"#);
        assert_eq!(node.unwrap().trim(), "3");
        assert!(script(Language::Python, "raise ValueError('no')", "").unwrap_err().contains("ValueError: no"));
    }
}
