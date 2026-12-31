//! Workflows, what they did, the inbox, and how other programs reach the app.

use std::path::PathBuf;

use egui::{DragValue, RichText, Ui};
use task_core::{Condition, Field, Flow, Happened, Language, Note, NoteInput, Priority, Result, RunLog, Step, Store, Test, Trigger, What};

use super::theme::{bold, colors, icon, text};
use super::time::{ago, due};
use super::widgets::*;
use super::{now, offset, Action, Data, Part};
use crate::engine::language_name;
use crate::net::{self, Ai};
use crate::speech::{self, Voice};
use crate::{api, pdf};

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Flows,
    History,
    Inbox,
    Api,
}

#[derive(Default)]
pub struct Automation {
    tab: Tab,
    flows: Vec<Flow>,
    runs: Vec<RunLog>,
    voice: Voice,
    /// Where recordings are, and the ones that are there with their seconds.
    folder: PathBuf,
    recordings: Vec<(PathBuf, u32)>,
    /// The workflow that is being changed.
    form: Option<Flow>,
    /// What the AI makes a workflow of.
    wish: String,
    address: String,
    /// What is going on in the background.
    busy: Option<&'static str>,
    ai: Ai,
}

impl Part for Automation {
    fn load(&mut self, store: &Store) -> Result<()> {
        self.flows = store.flows()?;
        self.runs = store.runs(None, 100)?;
        let settings = store.settings()?;
        (self.ai, self.voice) = (Ai::new(&settings), Voice::new(&settings));
        self.folder = store.folder().join("recordings");
        let files = std::fs::read_dir(&self.folder).into_iter().flatten().flatten().map(|file| file.path());
        self.recordings = files.filter_map(|path| speech::length(&path).map(|seconds| (path, seconds))).collect();
        self.recordings.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(())
    }

