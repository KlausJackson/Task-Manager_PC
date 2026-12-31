//! Runs the workflows and what they need: folders that are watched, and the local API.
//!
//! Nothing of this exists until it is turned on.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use notify::RecommendedWatcher;
use task_core::{Happened, Job, Language, Millis, Next, Run, Store, Trigger, What};
use winit::event_loop::EventLoopProxy;

use crate::net::{self, Ai, Call, Outcome};
use crate::shell::Event;
use crate::ui::{clock, Request};
use crate::{api, system, toast, watch};

/// How long a new file is left alone, because it may still be written.
const FILE_REST: Duration = Duration::from_millis(1500);
const MAX_JOBS: usize = 4;

#[derive(Default)]
pub struct Engine {
    waiting: VecDeque<Run>,
    /// Runs whose slow step is being done on another thread.
    busy: HashMap<u64, Run>,
    last: u64,
    files: Vec<(PathBuf, Instant, u8)>,
    folders: (Vec<PathBuf>, Option<RecommendedWatcher>),
    server: Option<api::Server>,
    server_error: Option<String>,
    held: Vec<Happened>,
}

impl Engine {
    /// Starts and stops what the settings and workflows ask for.
    pub fn arrange(&mut self, store: &Store, proxy: &EventLoopProxy<Event>) {
        let settings = store.settings().unwrap_or_default();
        let is_on = |name: &str| settings.get(name).is_some_and(|value| value == "true");
        let mut folders: Vec<PathBuf> = store.flows().unwrap_or_default().into_iter().filter(|flow| flow.is_on).filter_map(|flow| match flow.trigger {
            Trigger::File { folder, .. } if !folder.trim().is_empty() => Some(PathBuf::from(folder.trim())),
            _ => None,
        }).collect();
        folders.sort();
        folders.dedup();
        if folders != self.folders.0 {
            let proxy = proxy.clone();
            let watcher = if folders.is_empty() { None } else { watch::folders(&folders, move |path| drop(proxy.send_event(Event::File(path)))) };
            self.folders = (folders, watcher);
        }
        let port = settings.get("apiPort").and_then(|port| port.parse().ok()).unwrap_or(api::PORT);
        if !is_on("api") {
            (self.server, self.server_error) = (None, None);
        } else if self.server.as_ref().is_none_or(|server| server.port() != port) {
            self.server = None;
            let proxy = proxy.clone();
            let ask = move |request, reply| drop(proxy.send_event(Event::Api(request, reply)));
            match api::Server::start(port, std::sync::Arc::new(ask)) {
                Ok(server) => (self.server, self.server_error) = (Some(server), None),
                Err(error) => self.server_error = Some(format!("The local API could not start at port {port}: {error}")),
            }
        }
    }

    pub fn take_error(&mut self) -> Option<String> {
        self.server_error.take()
    }

    pub fn file(&mut self, path: PathBuf) {
        if !self.files.iter().any(|(other, ..)| *other == path) && self.files.len() < 1000 {
            self.files.push((path, Instant::now() + FILE_REST, 0));
        }
    }

    pub fn next(&self) -> Option<Instant> {
        self.files.iter().map(|(_, at, _)| *at).min()
    }

    /// Looks at what happened and goes on with the runs. A note that is `open` belongs to the editor until it is closed.
    /// Returns whether something changed.
    pub fn work(&mut self, store: &mut Store, open: Option<&str>, proxy: &EventLoopProxy<Event>, now: Millis) -> bool {
        self.files.retain_mut(|(path, at, tries)| {
            if *at > Instant::now() {
                return true;
            }
            if !watch::is_ready(path) && *tries < 60 {
                (*at, *tries) = (Instant::now() + FILE_REST * 2, *tries + 1);
                return path.exists();
            }
            store.happen(Happened { what: What::File(path.display().to_string()), note: None, depth: 0 });
            false
        });
        let is_open = |note: &Option<String>| open.is_some() && note.as_deref() == open;
        let mut has_changed = false;
        // What a run does can start others. The depth of a chain is limited, this only guards the time.
        for _ in 0..200 {
            let mut happened = std::mem::take(&mut self.held);
            happened.extend(store.take_happened());
            for item in happened {
                // Somebody still writes. What was started by hand should not wait.
                if is_open(&item.note) && !matches!(item.what, What::Manual(_)) {
                    if !self.held.contains(&item) {
                        self.held.push(item);
                    }
                } else if let Ok(runs) = store.start_runs(&item, now) {
                    self.waiting.extend(runs);
                }
            }
            let next = self.waiting.iter().position(|run| !is_open(&run.context.note));
            let Some(mut run) = next.filter(|_| self.busy.len() < MAX_JOBS).and_then(|index| self.waiting.remove(index)) else { break };
            has_changed = true;
            let (date, time) = clock();
            if let Next::Wait(job) = store.advance(&mut run, now, (&date, &time)) {
                self.begin(run, job, store, proxy);
            }
        }
        has_changed
    }

    fn begin(&mut self, mut run: Run, job: Job, store: &Store, proxy: &EventLoopProxy<Event>) {
        match job {
            Job::Notify { title, text, note } => {
                let proxy = proxy.clone();
                let request = note.map_or(Request::Window, Request::Note);
                toast::show(&title, &text, move || drop(proxy.send_event(Event::Open(Some(request.clone())))));
                run.came(Ok(run.context.output.clone()));
                self.waiting.push_front(run);
            }
            Job::Open { target } => {
                run.came(system::open_file(std::path::Path::new(&target)).map(|()| String::new()).map_err(|e| e.to_string()));
                self.waiting.push_front(run);
            }
            job => {
                self.last += 1;
                let (id, proxy, ai) = (self.last, proxy.clone(), Ai::new(&store.settings().unwrap_or_default()));
                self.busy.insert(id, run);
                std::thread::spawn(move || drop(proxy.send_event(Event::JobDone(id, perform(&job, &ai)))));
            }
        }
    }

    pub fn done(&mut self, id: u64, result: Outcome) {
        if let Some(mut run) = self.busy.remove(&id) {
            run.came(result);
            self.waiting.push_front(run);
        }
    }
}

fn perform(job: &Job, ai: &Ai) -> Outcome {
    match job {
        Job::Script { language, code, input } => net::script(*language, code, input),
        Job::Request { method, url, body } => net::request(&Call { method, url, body: Some(body), ..Default::default() }),
        Job::Ai { prompt } => ai.chat(&[("user", prompt)]),
        Job::Notify { .. } | Job::Open { .. } => Ok(String::new()),
    }
}

/// Which programs scripts can use.
pub fn language_name(language: Language) -> &'static str {
    match language {
        Language::Python => "Python",
        Language::JavaScript => "JavaScript (Node)",
    }
}