    fn show(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            super::pages::title(ui, "Automation");
            ui.add_space(8.0);
            tab_row(ui, &[(Tab::Flows, "Workflows"), (Tab::History, "History"), (Tab::Inbox, "Inbox"), (Tab::Api, "Other programs")], &mut self.tab);
        });
        ui.add_space(8.0);
        scrolled(ui, |ui| {
            if let Some(busy) = self.busy {
                note_line(ui, busy);
            }
            match self.tab {
                Tab::Flows if self.form.is_some() => self.edit(ui, data, actions),
                Tab::Flows => self.list(ui, actions),
                Tab::History => self.history(ui),
                Tab::Inbox => self.inbox(ui, actions),
                Tab::Api => connections(ui, data, actions),
            }
        });
    }

    fn back(&mut self) -> bool {
        self.form.take().is_some()
    }

    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl Automation {
    fn list(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.horizontal_wrapped(|ui| {
            if button(ui, Kind::Primary, Some(icon::ADD), "New workflow").clicked() {
                self.form = Some(Flow { is_on: true, trigger: Trigger::NoteCreated, ..Default::default() });
            }
            let ready = button(ui, Kind::Plain, Some(icon::OPENED), "Start from an example");
            menu(&ready, |ui| {
                for flow in examples() {
                    if menu_choice(ui, None, &flow.name, false, true) {
                        self.form = Some(flow);
                    }
                }
            });
        });
        section(ui, "Say it in your own words", |ui| {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 110.0).max(120.0);
                ui.add(field(&mut self.wish, "Every Monday at 9, create a note called Week plan", 1000).desired_width(width));
                if button(ui, Kind::Plain, Some(icon::AI), "Make it").clicked() && !self.wish.trim().is_empty() && self.busy.is_none() {
                    self.busy = Some("The AI writes the workflow. You can check it before it is saved…");
                    let (ai, wish) = (self.ai.clone(), self.wish.clone());
                    actions.push(Action::work(
                        move || ai.chat(&[("system", LANGUAGE), ("user", &wish)]).and_then(|answer| read_flow(&answer)),
                        |part: Option<&mut Automation>, found, _| {
                            let Some(part) = part else { return Ok(None) };
                            part.busy = None;
                            match found {
                                Ok(flow) => part.form = Some(flow),
                                Err(error) => return Ok(Some(error)),
                            }
                            Ok(None)
                        },
                    ));
                }
            });
            note_line(ui, "Needs an AI model, which is set up on the Assistant page.");
        });
        if self.flows.is_empty() {
            return empty(ui, icon::PLAY, "No workflows yet", "They do things by themselves when something happens, for example when a note gets a tag.");
        }
        let mut form = None;
        for flow in &self.flows {
            section(ui, "", |ui| {
                ui.horizontal(|ui| {
                    if switch(ui, flow.is_on, &format!("{} is on", flow.name)).clicked() {
                        let mut flow = flow.clone();
                        flow.is_on = !flow.is_on;
                        actions.push(Action::change(move |store| store.save_flow(&flow, now(), offset()).map(drop)));
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new(&flow.name).font(bold(15.5)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(ui, icon::EDIT, &format!("Edit {}", flow.name), false).clicked() {
                            form = Some(flow.clone());
                        }
                        if icon_button(ui, icon::PLAY, &format!("Run {} now", flow.name), false).clicked() {
                            let id = flow.id.clone();
                            actions.push(Action::change_and_say(move |store| {
                                store.happen(Happened { what: What::Manual(id.clone()), note: None, depth: 0 });
                                Ok("Started. The history shows what it does.".into())
                            }));
                        }
                    });
                });
                let steps: Vec<String> = flow.steps.iter().map(step_name).collect();
                note_line(ui, &format!("{}  →  {}", self.when(&flow.trigger), steps.join(", ")));
                if let Some(at) = flow.next_at.filter(|_| flow.is_on) {
                    note_line(ui, &format!("Next: {}", due(at)));
                }
            });
        }
        if form.is_some() {
            self.form = form;
        }
    }

    fn when(&self, trigger: &Trigger) -> String {
        match trigger {
            Trigger::Manual => "When you start it".into(),
            Trigger::NoteCreated => "When a note is created".into(),
            Trigger::NoteChanged => "When a note was changed".into(),
            Trigger::TaskDone => "When a task is done".into(),
            Trigger::TagAdded { tag } if tag.is_empty() => "When a note gets a tag".into(),
            Trigger::TagAdded { tag } => format!("When a note gets the tag {tag}"),
            Trigger::ReminderDue => "When a reminder is due".into(),
            Trigger::Every { minutes } => format!("Every {minutes} minutes"),
            Trigger::Daily { hour, minute, days } if days.is_empty() || days.len() == 7 => format!("Every day at {hour:02}:{minute:02}"),
            Trigger::Daily { hour, minute, days } => {
                let names: Vec<&str> = days.iter().filter_map(|day| DAYS.get(*day as usize).copied()).collect();
                format!("{} at {hour:02}:{minute:02}", names.join(", "))
            }
            Trigger::File { folder, pattern } => format!("When a file{} arrives in {folder}", if pattern.is_empty() { String::new() } else { format!(" with \"{pattern}\" in its name") }),
            Trigger::Webhook { name } => format!("When the webhook {name} is called"),
            Trigger::After { flow } => format!("After {}", self.flows.iter().find(|other| other.id == *flow).map_or("another workflow", |flow| &flow.name)),
            Trigger::Start => "When Task Manager starts".into(),
        }
    }

    fn edit(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>) {
        let Some(mut form) = self.form.take() else { return };
        let mut is_done = false;
        section(ui, if form.id.is_empty() { "New workflow" } else { "Workflow" }, |ui| {
            ui.add(field(&mut form.name, "Name", 100).desired_width(360.0));
        });
        section(ui, "When", |ui| self.trigger(ui, &mut form.trigger, data));
        section(ui, "Only if", |ui| {
            let mut gone = None;
            for (index, condition) in form.conditions.iter_mut().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    choose(ui, &mut condition.field, &Field::ALL);
                    choose(ui, &mut condition.test, &Test::ALL);
                    ui.add(field(&mut condition.value, "Value", 500).desired_width(200.0));
                    if icon_button(ui, icon::TRASH, "Remove this condition", false).clicked() {
                        gone = Some(index);
                    }
                });
            }
            if let Some(index) = gone {
                form.conditions.remove(index);
            }
            ui.horizontal(|ui| {
                if button(ui, Kind::Plain, Some(icon::ADD), "Add a condition").clicked() {
                    form.conditions.push(Condition::default());
                }
                if form.conditions.len() > 1 {
                    choose(ui, &mut form.any, &[(false, "All have to be true"), (true, "One is enough")]);
                }
            });
        });
        section(ui, "Do", |ui| self.steps(ui, &mut form.steps, "steps", data));
        if !form.conditions.is_empty() {
            section(ui, "Otherwise", |ui| self.steps(ui, &mut form.otherwise, "otherwise", data));
        }
        note_line(ui, "In texts, {title}, {text}, {file}, {payload}, {output}, {date} and {time} are filled in. {output} is what the last script, request or AI said.");
        note_line(ui, "While a note is open for editing, workflows wait with it until it is closed.");
        ui.horizontal(|ui| {
            if button(ui, Kind::Primary, None, "Save workflow").clicked() {
                let flow = form.clone();
                is_done = !flow.name.trim().is_empty() && !(flow.steps.is_empty() && flow.otherwise.is_empty());
                actions.push(Action::change(move |store| store.save_flow(&flow, now(), offset()).map(drop)));
            }
            is_done |= button(ui, Kind::Plain, None, "Cancel").clicked();
            if !form.id.is_empty() && button(ui, Kind::Danger, Some(icon::TRASH), "Delete").clicked() {
                let id = form.id.clone();
                actions.push(Action::ask("Delete this workflow?", "Its history is deleted too.", "Delete", Action::change(move |store| store.delete_flow(&id))));
                is_done = true;
            }
        });
        if !is_done {
            self.form = Some(form);
        }
    }

    fn trigger(&self, ui: &mut Ui, trigger: &mut Trigger, data: &Data) {
        let all = [
            Trigger::NoteCreated, Trigger::NoteChanged, Trigger::TaskDone, Trigger::TagAdded { tag: String::new() }, Trigger::ReminderDue, Trigger::Daily { hour: 9, minute: 0, days: vec![] },
            Trigger::Every { minutes: 60 }, Trigger::File { folder: String::new(), pattern: String::new() }, Trigger::Webhook { name: "my-hook".into() }, Trigger::After { flow: String::new() }, Trigger::Start, Trigger::Manual,
        ];
        let name = |trigger: &Trigger| match trigger {
            Trigger::Manual => "You start it",
            Trigger::NoteCreated => "A note is created",
            Trigger::NoteChanged => "A note was changed",
            Trigger::TaskDone => "A task is done",
            Trigger::TagAdded { .. } => "A note gets a tag",
            Trigger::ReminderDue => "A reminder is due",
            Trigger::Every { .. } => "Again and again",
            Trigger::Daily { .. } => "At a time of the day",
            Trigger::File { .. } => "A file arrives in a folder",
            Trigger::Webhook { .. } => "A webhook is called",
            Trigger::After { .. } => "Another workflow is done",
            Trigger::Start => "Task Manager starts",
        };
        ui.horizontal_wrapped(|ui| {
            let response = button(ui, Kind::Plain, Some(icon::OPENED), name(trigger));
            menu(&response, |ui| {
                for other in all {
                    let is_same = std::mem::discriminant(&other) == std::mem::discriminant(trigger);
                    if menu_choice(ui, None, name(&other), is_same, true) && !is_same {
                        *trigger = other;
                    }
                }
            });
            match trigger {
                Trigger::TagAdded { tag } => tag_field(ui, tag, data),
                Trigger::Every { minutes } => drop(ui.add(DragValue::new(minutes).range(1..=100_000).prefix("every ").suffix(" minutes"))),
                Trigger::Daily { hour, minute, days } => {
                    ui.add(DragValue::new(hour).range(0..=23).suffix(" h"));
                    ui.add(DragValue::new(minute).range(0..=59).suffix(" min"));
                    for (index, name) in DAYS.iter().enumerate() {
                        let is_in = days.contains(&(index as u8));
                        if button(ui, if is_in { Kind::On } else { Kind::Plain }, None, name).clicked() {
                            if is_in { days.retain(|day| *day != index as u8) } else { days.push(index as u8) }
                            days.sort();
                        }
                    }
                }
                Trigger::File { folder, pattern } => {
                    ui.add(field(folder, "Folder, like C:\\Users\\me\\Downloads", 500).desired_width(300.0));
                    ui.add(field(pattern, "Part of the name, like .pdf", 100).desired_width(190.0));
                }
                Trigger::Webhook { name } => {
                    ui.add(field(name, "Name", 60).desired_width(160.0));
                }
                Trigger::After { flow } => self.flow_field(ui, flow),
                _ => {}
            }
        });
        if matches!(trigger, Trigger::Webhook { .. }) {
            note_line(ui, "Turn on the local API under \"Other programs\". Its address is shown there.");
        }
    }

    fn flow_field(&self, ui: &mut Ui, id: &mut String) {
        let label = self.flows.iter().find(|flow| flow.id == *id).map_or("Choose a workflow", |flow| &flow.name);
        let response = button(ui, Kind::Plain, Some(icon::OPENED), label);
        menu(&response, |ui| {
            for flow in &self.flows {
                if menu_choice(ui, None, &flow.name, flow.id == *id, true) {
                    *id = flow.id.clone();
                }
            }
        });
    }

    fn steps(&self, ui: &mut Ui, steps: &mut Vec<Step>, id: &str, data: &Data) {
        let mut change = None;
        for (index, step) in steps.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{}.  {}", index + 1, step_name(step))).font(bold(14.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(ui, icon::TRASH, "Remove this step", false).clicked() {
                        change = Some((index, None));
                    }
                    if index > 0 && icon_button(ui, icon::UP, "Move up", false).clicked() {
                        change = Some((index, Some(index - 1)));
                    }
                });
            });
            ui.push_id((id, index), |ui| self.step(ui, step, data));
            ui.add_space(4.0);
        }
        match change {
            Some((index, Some(other))) => steps.swap(index, other),
            Some((index, None)) => drop(steps.remove(index)),
            None => {}
        }
        let response = button(ui, Kind::Plain, Some(icon::ADD), "Add a step");
        menu(&response, |ui| {
            let text = String::new;
            for step in [
                Step::CreateNote { title: text(), text: text() }, Step::Append { text: text() }, Step::AddTask { text: text() }, Step::AddTag { tag: text() }, Step::RemoveTag { tag: text() },
                Step::SetGroup { group: text() }, Step::SetPriority { priority: Priority::High }, Step::Pin, Step::Trash, Step::Remind { minutes: 60 }, Step::Notify { text: "{title}".into() },
                Step::Script { language: Language::Python, code: PYTHON.into() }, Step::Request { method: "POST".into(), url: text(), body: text() }, Step::Ai { prompt: "Summarize this note in three sentences:\n\n{text}".into() },
                Step::Open { target: text() }, Step::Run { flow: text() },
            ] {
                if menu_choice(ui, None, step_kind(&step), false, true) {
                    steps.push(step);
                }
            }
        });
    }

    fn step(&self, ui: &mut Ui, step: &mut Step, data: &Data) {
        let area = |ui: &mut Ui, value: &mut String, hint: &str, rows: usize| {
            let id = ui.next_auto_id();
            many_lines(ui, id, value, hint, rows, None);
        };
        match step {
            Step::CreateNote { title, text } => {
                ui.add(field(title, "Title", 300).desired_width(f32::INFINITY));
                area(ui, text, "Text. Lines with \"- [ ] \" become tasks.", 3);
            }
            Step::Append { text } => area(ui, text, "Text to add", 2),
            Step::AddTask { text } => drop(ui.add(field(text, "Task", 1000).desired_width(f32::INFINITY))),
            Step::AddTag { tag } | Step::RemoveTag { tag } => drop(ui.horizontal(|ui| tag_field(ui, tag, data))),
            Step::SetGroup { group } => drop(ui.add(field(group, "Name of the group", 100).desired_width(260.0))),
            Step::SetPriority { priority } => drop(ui.horizontal(|ui| choose(ui, priority, &[(Priority::None, "None"), (Priority::Low, "Low"), (Priority::Medium, "Medium"), (Priority::High, "High")]))),
            Step::Remind { minutes } => drop(ui.add(DragValue::new(minutes).range(1..=1_000_000).prefix("in ").suffix(" minutes"))),
            Step::Notify { text } => drop(ui.add(field(text, "What to say", 500).desired_width(f32::INFINITY))),
            Step::Script { language, code } => {
                ui.horizontal(|ui| {
                    let before = *language;
                    choose(ui, language, &[Language::Python, Language::JavaScript].map(|language| (language, language_name(language))));
                    let is_example = code.is_empty() || code == PYTHON || code == JAVASCRIPT;
                    if before != *language && is_example {
                        *code = if *language == Language::Python { PYTHON.into() } else { JAVASCRIPT.into() };
                    }
                });
                let id = ui.next_auto_id();
                many_lines(ui, id, code, "", 6, Some(super::theme::code(13.5)));
                note_line(ui, "Runs with all rights you have. What it prints becomes {output}.");
            }
            Step::Request { method, url, body } => {
                ui.horizontal(|ui| {
                    let names = ["GET", "POST", "PUT", "PATCH", "DELETE"];
                    let mut index = names.iter().position(|name| name == method).unwrap_or(0);
                    choose(ui, &mut index, &[0, 1, 2, 3, 4].map(|index| (index, names[index])));
                    *method = names[index].into();
                    ui.add(field(url, "https://…", 2000).desired_width(f32::INFINITY));
                });
                if method != "GET" {
                    area(ui, body, "{\"text\": \"{title}\"}", 2);
                }
            }
            Step::Ai { prompt } => area(ui, prompt, "What the AI should do", 3),
            Step::Open { target } => drop(ui.add(field(target, "File, folder, program or address", 1000).desired_width(f32::INFINITY))),
            Step::Run { flow } => drop(ui.horizontal(|ui| self.flow_field(ui, flow))),
            Step::Pin | Step::Trash => {}
        }
    }

    fn history(&mut self, ui: &mut Ui) {
        if self.runs.is_empty() {
            return empty(ui, icon::CLOCK, "Nothing ran yet", "Here you see what each workflow did.");
        }
        for run in &self.runs {
            section(ui, "", |ui| {
                let c = colors(ui);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if run.is_ok { icon::CHECK } else { icon::CLOSE }).font(super::theme::symbols(14.0)).color(if run.is_ok { c.primary } else { c.danger }));
                    ui.label(RichText::new(&run.flow).font(bold(14.5)));
                    ui.label(RichText::new(ago(run.started_at)).font(text(13.0)).color(c.muted));
                });
                note_line(ui, &run.log);
            });
        }
    }

    fn inbox(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        section(ui, "Bring something in", |ui| {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 130.0).max(120.0);
                let response = ui.add(field(&mut self.address, "Address of a web page", 2000).desired_width(width));
                let is_enter = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if (button(ui, Kind::Plain, Some(icon::WEB), "Save page").clicked() || is_enter) && !self.address.trim().is_empty() && self.busy.is_none() {
                    self.busy = Some("Reading the page…");
                    let mut url = std::mem::take(&mut self.address).trim().to_owned();
                    if !url.contains("://") {
                        url.insert_str(0, "https://");
                    }
                    let address = url.clone();
                    actions.push(Action::work(move || net::read_page(&url), move |part, found, store| {
                        done(part);
                        saved(found.map(|(title, text)| api::clip(store, &title, &address, &text, now())))
                    }));
                }
            });
            ui.horizontal_wrapped(|ui| {
                if button(ui, Kind::Plain, Some(icon::NOTE), "Comments of a PDF").clicked() && self.busy.is_none() {
                    self.busy = Some("Waiting for the PDF…");
                    actions.push(Action::work(
                        || pick("PDF", &["pdf"]).map(|path| pdf::marks(&path).map(|marks| (path, marks))),
                        |part, found, store| {
                            done(part);
                            let Some(found) = found else { return Ok(None) };
                            saved(found.and_then(|(path, marks)| {
                                let text = pdf::as_text(&marks);
                                if text.is_empty() { Err("Nobody left comments or marks in this PDF.".into()) } else { Ok(from_file(store, &path, "pdf", &text)) }
                            }))
                        },
                    ));
                }
            });
            note_line(ui, "For screenshots, open a note and choose Insert.");
        });
        self.meetings(ui, actions);
    }

    /// Recording, and writing down what was said.
    fn meetings(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors(ui);
        let is_free = self.busy.is_none() && speech::progress().is_none();
        section(ui, "Meetings and recordings", |ui| {
            match speech::recording() {
                Some((seconds, levels)) => {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                    ui.horizontal(|ui| {
                        super::chart::chip(ui, &format!("Recording {}", speech::clock(seconds)), c.danger);
                        for (name, level) in ["Microphone", "Computer"].into_iter().zip(levels) {
                            ui.label(RichText::new(name).font(text(13.0)).color(c.muted));
                            // Quiet voices should be seen as well.
                            super::chart::bar(ui, 70.0, level.sqrt(), c.primary);
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        for (label, kind) in [("Stop and write minutes", Some(true)), ("Stop and write everything down", Some(false)), ("Only stop", None)] {
                            if button(ui, if kind == Some(true) { Kind::Primary } else { Kind::Plain }, None, label).clicked() {
                                if let (Some(path), Some(is_meeting)) = (speech::stop(), kind) {
                                    self.write_down(move || Some(path.clone()), is_meeting, actions);
                                }
                                actions.push(Action::Refresh);
                            }
                        }
                    });
                    note_line(ui, "It goes on when the window is closed or another page is open. Quitting the app ends it, and the recording is kept.");
                }
                None => {
                    ui.horizontal_wrapped(|ui| {
                        if button(ui, Kind::Primary, Some(icon::OVAL), "Record a meeting").clicked() {
                            let path = self.folder.join(format!("Meeting {}.wav", super::time::local(now()).format("%Y-%m-%d %H.%M.%S")));
                            let result = std::fs::create_dir_all(&self.folder).map_err(|e| e.to_string()).and_then(|()| speech::record(path));
                            actions.push(result.map_or_else(|error| Action::Say(error, None), |()| Action::Refresh));
                        }
                        if is_free {
                            let response = button(ui, Kind::Plain, Some(icon::OPENED), "Audio or video file");
                            let mut kind = None;
                            menu(&response, |ui| {
                                for (label, is_meeting) in [("Write everything down…", false), ("Write minutes of a meeting…", true)] {
                                    if menu_item(ui, if is_meeting { icon::LIST } else { icon::TEXT }, label) {
                                        kind = Some(is_meeting);
                                    }
                                }
                            });
                            if let Some(is_meeting) = kind {
                                self.write_down(|| pick("Audio and video", &speech::FILES), is_meeting, actions);
                            }
                        }
                    });
                    note_line(ui, "Records your microphone and what the computer plays, so also the others in a call. Tell them that you record. Everything stays on this computer.");
                }
            }
            if let Some(part) = speech::progress() {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Writing down what was said, {part} %")).color(c.muted));
                    super::chart::bar(ui, 160.0, part as f32 / 100.0, c.primary);
                    if button(ui, Kind::Plain, None, "Stop writing").clicked() {
                        speech::cancel();
                    }
                });
            }
            if !self.voice.is_ready() {
                note_line(ui, "To write down what was said, choose the speech program on the Assistant page first. Recording works without it.");
            }
            for (path, seconds) in self.recordings.clone() {
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                ui.horizontal(|ui| {
                    ui.label(&name);
                    ui.label(RichText::new(speech::clock(seconds)).font(text(13.0)).color(c.muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(ui, icon::TRASH, &format!("Delete {name}"), false).clicked() {
                            let path = path.clone();
                            actions.push(Action::ask("Delete this recording?", "The notes that were made from it stay. This cannot be undone.", "Delete", Action::change(move |_| Ok(std::fs::remove_file(&path)?))));
                        }
                        if icon_button(ui, icon::PLAY, &format!("Listen to {name}"), false).clicked() {
                            actions.push(Action::OpenLink(path.display().to_string()));
                        }
                        if is_free {
                            for (label, is_meeting) in [("Everything", false), ("Minutes", true)] {
                                let path = path.clone();
                                if button(ui, Kind::Plain, None, label).on_hover_text("Makes a note of what was said").clicked() {
                                    self.write_down(move || Some(path.clone()), is_meeting, actions);
                                }
                            }
                        }
                    });
                });
            }
        });
    }

    fn write_down(&mut self, file: impl Fn() -> Option<PathBuf> + Send + Sync + 'static, is_meeting: bool, actions: &mut Vec<Action>) {
        self.busy = Some("Listening. The note appears when it is done, also if you go on with something else…");
        let (ai, voice) = (self.ai.clone(), self.voice.clone());
        actions.push(Action::work(
            move || {
                file().map(|path| {
                    let text = voice.transcribe(&path)?;
                    // Without an AI there is still everything that was said.
                    let minutes = is_meeting.then(|| minutes(&ai, &text));
                    Ok((path, text, minutes))
                })
            },
            |part, found: Option<std::result::Result<_, String>>, store| {
                done(part);
                match found {
                    None => Ok(None),
                    Some(Err(error)) => Ok(Some(error)),
                    Some(Ok((path, text, minutes))) => {
                        let (content, problem) = match minutes {
                            Some(Ok(minutes)) => (format!("{minutes}\n\n## Everything that was said\n{text}"), String::new()),
                            Some(Err(error)) => (text, format!(" The AI wrote no minutes: {error}")),
                            None => (text, String::new()),
                        };
                        let note = from_file(store, &path, "recording", &content)?;
                        Ok(Some(format!("Saved as \"{}\".{problem}", note.label())))
                    }
                }
            },
        ));
    }
}

/// A long meeting is more than most models can read at once, so they get it in parts.
fn minutes(ai: &Ai, text: &str) -> std::result::Result<String, String> {
    const PART: usize = 16_000;
    let _use = net::InUse::new(); // one server for all parts
    if text.len() <= PART {
        return ai.chat(&[("system", MEETING), ("user", text)]);
    }
    let mut parts = vec![String::new()];
    for line in text.lines() {
        if parts.last().is_some_and(|part| part.len() + line.len() > PART) {
            parts.push(String::new());
        }
        parts.last_mut().into_iter().for_each(|part| *part += &format!("{line}\n"));
    }
    let mut notes = String::new();
    for part in parts.iter().filter(|part| !part.trim().is_empty()) {
        notes += &ai.chat(&[("system", "This is a part of what was said in a meeting. Write down in short notes what was talked about, every decision, and every task with who does it until when. Answer in the language of the meeting."), ("user", part)])?;
        notes.push('\n');
    }
    ai.chat(&[("system", MEETING), ("user", &notes)])
}

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

const PYTHON: &str = "import json, sys\n\ndata = json.load(sys.stdin)  # note, file, payload, output, date, time\nprint(data[\"note\"][\"title\"] if data[\"note\"] else \"no note\")\n";
const JAVASCRIPT: &str = "// note, file, payload, output, date, time\nconst data = JSON.parse(require(\"fs\").readFileSync(0, \"utf8\"));\nconsole.log(data.note ? data.note.title : \"no note\");\n";

const MEETING: &str = "You write the minutes of a meeting from what was said. Answer in the language of the meeting, only with these parts: '## Summary' with a few sentences, '## Decisions' as a list, and '## Tasks' where every line starts with '- [ ] ' followed by who does what until when. Leave out what was not said.";

const LANGUAGE: &str = r#"You turn a wish into a workflow of a note app. Answer only with one JSON object, without explanations:
{"name": "...", "trigger": TRIGGER, "any": false, "conditions": [CONDITION], "steps": [STEP], "otherwise": [STEP]}
TRIGGER is one of {"on":"Manual"} {"on":"NoteCreated"} {"on":"NoteChanged"} {"on":"TaskDone"} {"on":"TagAdded","tag":"x"} {"on":"ReminderDue"} {"on":"Every","minutes":60} {"on":"Daily","hour":9,"minute":0,"days":[0]} (0 is Monday, an empty list is every day) {"on":"File","folder":"C:\\x","pattern":".pdf"} {"on":"Webhook","name":"x"} {"on":"Start"}
CONDITION is {"field":F,"test":T,"value":"x"} with F one of Title Text Tag Group Priority OpenTasks File Payload Output and T one of Contains Lacks Is Over Under
STEP is one of {"do":"CreateNote","title":"x","text":"x"} {"do":"Append","text":"x"} {"do":"AddTask","text":"x"} {"do":"AddTag","tag":"x"} {"do":"RemoveTag","tag":"x"} {"do":"SetGroup","group":"x"} {"do":"SetPriority","priority":"high"} (none low medium high) {"do":"Pin"} {"do":"Trash"} {"do":"Remind","minutes":60} {"do":"Notify","text":"x"} {"do":"Script","language":"Python","code":"x"} {"do":"Request","method":"POST","url":"https://x","body":"x"} {"do":"Ai","prompt":"x"} {"do":"Open","target":"x"}
Texts may contain {title} {text} {file} {payload} {output} {date} {time}. "conditions" and "otherwise" may be empty."#;

/// The AI may put words around it.
fn read_flow(answer: &str) -> std::result::Result<Flow, String> {
    let wrong = || "The AI did not answer with a workflow. Try to say it differently.".to_owned();
    let (start, end) = answer.find('{').zip(answer.rfind('}')).filter(|(start, end)| start < end).ok_or_else(wrong)?;
    let value: serde_json::Value = serde_json::from_str(&answer[start..=end]).map_err(|_| wrong())?;
    let name = value["name"].as_str().unwrap_or("New workflow").to_owned();
    let flow: Flow = serde_json::from_value(value).map_err(|_| wrong())?;
    Ok(Flow { name, is_on: true, ..flow })
}

fn done(part: Option<&mut Automation>) {
    if let Some(part) = part {
        part.busy = None;
    }
}

fn saved(found: std::result::Result<Result<Note>, String>) -> Result<Option<String>> {
    match found {
        Ok(note) => Ok(Some(format!("Saved as \"{}\".", note?.label()))),
        Err(error) => Ok(Some(error)),
    }
}

fn pick(name: &str, endings: &[&str]) -> Option<PathBuf> {
    rfd::FileDialog::new().add_filter(name, endings).pick_file()
}

fn new_note(store: &mut Store, title: &str, content: &str) -> Result<Note> {
    store.save_note(NoteInput { id: uuid::Uuid::new_v4().to_string(), title: title.into(), body: task_core::blocks(content), ..Default::default() }, now())
}

fn from_file(store: &mut Store, path: &std::path::Path, kind: &str, content: &str) -> Result<Note> {
    let title = path.file_stem().unwrap_or_default().to_string_lossy();
    let note = new_note(store, &title, content)?;
    store.add_source(&note.id, kind, &path.display().to_string(), &title, now())?;
    Ok(note)
}

fn choose<T: Clone + PartialEq>(ui: &mut Ui, value: &mut T, all: &[(T, &str)]) {
    let label = all.iter().find(|(other, _)| other == value).map_or("", |(_, name)| name);
    let response = button(ui, Kind::Plain, Some(icon::OPENED), label);
    menu(&response, |ui| {
        for (other, name) in all {
            if menu_choice(ui, None, name, other == value, true) {
                *value = other.clone();
            }
        }
    });
}

fn tag_field(ui: &mut Ui, tag: &mut String, data: &Data) {
    ui.add(field(tag, "Name of the tag", 50).desired_width(180.0));
    let response = icon_button(ui, icon::TAG, "Choose a tag", false);
    menu(&response, |ui| {
        for other in &data.tags {
            if menu_choice(ui, Some(Mark::tag(other)), &other.name, other.name == *tag, true) {
                *tag = other.name.clone();
            }
        }
    });
}

fn step_kind(step: &Step) -> &'static str {
    match step {
        Step::CreateNote { .. } => "Create a note",
        Step::Append { .. } => "Add text to the note",
        Step::AddTask { .. } => "Add a task to the note",
        Step::AddTag { .. } => "Add a tag",
        Step::RemoveTag { .. } => "Remove a tag",
        Step::SetGroup { .. } => "Move to a group",
        Step::SetPriority { .. } => "Set the priority",
        Step::Pin => "Pin the note",
        Step::Trash => "Move the note to the trash",
        Step::Remind { .. } => "Set a reminder",
        Step::Notify { .. } => "Tell me",
        Step::Script { .. } => "Run a script",
        Step::Request { .. } => "Call a web address",
        Step::Ai { .. } => "Ask the AI",
        Step::Open { .. } => "Open something",
        Step::Run { .. } => "Start another workflow",
    }
}

fn step_name(step: &Step) -> String {
    match step {
        Step::AddTag { tag } if !tag.is_empty() => format!("Add the tag {tag}"),
        Step::SetGroup { group } if !group.is_empty() => format!("Move to the group {group}"),
        Step::CreateNote { title, .. } if !title.is_empty() => format!("Create the note \"{title}\""),
        _ => step_kind(step).into(),
    }
}

fn examples() -> Vec<Flow> {
    let new = |name: &str, trigger, steps| Flow { name: name.into(), is_on: true, trigger, steps, ..Default::default() };
    let mut invoices = new("Sort invoices", Trigger::NoteChanged, vec![Step::AddTag { tag: "Money".into() }, Step::SetPriority { priority: Priority::High }]);
    invoices.conditions = vec![Condition { field: Field::Text, test: Test::Contains, value: "invoice".into() }];
    let mut finished = new("Celebrate finished lists", Trigger::TaskDone, vec![Step::AddTag { tag: "Done".into() }, Step::Notify { text: "Everything in {title} is done".into() }]);
    finished.conditions = vec![Condition { field: Field::OpenTasks, test: Test::Is, value: "0".into() }];
    vec![
        new("Week plan", Trigger::Daily { hour: 9, minute: 0, days: vec![0] }, vec![Step::CreateNote { title: "Week of {date}".into(), text: "## Goals\n- [ ] \n\n## Notes\n".into() }]),
        invoices,
        finished,
        new("New PDFs", Trigger::File { folder: std::env::var("USERPROFILE").unwrap_or_default() + "\\Downloads", pattern: ".pdf".into() }, vec![Step::CreateNote { title: "Read a PDF".into(), text: "- [ ] {file}".into() }]),
        new("Summarize saved pages", Trigger::TagAdded { tag: "Clipped".into() }, vec![Step::Ai { prompt: "Summarize this page in three sentences:\n\n{text}".into() }, Step::Append { text: "\n## Summary\n{output}".into() }]),
    ]
}

fn connections(ui: &mut Ui, data: &Data, actions: &mut Vec<Action>) {
    let is_on = data.setting("api") == Some("true");
    let port = data.setting("apiPort").and_then(|port| port.parse().ok()).unwrap_or(api::PORT);
    section(ui, "Local API", |ui| {
        ui.horizontal(|ui| {
            if switch(ui, is_on, "Let other programs in").clicked() {
                actions.push(Action::change(move |store| {
                    if store.settings()?.get("apiToken").is_none_or(String::is_empty) {
                        store.set_setting("apiToken", &uuid::Uuid::new_v4().simple().to_string())?;
                    }
                    store.set_setting("api", &(!is_on).to_string())
                }));
            }
            ui.label("Let other programs on this computer in");
        });
        note_line(ui, &format!("Only reachable from this computer, at http://127.0.0.1:{port}, and only with the token."));
    });
    let (Some(token), true) = (data.setting("apiToken"), is_on) else { return };
    let copy = |ui: &mut Ui, label: &str, value: String| {
        if button(ui, Kind::Plain, Some(icon::PASTE), label).clicked() {
            ui.ctx().copy_text(value);
        }
    };
    section(ui, "Token", |ui| {
        ui.horizontal_wrapped(|ui| {
            copy(ui, "Copy the token", token.into());
            if button(ui, Kind::Plain, Some(icon::RESTORE), "New token").on_hover_text("Programs with the old one are locked out").clicked() {
                actions.push(Action::Set("apiToken", uuid::Uuid::new_v4().simple().to_string()));
            }
        });
        note_line(ui, "Send it as the header \"Authorization: Bearer …\". It lets a program read and change all notes.");
    });
    section(ui, "AI apps (MCP)", |ui| {
        note_line(ui, "Lets an AI app find, write and change your notes and tasks. Paste one of these into it. No token is needed for them, but the switch above has to stay on. The app is started when it is needed.");
        ui.horizontal_wrapped(|ui| {
            copy(ui, "Copy for Claude Desktop", crate::mcp::config());
            copy(ui, "Copy the command for Claude Code", crate::mcp::command());
        });
        note_line(ui, &format!("Apps that ask for an address: http://127.0.0.1:{port}/mcp, with the token."));
    });
    section(ui, "What there is", |ui| {
        for line in [
            "GET /notes?q=words&group=name&tag=name&limit=50     GET /notes/id     DELETE /notes/id",
            "POST /notes  {title, text, items: [{text, amount, done}], group, project, tags,",
            "              priority, deadline, reminder, pinned}",
            "PATCH /notes/id  the same, and {append, check: [text], uncheck: [text]}",
            "GET /tags     GET /groups     GET /projects     GET /tasks?project=name     GET /workflows",
            "POST /groups  {name}     POST /projects  {name, description, deadline}",
            "POST /tasks  {project, title, hours, deadline}     PATCH /tasks/id  {title, hours, progress, done, deadline}",
            "DELETE /tasks/id     POST /mcp  for AI apps",
            "POST /workflows/name/run  {\"note\": id}     POST /hooks/name",
        ] {
            ui.label(RichText::new(line).font(super::theme::code(13.0)));
        }
    });
    section(ui, "Webhooks", |ui| {
        note_line(ui, "Everything that is sent to this address starts the workflows with that webhook. Replace \"name\".");
        copy(ui, "Copy the address", format!("http://127.0.0.1:{port}/hooks/name?token={token}"));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_becomes_a_workflow() {
        let flow = read_flow("Sure!\n```json\n{\"name\": \"Plan\", \"trigger\": {\"on\": \"Daily\", \"hour\": 9, \"minute\": 0, \"days\": [0]}, \"steps\": [{\"do\": \"CreateNote\", \"title\": \"Week\", \"text\": \"\"}, {\"do\": \"SetPriority\", \"priority\": \"high\"}]}\n```").unwrap();
        assert_eq!((flow.name.as_str(), flow.steps.len(), flow.is_on), ("Plan", 2, true));
        assert_eq!(flow.trigger, Trigger::Daily { hour: 9, minute: 0, days: vec![0] });
        assert!(read_flow("I cannot do that.").is_err() && read_flow("} {").is_err());
    }
}
