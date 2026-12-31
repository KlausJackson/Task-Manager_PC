//! Projects: their tasks, when everything will be done, and what would change that.

use std::collections::{BTreeMap, HashMap};

use egui::{pos2, vec2, Align2, CursorIcon, DragValue, Id, Rect, RichText, ScrollArea, Sense, Slider, Stroke, StrokeKind, Ui, WidgetType};
use task_core::{is_weekend, progress, schedule, Change, Day, Group, Milestone, Millis, NoteInput, NoteName, Plan, PlanData, Project, Result, Schedule, Store, Task};

use super::chart::*;
use super::theme::{bold, colors, icon, mix, tag_color, text, TAG_COLORS};
use super::widgets::*;
use super::dialogs::Confirm;
use super::{now, Action, Data, Many, Part};

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Tasks,
    Timeline,
    Graph,
    WhatIf,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Over {
    #[default]
    Projects,
    Compare,
    Workload,
}

#[derive(Default)]
pub struct Projects {
    all: Vec<Project>,
    tasks: HashMap<String, Vec<Task>>,
    plans: HashMap<String, Schedule>,
    spent: Vec<(String, Option<String>, f32)>,
    clock: Option<(String, Option<String>, Millis)>,
    names: Vec<NoteName>,
    groups: Vec<Group>,
    over: Over,
    open: Option<String>,
    tab: Tab,
    milestones: Vec<Milestone>,
    kept: Vec<Plan>,
    form: Option<Project>,
    /// Notes and groups of the open project that are selected, and where a range starts.
    picked: Vec<String>,
    anchor: Option<usize>,
    /// The task that is being changed.
    task: Option<Task>,
    fresh: String,
    find: String,
    milestone: (String, Option<Day>),
    change: Change,
    name: String,
}

impl Part for Projects {
    fn load(&mut self, store: &Store) -> Result<()> {
        self.all = store.projects()?;
        self.names = store.names()?;
        self.groups = store.groups()?;
        self.spent = store.time_spent(now())?;
        self.clock = store.clock()?;
        self.open.take_if(|id| !self.all.iter().any(|project| project.id == *id));
        self.tasks.clear();
        self.plans.clear();
        for project in &self.all {
            store.take_tasks(&project.id, now())?;
            let tasks = store.tasks(Some(&project.id))?;
            self.plans.insert(project.id.clone(), schedule(project, &tasks, this_day(), &Change::default()));
            self.tasks.insert(project.id.clone(), tasks);
        }
        let open = self.all.iter().find(|project| Some(&project.id) == self.open.as_ref());
        self.picked.retain(|id| open.is_some_and(|project| project.note_ids.contains(id) || project.group_ids.contains(id)));
        if let Some(id) = &self.open {
            self.milestones = store.milestones(id)?;
            self.kept = store.plans(id)?;
        }
        Ok(())
    }

    fn show(&mut self, ui: &mut Ui, _: &Data, actions: &mut Vec<Action>) {
        self.clock_line(ui, actions);
        match self.open.clone().and_then(|id| self.all.iter().find(|project| project.id == id).cloned()) {
            Some(project) => self.one(ui, project, actions),
            None => self.overview(ui, actions),
        }
    }

    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn back(&mut self) -> bool {
        !std::mem::take(&mut self.picked).is_empty() || self.task.take().is_some() || self.form.take().is_some() || self.open.take().is_some()
    }
}

impl Projects {
    fn clock_line(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some((project, task, since)) = &self.clock else { return };
        let name = task.as_ref().and_then(|id| self.tasks.get(project)?.iter().find(|task| task.id == *id)).map(|task| task.title.clone());
        let name = name.or_else(|| self.all.iter().find(|other| other.id == *project).map(|project| project.name.clone())).unwrap_or_default();
        ui.horizontal(|ui| {
            chip(ui, &format!("Clock runs: {name}, {} min", (now() - since) / 60_000), colors(ui).warn);
            if flat(ui, icon::BOX, "Stop", 80.0).clicked() {
                actions.push(Action::change(|store| store.stop_clock(now())));
            }
        });
    }

    // ----------------------------------------------------------- all of them

    fn overview(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            super::pages::title(ui, "Projects");
            ui.add_space(8.0);
            tab_row(ui, &[(Over::Projects, "All"), (Over::Compare, "Compare"), (Over::Workload, "Workload")], &mut self.over);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(super::cards::SCROLL_BAR);
                if button(ui, Kind::Primary, Some(icon::ADD), "New project").clicked() {
                    self.form = Some(Project { start: this_day(), hours: 6.0, ..Default::default() });
                }
            });
        });
        ui.add_space(8.0);
        scrolled(ui, |ui| {
            self.project_form(ui, actions);
            if self.all.is_empty() {
                if self.form.is_none() {
                    empty(ui, icon::PLAN, "No projects yet", "A project takes the checklists of its notes and groups and plans when everything will be done.");
                }
                return;
            }
            match self.over {
                Over::Projects => self.list(ui, actions),
                Over::Compare => self.compare(ui, actions),
                Over::Workload => self.workload(ui),
            }
        });
    }

    fn list(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let mut form = None;
        for project in &self.all {
            let tasks = &self.tasks[&project.id];
            let plan = &self.plans[&project.id];
            let c = colors(ui);
            let response = ui.scope(|ui| {
                section(ui, "", |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&project.name).font(bold(16.0)));
                        state(ui, project, tasks, plan);
                    });
                    ui.horizontal(|ui| {
                        let part = progress(tasks);
                        bar(ui, (ui.available_width() - 60.0).max(60.0), part / 100.0, c.primary);
                        ui.label(RichText::new(format!("{part:.0} %")).color(c.muted));
                    });
                    if let Some(line) = project.description.lines().next().filter(|line| !line.is_empty()) {
                        ui.label(one_line(ui, line, text(14.0), c.text, ui.available_width()));
                    }
                    note_line(ui, &summary(project, tasks, plan));
                });
            }).response;
            let response = ui.interact(response.rect, Id::new(("project", &project.id)), Sense::click());
            describe(&response, WidgetType::Button, &project.name);
            let mut is_opened = false;
            context_menu(&response, |ui| {
                is_opened = menu_item(ui, icon::PLAN, "Open");
                if menu_item(ui, icon::EDIT, "Edit") {
                    form = Some(project.clone());
                }
                if menu_item(ui, icon::NOTE, "New note in it") {
                    new_note(project, actions);
                }
                submenu(ui, icon::ADD, "Add notes", |ui| pick_notes(ui, project, false, &mut self.find, &self.names, &self.groups, actions));
                submenu(ui, icon::FOLDER, "Add groups", |ui| pick_notes(ui, project, true, &mut self.find, &self.names, &self.groups, actions));
                let runs = self.clock.as_ref().is_some_and(|(id, ..)| *id == project.id);
                if menu_item(ui, if runs { icon::BOX } else { icon::CLOCK }, if runs { "Stop the clock" } else { "Start the clock" }) {
                    let id = project.id.clone();
                    actions.push(Action::change(move |store| if runs { store.stop_clock(now()) } else { store.start_clock(&id, None, now()) }));
                }
                ui.separator();
                if menu_danger(ui, icon::TRASH, "Delete the project") {
                    actions.push(delete_project(project));
                }
            });
            if response.on_hover_cursor(CursorIcon::PointingHand).clicked() || is_opened {
                self.open = Some(project.id.clone());
                self.tab = Tab::Tasks;
                self.change = Change::default();
                (self.milestones, self.kept) = Default::default();
                actions.push(Action::Refresh);
            }
        }
        if form.is_some() {
            self.form = form;
        }
    }

    fn compare(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors(ui);
        section(ui, "", |ui| {
            let lines = self.all.iter().map(|project| {
                let (tasks, plan) = (&self.tasks[&project.id], &self.plans[&project.id]);
                let spent: f32 = self.spent.iter().filter(|(id, ..)| *id == project.id).map(|(.., hours)| hours).sum();
                let is_late = project.deadline.is_some_and(|deadline| plan.end > deadline) && plan.hours > 0.0;
                vec![
                    (project.name.clone(), None),
                    (format!("{:.0} %", progress(tasks)), None),
                    (format!("{} of {}", tasks.iter().filter(|task| task.is_done()).count(), tasks.len()), None),
                    (hours(plan.hours), None),
                    (hours(spent), None),
                    (if plan.hours > 0.0 { day_name(plan.end) } else { "–".into() }, is_late.then_some(c.danger)),
                    (project.deadline.map_or("–".into(), day_name), None),
                ]
            });
            if let Some(index) = table(ui, &["Project", "Progress", "Tasks", "Left", "Spent", "Done by", "Deadline"], &[80.0, 80.0, 70.0, 70.0, 110.0, 110.0], lines) {
                self.open = Some(self.all[index].id.clone());
                actions.push(Action::Refresh);
            }
        });
        section(ui, "Progress", |ui| {
            let values: Vec<_> = self.all.iter().enumerate().map(|(index, project)| (project.name.clone(), progress(&self.tasks[&project.id]), tag_color(TAG_COLORS[index % TAG_COLORS.len()]))).collect();
            rows(ui, &values, |value| format!("{value:.0} %"));
        });
    }

    fn workload(&mut self, ui: &mut Ui) {
        let mut load: BTreeMap<Day, f32> = BTreeMap::new();
        self.plans.values().flat_map(|plan| &plan.load).for_each(|(day, hours)| *load.entry(*day).or_default() += hours);
        let top = self.all.iter().map(|project| project.hours).fold(1.0, f32::max);
        section(ui, "Planned work of all projects", |ui| {
            note_line(ui, &format!("The stronger the color, the more hours. Red days have more than {} because projects overlap.", hours(top)));
            let last = load.keys().last().copied().unwrap_or_else(this_day).clamp(this_day() + 83, this_day() + 370);
            ScrollArea::horizontal().show(ui, |ui| heatmap(ui, &load, this_day(), last, top, |day, value| format!("{}: {}", day_name(day), hours(value))));
        });
        let full: Vec<_> = load.iter().filter(|(_, hours)| **hours > top + 0.01).take(20).collect();
        if !full.is_empty() {
            section(ui, "Too much on one day", |ui| {
                for (day, load) in full {
                    let who: Vec<&str> = self.all.iter().filter(|project| self.plans[&project.id].load.contains_key(day)).map(|project| project.name.as_str()).collect();
                    note_line(ui, &format!("{}: {} for {}", day_name(*day), hours(*load), who.join(", ")));
                }
            });
        }
    }

    fn project_form(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(form) = &mut self.form else { return };
        let mut is_done = false;
        section(ui, if form.id.is_empty() { "New project" } else { "Project" }, |ui| {
            ui.add(field(&mut form.name, "Name", 100).desired_width(360.0));
            many_lines(ui, Id::new("project description"), &mut form.description, "Description: what it is about, what the result should be", 2, None);
            ui.horizontal_wrapped(|ui| {
                let mut start = Some(form.start);
                if day_button(ui, "Starts", &mut start, false) {
                    form.start = start.unwrap_or(form.start);
                }
                day_button(ui, "Deadline", &mut form.deadline, true);
                ui.add(DragValue::new(&mut form.hours).range(0.25..=24.0).speed(0.05).max_decimals(2).custom_formatter(|hours, _| ((hours * 100.0).round() / 100.0).to_string()).suffix(" hours a day"));
                if button(ui, if form.weekends { Kind::On } else { Kind::Plain }, None, "Weekends too").clicked() {
                    form.weekends = !form.weekends;
                }
            });
            note_line(ui, "Checklists of these notes and groups become tasks. Checking them here or there is the same.");
            ui.horizontal_wrapped(|ui| {
                for (label, is_group) in [("Add a group", true), ("Add a note", false)] {
                    let response = button(ui, Kind::Plain, Some(icon::ADD), label);
                    let (find, names, groups) = (&mut self.find, &self.names, &self.groups);
                    menu(&response, |ui| {
                        let chosen = if is_group { &mut form.group_ids } else { &mut form.note_ids };
                        if let Some(id) = pick(ui, is_group, chosen, find, names, groups) {
                            toggle(chosen, id);
                        }
                    });
                }
            });
            ui.horizontal_wrapped(|ui| {
                let groups: Vec<_> = form.group_ids.iter().filter_map(|id| self.groups.iter().find(|group| group.id == *id)).map(|group| (group.id.clone(), group.name.clone(), icon::FOLDER)).collect();
                let notes: Vec<_> = form.note_ids.iter().filter_map(|id| self.names.iter().find(|note| note.id == *id)).map(|note| (note.id.clone(), title_or_untitled(&note.title).to_string(), icon::NOTE)).collect();
                for (id, name, symbol) in groups.into_iter().chain(notes) {
                    if pill(ui, Mark::Symbol(symbol), &name, "Remove", None).clicked() {
                        form.group_ids.retain(|other| *other != id);
                        form.note_ids.retain(|other| *other != id);
                    }
                }
            });
            ui.horizontal(|ui| {
                if button(ui, Kind::Primary, None, "Save").clicked() {
                    let form = form.clone();
                    is_done = !form.name.trim().is_empty();
                    actions.push(Action::change(move |store| store.save_project(&form, now()).map(drop)));
                }
                is_done |= button(ui, Kind::Plain, None, "Cancel").clicked();
                if !form.id.is_empty() && button(ui, Kind::Danger, Some(icon::TRASH), "Delete project").clicked() {
                    actions.push(delete_project(form));
                    is_done = true;
                }
            });
        });
        if is_done {
            self.form = None;
        }
    }

    // --------------------------------------------------------------- one

    fn one(&mut self, ui: &mut Ui, project: Project, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            if icon_button(ui, icon::BACK, "All projects", false).clicked() {
                self.open = None;
                self.task = None;
                self.form = None;
            }
            super::pages::title(ui, &project.name);
            if icon_button(ui, icon::EDIT, "Edit project", self.form.is_some()).clicked() {
                self.form = if self.form.is_some() { None } else { Some(project.clone()) };
            }
            if icon_button(ui, icon::TRASH, "Delete project", false).clicked() {
                actions.push(delete_project(&project));
            }
        });
        tab_row(ui, &[(Tab::Tasks, "Tasks"), (Tab::Timeline, "Timeline"), (Tab::Graph, "What waits for what"), (Tab::WhatIf, "What if")], &mut self.tab);
        ui.add_space(6.0);
        let (Some(tasks), Some(plan)) = (self.tasks.get(&project.id).cloned(), self.plans.get(&project.id).cloned()) else { return };
        scrolled(ui, |ui| {
            self.project_form(ui, actions);
            self.task_form(ui, &tasks, actions);
            match self.tab {
                Tab::Tasks => self.show_tasks(ui, &project, &tasks, &plan, actions),
                Tab::Timeline => self.timeline(ui, &project, &tasks, &plan, actions),
                Tab::Graph => self.graph(ui, &tasks, &plan),
                Tab::WhatIf => self.what_if(ui, &project, &tasks, &plan, actions),
            }
        });
    }

    fn show_tasks(&mut self, ui: &mut Ui, project: &Project, tasks: &[Task], plan: &Schedule, actions: &mut Vec<Action>) {
        let c = colors(ui);
        if !project.description.is_empty() {
            section(ui, "", |ui| ui.add(egui::Label::new(RichText::new(&project.description).font(text(14.5)).line_height(Some(23.0))).selectable(true).wrap()));
        }
        section(ui, "", |ui| {
            ui.horizontal_wrapped(|ui| {
                figure(ui, &format!("{:.0} %", progress(tasks)), "done", None);
                figure(ui, &hours(plan.hours), "of work left", None);
                if plan.hours > 0.0 {
                    let is_late = project.deadline.is_some_and(|deadline| plan.end > deadline);
                    figure(ui, &day_name(plan.end), "is when it can be done", is_late.then_some(c.danger));
                }
                if let Some(free) = plan.free {
                    let spare = free - plan.hours;
                    figure(ui, &hours(spare.abs()), if spare < 0.0 { "missing until the deadline" } else { "to spare until the deadline" }, (spare < 0.0).then_some(c.danger));
                }
                let spent: f32 = self.spent.iter().filter(|(id, ..)| *id == project.id).map(|(.., hours)| hours).sum();
                figure(ui, &hours(spent), "spent", None);
            });
            for text in advice(project, tasks, plan) {
                note_line(ui, &text);
            }
        });
        section(ui, "Tasks", |ui| {
            let response = ui.add(field(&mut self.fresh, "New task, then Enter", 300).desired_width(f32::INFINITY));
            if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) && !self.fresh.trim().is_empty() {
                let task = Task { project_id: project.id.clone(), title: std::mem::take(&mut self.fresh), ..Default::default() };
                actions.push(Action::change(move |store| store.save_task(&task, now()).map(drop)));
                response.request_focus();
            }
            for task in tasks {
                let slot = plan.slots.get(&task.id);
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                describe(&response, WidgetType::Button, &task.title);
                if response.hovered() || self.task.as_ref().is_some_and(|open| open.id == task.id) {
                    ui.painter().rect_filled(rect, c.round(7), c.hover);
                }
                let check = Rect::from_center_size(rect.left_center() + vec2(18.0, 0.0), vec2(20.0, 20.0));
                if check_at(ui, check, response.id.with("check"), task.is_done(), &format!("Done: {}", task.title)).clicked() {
                    let mut task = task.clone();
                    task.progress = if task.is_done() { 0 } else { 100 };
                    actions.push(Action::change(move |store| store.save_task(&task, now()).map(drop)));
                }
                let runs = self.clock.as_ref().is_some_and(|(_, id, _)| id.as_ref() == Some(&task.id));
                let delete = Rect::from_center_size(rect.right_center() - vec2(20.0, 0.0), vec2(30.0, 30.0));
                if icon_button_at(ui, delete, response.id.with("delete"), icon::TRASH, &format!("Delete: {}", task.title)).clicked() {
                    actions.push(delete_task(task));
                }
                let clock = delete.translate(vec2(-34.0, 0.0));
                if !task.is_done() && icon_button_at(ui, clock, response.id.with("clock"), if runs { icon::BOX } else { icon::PLAY }, if runs { "Stop the clock" } else { "Start the clock" }).clicked() {
                    let (project, id) = (project.id.clone(), task.id.clone());
                    actions.push(Action::change(move |store| if runs { store.stop_clock(now()) } else { store.start_clock(&project, Some(&id), now()) }));
                }
                let mut hint = Vec::new();
                if let Some(slot) = slot {
                    if task.progress > 0 {
                        hint.push(format!("{} %", task.progress));
                    }
                    hint.push(hours(task.hours));
                    hint.push(if slot.first == slot.last { day_name(slot.first) } else { format!("{} – {}", day_name(slot.first), day_name(slot.last)) });
                    if slot.is_critical && tasks.len() > 1 {
                        hint.push("critical".into());
                    }
                }
                let color = if slot.is_some_and(|slot| slot.is_late) { c.danger } else { c.muted };
                let hint = one_line(ui, &hint.join("  ·  "), text(13.0), color, rect.width() * 0.5);
                let right = clock.left() - 8.0 - hint.size().x;
                let title = one_line(ui, &task.title, text(14.5), if task.is_done() { c.muted } else { c.text }, right - rect.left() - 50.0);
                ui.painter().galley(pos2(rect.left() + 40.0, rect.center().y - title.size().y / 2.0), title, c.text);
                ui.painter().galley(pos2(right, rect.center().y - hint.size().y / 2.0), hint, c.muted);
                context_menu(&response, |ui| {
                    if menu_item(ui, icon::EDIT, "Edit") {
                        self.task = Some(task.clone());
                    }
                    if let Some(note) = task.note_id.clone().filter(|_| task.note_id.is_some() && menu_item(ui, icon::NOTE, "Open its note")) {
                        actions.push(Action::Edit(note));
                    }
                    ui.separator();
                    if menu_danger(ui, icon::TRASH, "Delete") {
                        actions.push(delete_task(task));
                    }
                });
                if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.task = Some(task.clone());
                }
            }
            if tasks.is_empty() {
                note_line(ui, "Write a task above, or add notes with checklists to the project below.");
            }
        });
        self.show_notes(ui, project, tasks, actions);
        section(ui, "Milestones", |ui| {
            for item in &self.milestones {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                    if check_at(ui, rect, Id::new(("milestone", &item.id)), item.done_at.is_some(), &format!("Reached: {}", item.name)).clicked() {
                        let mut item = item.clone();
                        item.done_at = if item.done_at.is_some() { None } else { Some(now()) };
                        actions.push(Action::change(move |store| store.save_milestone(&item)));
                    }
                    // What has to be done before it, going by the plan.
                    let open = plan.slots.values().filter(|slot| slot.last > item.due && item.done_at.is_none()).count();
                    let hint = if item.done_at.is_some() { "reached".into() } else { format!("{}{}", day_name(item.due), if open > 0 { format!("  ·  {} planned after it", count(open, "task")) } else { String::new() }) };
                    if removable(ui, &item.name, &hint) {
                        let id = item.id.clone();
                        actions.push(Action::change(move |store| store.delete_milestone(&id)));
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.add(field(&mut self.milestone.0, "New milestone", 100).desired_width(240.0));
                day_button(ui, "Day", &mut self.milestone.1, false);
                if button(ui, Kind::Plain, Some(icon::ADD), "Add").clicked() && !self.milestone.0.trim().is_empty() {
                    let item = Milestone { id: String::new(), project_id: project.id.clone(), name: std::mem::take(&mut self.milestone.0), due: self.milestone.1.unwrap_or(plan.end), done_at: None };
                    actions.push(Action::change(move |store| store.save_milestone(&item)));
                }
            });
        });
    }

    /// The notes and groups that belong to it.
    fn show_notes(&mut self, ui: &mut Ui, project: &Project, tasks: &[Task], actions: &mut Vec<Action>) {
        let c = colors(ui);
        section(ui, "Notes", |ui| {
            let groups = project.group_ids.iter().filter_map(|id| self.groups.iter().find(|group| group.id == *id)).map(|group| (group.id.clone(), group.name.clone(), true));
            let notes = project.note_ids.iter().filter_map(|id| self.names.iter().find(|note| note.id == *id)).map(|note| (note.id.clone(), title_or_untitled(&note.title).to_owned(), false));
            let items: Vec<(String, String, bool)> = groups.chain(notes).collect();
            // Notes that are in the trash are not in the list.
            self.picked.retain(|id| items.iter().any(|item| item.0 == *id));
            let chosen = |picked: &[String]| items.iter().filter(|item| picked.contains(&item.0)).cloned().collect::<Vec<_>>();
            // The same row for both, or the notes would move while they are being selected.
            ui.horizontal_wrapped(|ui| {
                if !self.picked.is_empty() {
                    ui.label(RichText::new(format!("{} selected", self.picked.len())).font(bold(14.0)));
                    if self.picked.len() < items.len() && button(ui, Kind::Plain, None, "Select all").clicked() {
                        self.picked = items.iter().map(|item| item.0.clone()).collect();
                    }
                    if button(ui, Kind::Plain, None, "Select none").clicked() {
                        self.picked.clear();
                    }
                    if button(ui, Kind::Danger, Some(icon::TRASH), "Remove…").clicked() {
                        actions.push(ask_to_remove(project, &chosen(&self.picked)));
                    }
                    return;
                }
                if button(ui, Kind::Plain, Some(icon::NOTE), "New note").clicked() {
                    new_note(project, actions);
                }
                for (label, is_group) in [("Add notes", false), ("Add groups", true)] {
                    let response = button(ui, Kind::Plain, Some(icon::ADD), label);
                    menu(&response, |ui| pick_notes(ui, project, is_group, &mut self.find, &self.names, &self.groups, actions));
                }
            });
            if !self.picked.is_empty() {
                let is_writing = ui.memory(|memory| memory.focused()).is_some();
                if !is_writing && !egui::Popup::is_any_open(ui.ctx()) && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Delete)) {
                    actions.push(ask_to_remove(project, &chosen(&self.picked)));
                }
            }
            let (pointer, press, modifiers) = ui.input(|input| (input.pointer.interact_pos(), input.pointer.press_origin(), input.modifiers));
            let is_more = modifiers.command || modifiers.shift;
            let mut pulled = None;
            let mut rects = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let (id, name, is_group) = (&item.0, item.1.as_str(), item.2);
                let is_picked = self.picked.contains(id);
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click_and_drag());
                rects.push(rect);
                describe(&response, WidgetType::Button, &format!("Open {name}"));
                if is_picked {
                    ui.painter().rect_filled(rect, c.round(7), mix(c.raised, c.primary, 0.14));
                } else if response.hovered() {
                    ui.painter().rect_filled(rect, c.round(7), c.hover);
                }
                let remove = Rect::from_center_size(rect.right_center() - vec2(20.0, 0.0), vec2(30.0, 30.0));
                if icon_button_at(ui, remove, response.id.with("remove"), icon::CLOSE, &format!("Remove {name}…")).clicked() {
                    actions.push(ask_to_remove(project, std::slice::from_ref(item)));
                }
                let check = Rect::from_center_size(rect.left_center() + vec2(18.0, 0.0), vec2(18.0, 18.0));
                let mut is_clicked = false;
                if !self.picked.is_empty() || ui.rect_contains_pointer(rect) {
                    is_clicked = check_at(ui, check, response.id.with("select"), is_picked, &format!("Select {name}")).clicked();
                } else {
                    ui.painter().text(check.center(), Align2::CENTER_CENTER, if is_group { icon::FOLDER } else { icon::NOTE }, super::theme::symbols(15.0), c.muted);
                }
                let own: Vec<&Task> = tasks.iter().filter(|task| task.note_id.as_ref() == Some(id)).collect();
                let hint = if is_group { "group".into() } else if own.is_empty() { String::new() } else { format!("{} of {} done", own.iter().filter(|task| task.is_done()).count(), count(own.len(), "task")) };
                let hint = one_line(ui, &hint, text(13.0), c.muted, 160.0);
                let right = remove.left() - 8.0 - hint.size().x;
                let title = one_line(ui, name, text(14.5), c.text, right - rect.left() - 50.0);
                ui.painter().galley(pos2(rect.left() + 40.0, rect.center().y - title.size().y / 2.0), title, c.text);
                ui.painter().galley(pos2(right, rect.center().y - hint.size().y / 2.0), hint, c.muted);
                let open = || if is_group { Action::ShowGroup(Some(id.clone())) } else { Action::Edit(id.clone()) };
                context_menu(&response, |ui| {
                    if menu_item(ui, icon::EDIT, "Open") {
                        actions.push(open());
                    }
                    if !is_group && menu_item(ui, icon::INFO, "Details") {
                        actions.push(Action::ShowDetails(id.clone()));
                    }
                    if menu_choice(ui, Some(Mark::Symbol(icon::CHECK)), "Select", is_picked, true) {
                        toggle(&mut self.picked, id.clone());
                    }
                    ui.separator();
                    let all = if is_picked { chosen(&self.picked) } else { vec![item.clone()] };
                    if menu_danger(ui, icon::TRASH, &if all.len() > 1 { format!("Remove {}…", count(all.len(), "item")) } else { "Remove…".into() }) {
                        actions.push(ask_to_remove(project, &all));
                    }
                });
                if response.dragged_by(egui::PointerButton::Primary) || response.drag_stopped() {
                    pulled = press.or(pointer).zip(pointer);
                }
                let is_opened = response.on_hover_cursor(CursorIcon::PointingHand).clicked();
                is_clicked |= is_opened && (is_more || !self.picked.is_empty());
                if is_clicked {
                    match self.anchor.filter(|_| modifiers.shift) {
                        Some(anchor) if anchor < items.len() => {
                            for item in &items[anchor.min(index)..=anchor.max(index)] {
                                if !self.picked.contains(&item.0) {
                                    self.picked.push(item.0.clone());
                                }
                            }
                        }
                        _ => toggle(&mut self.picked, id.clone()),
                    }
                    self.anchor = Some(index);
                } else if is_opened {
                    actions.push(open());
                }
            }
            // A frame over the rows selects them.
            if let Some((from, to)) = pulled.filter(|_| ui.input(|input| input.pointer.primary_down())) {
                let frame = Rect::from_two_pos(from, to);
                let touched = items.iter().zip(&rects).filter(|(_, rect)| rect.intersects(frame)).map(|(item, _)| item.0.clone());
                if is_more { self.picked.extend(touched.collect::<Vec<_>>()) } else { self.picked = touched.collect() }
                self.picked.sort();
                self.picked.dedup();
                ui.painter().rect(frame, 3, c.primary.gamma_multiply(0.12), Stroke::new(1.0, c.primary), StrokeKind::Inside);
            }
            if project.note_ids.is_empty() && project.group_ids.is_empty() {
                note_line(ui, "Nothing yet. Checklists in the notes and groups you add become tasks of the project.");
            }
        });
    }

    fn task_form(&mut self, ui: &mut Ui, tasks: &[Task], actions: &mut Vec<Action>) {
        let Some(form) = &mut self.task else { return };
        let mut is_done = false;
        section(ui, "Task", |ui| {
            ui.add(field(&mut form.title, "Name", 300).desired_width(f32::INFINITY));
            ui.horizontal_wrapped(|ui| {
                ui.add(DragValue::new(&mut form.hours).range(0.0..=10_000.0).speed(0.1).max_decimals(1).suffix(" h")).on_hover_text("How long it takes");
                ui.add(DragValue::new(&mut form.weight).range(0.0..=1000.0).speed(0.1).max_decimals(1).prefix("counts ")).on_hover_text("How much it counts for the progress of the project");
                ui.add(Slider::new(&mut form.progress, 0..=100).suffix(" % done"));
                day_button(ui, "Deadline", &mut form.deadline, true);
                let label = if form.needs.is_empty() { "Waits for…".into() } else { format!("Waits for {}", count(form.needs.len(), "task")) };
                let response = button(ui, Kind::Plain, Some(icon::LINK), &label);
                menu(&response, |ui| {
                    ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                        for other in tasks.iter().filter(|other| other.id != form.id) {
                            let is_in = form.needs.contains(&other.id);
                            if menu_choice(ui, None, &other.title, is_in, false) {
                                if is_in { form.needs.retain(|id| *id != other.id) } else { form.needs.push(other.id.clone()) }
                            }
                        }
                    });
                });
            });
            ui.horizontal(|ui| {
                if button(ui, Kind::Primary, None, "Save").clicked() {
                    let task = form.clone();
                    actions.push(Action::change(move |store| store.save_task(&task, now()).map(drop)));
                    is_done = true;
                }
                is_done |= button(ui, Kind::Plain, None, "Cancel").clicked();
                if let Some(note) = form.note_id.clone().filter(|_| form.note_id.is_some() && button(ui, Kind::Plain, Some(icon::NOTE), "Open note").clicked()) {
                    actions.push(Action::Edit(note));
                }
                if button(ui, Kind::Danger, Some(icon::TRASH), "Delete").clicked() {
                    // As it is stored, for the way back.
                    actions.extend(tasks.iter().find(|task| task.id == form.id).map(delete_task));
                    is_done = true;
                }
            });
        });
        if is_done {
            self.task = None;
        }
    }

    fn timeline(&mut self, ui: &mut Ui, project: &Project, tasks: &[Task], plan: &Schedule, actions: &mut Vec<Action>) {
        const ROW: f32 = 30.0;
        const NAMES: f32 = 190.0;
        let c = colors(ui);
        let mut open: Vec<&Task> = tasks.iter().filter(|task| plan.slots.contains_key(&task.id)).collect();
        if open.is_empty() {
            return empty(ui, icon::CHECK, "Nothing left to plan", "All tasks are done.");
        }
        open.sort_by_key(|task| (plan.slots[&task.id].first, plan.slots[&task.id].last));
        let baseline = self.kept.iter().find(|plan| plan.is_baseline).cloned();
        let first = this_day().min(open.iter().map(|task| plan.slots[&task.id].first).min().unwrap_or_else(this_day));
        let marks = self.milestones.iter().map(|item| item.due).chain(project.deadline);
        let last = marks.chain([plan.end]).max().unwrap_or(plan.end).min(first + 720) + 2;
        section(ui, "", |ui| {
            let width = ui.available_width() - NAMES;
            let step = (width / (last - first + 1) as f32).clamp(9.0, 40.0);
            let height = 46.0 + open.len() as f32 * ROW;
            let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 0.0), Sense::hover());
            ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(NAMES + step * (last - first + 1) as f32, height + 8.0), Sense::hover());
                let x = |day: Day| rect.left() + NAMES + (day - first) as f32 * step;
                let painter = ui.painter().clone();
                for day in first..=last {
                    let column = Rect::from_min_max(pos2(x(day), rect.top() + 22.0), pos2(x(day + 1), rect.top() + height));
                    if is_weekend(day) && !project.weekends {
                        painter.rect_filled(column, 0, c.hover);
                    }
                    let date = date_of(day);
                    let is_named = if step >= 24.0 { true } else { (day + 3).rem_euclid(7) == 0 };
                    if is_named {
                        let name = if step >= 24.0 && (day + 3).rem_euclid(7) != 0 { date.format("%-d").to_string() } else { date.format("%-d %b").to_string() };
                        painter.text(pos2(x(day) + 1.0, rect.top() + 2.0), Align2::LEFT_TOP, name, text(11.0), c.muted);
                    }
                    // How full the day is.
                    let load = plan.load.get(&day).copied().unwrap_or(0.0);
                    painter.rect_filled(Rect::from_min_size(pos2(x(day) + 1.0, rect.top() + 24.0), vec2(step - 2.0, 10.0)), 2, heat(c.hover_strong, c.primary, c.danger, load, project.hours));
                }
                for (index, task) in open.iter().enumerate() {
                    let slot = &plan.slots[&task.id];
                    let top = rect.top() + 46.0 + index as f32 * ROW;
                    let color = if slot.is_late { c.danger } else if slot.is_critical { c.warn } else { c.primary };
                    let shape = Rect::from_min_max(pos2(x(slot.first) + 1.0, top + 5.0), pos2(x(slot.last + 1) - 1.0, top + ROW - 9.0));
                    painter.rect_filled(shape, 4, color);
                    if let Some((from, to)) = baseline.as_ref().and_then(|plan| plan.data.days.get(&task.id)) {
                        let line = Rect::from_min_max(pos2(x((*from).max(first)), top + ROW - 7.0), pos2(x((*to + 1).max(first)), top + ROW - 4.0));
                        painter.rect_filled(line, 1, c.muted);
                    }
                    let response = ui.interact(Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), ROW)), Id::new(("bar", &task.id)), Sense::click());
                    describe(&response, WidgetType::Button, &task.title);
                    let slack = if slot.is_critical { "Any delay delays the project".into() } else { format!("Can wait {} without a delay", hours(slot.slack)) };
                    let tip = format!("{}\n{} – {}, {}\n{slack}", task.title, day_name(slot.first), day_name(slot.last), hours(task.hours));
                    if response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                        self.task = Some((*task).clone());
                    }
                }
                let line = |day: Day, color, name: &str| {
                    painter.vline(x(day), rect.top() + 20.0..=rect.top() + height, Stroke::new(1.5, color));
                    painter.text(pos2(x(day) + 4.0, rect.top() + height + 6.0), Align2::LEFT_BOTTOM, name, text(11.5), color);
                };
                for item in &self.milestones {
                    line(item.due + 1, c.muted, &item.name);
                }
                if let Some(deadline) = project.deadline {
                    line(deadline + 1, c.danger, "Deadline");
                }
                // The names stay where they are.
                let left = area.left();
                painter.rect_filled(Rect::from_min_size(pos2(left, rect.top()), vec2(NAMES - 6.0, height + 8.0)), 0, c.card.to_opaque());
                for (index, task) in open.iter().enumerate() {
                    let galley = one_line(ui, &task.title, text(13.5), c.text, NAMES - 16.0);
                    painter.galley(pos2(left, rect.top() + 50.0 + index as f32 * ROW), galley, c.text);
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (name, color) in [("Critical", c.warn), ("Late", c.danger), ("Can wait", c.primary), ("Original plan", c.muted)] {
                    let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                    ui.painter().rect_filled(rect, 3, color);
                    ui.label(RichText::new(name).font(text(12.5)).color(c.muted));
                }
            });
        });
        section(ui, "Original plan", |ui| {
            match &baseline {
                Some(old) => {
                    let by = plan.end - old.data.end;
                    note_line(ui, &format!("Kept on {}: done by {}. Now {}.", super::time::local(old.created_at).format("%-d %b %Y"), day_name(old.data.end), match by {
                        0 => "it is still the same day".into(),
                        1.. => format!("it takes {} longer", count(by as usize, "day")),
                        _ => format!("it is done {} earlier", count(-by as usize, "day")),
                    }));
                    let mut moved: Vec<(&str, Day)> = open.iter().filter_map(|task| Some((task.title.as_str(), plan.slots[&task.id].last - old.data.days.get(&task.id)?.1))).filter(|(_, by)| *by > 0).collect();
                    moved.sort_by_key(|(_, by)| -by);
                    for (name, by) in moved.iter().take(8) {
                        note_line(ui, &format!("{name}: {} later", count(*by as usize, "day")));
                    }
                    let added = open.iter().filter(|task| !old.data.days.contains_key(&task.id)).count();
                    if added > 0 {
                        note_line(ui, &format!("{} came later and was not planned.", count(added, "task")));
                    }
                }
                None => note_line(ui, "Keep today's plan to see later what moved."),
            }
            if button(ui, Kind::Plain, None, if baseline.is_some() { "Replace with the plan of today" } else { "Keep this plan" }).clicked() {
                let (id, data, old) = (project.id.clone(), plan.keep(Change::default()), baseline.map(|plan| plan.id));
                actions.push(Action::change(move |store| {
                    old.iter().try_for_each(|id| store.delete_plan(id))?;
                    store.save_plan(&id, true, "Original plan", &data, now())
                }));
            }
        });
    }

    fn graph(&mut self, ui: &mut Ui, tasks: &[Task], plan: &Schedule) {
        let c = colors(ui);
        let places: HashMap<&str, usize> = tasks.iter().enumerate().map(|(index, task)| (task.id.as_str(), index)).collect();
        // Every task is one column to the right of the last one it needs.
        let mut depth = vec![0_usize; tasks.len()];
        for _ in 0..tasks.len().min(60) {
            let mut has_moved = false;
            for (index, task) in tasks.iter().enumerate() {
                let new = task.needs.iter().filter_map(|id| places.get(id.as_str())).map(|other| depth[*other] + 1).max().unwrap_or(0).min(60);
                has_moved |= new != depth[index];
                depth[index] = new;
            }
            if !has_moved {
                break;
            }
        }
        section(ui, "", |ui| {
            if tasks.iter().all(|task| task.needs.is_empty()) {
                note_line(ui, "No task waits for another one yet. Click a task and choose what it waits for.");
            }
            const BOX: egui::Vec2 = vec2(176.0, 44.0);
            let mut heights = vec![0_usize; depth.iter().max().map_or(0, |max| max + 1)];
            let spots: Vec<(usize, usize)> = depth.iter().map(|column| { heights[*column] += 1; (*column, heights[*column] - 1) }).collect();
            let size = vec2(heights.len() as f32 * (BOX.x + 60.0), heights.iter().max().copied().unwrap_or(0) as f32 * (BOX.y + 14.0) + 10.0);
            ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| {
                let (area, _) = ui.allocate_exact_size(size, Sense::hover());
                let place = |index: usize| Rect::from_min_size(area.min + vec2(spots[index].0 as f32 * (BOX.x + 60.0), spots[index].1 as f32 * (BOX.y + 14.0) + 4.0), BOX);
                for (index, task) in tasks.iter().enumerate() {
                    for other in task.needs.iter().filter_map(|id| places.get(id.as_str())) {
                        let (from, to) = (place(*other).right_center(), place(index).left_center());
                        let is_critical = [index, *other].iter().all(|index| plan.slots.get(&tasks[*index].id).is_some_and(|slot| slot.is_critical));
                        let stroke = Stroke::new(if is_critical { 2.0 } else { 1.2 }, if is_critical { c.warn } else { c.muted });
                        let bend = vec2((to.x - from.x).abs().max(40.0) * 0.45, 0.0);
                        ui.painter().add(egui::epaint::CubicBezierShape::from_points_stroke([from, from + bend, to - bend, to], false, egui::Color32::TRANSPARENT, stroke));
                        ui.painter().add(egui::Shape::convex_polygon(vec![to, to + vec2(-7.0, -4.0), to + vec2(-7.0, 4.0)], stroke.color, Stroke::NONE));
                    }
                }
                for (index, task) in tasks.iter().enumerate() {
                    let rect = place(index);
                    let response = ui.interact(rect, Id::new(("node", &task.id)), Sense::click());
                    describe(&response, WidgetType::Button, &task.title);
                    let slot = plan.slots.get(&task.id);
                    let border = match slot {
                        None => c.line,
                        Some(slot) if slot.is_late => c.danger,
                        Some(slot) if slot.is_critical => c.warn,
                        _ => c.primary,
                    };
                    let fill = if response.hovered() { c.hover_strong } else { mix(c.card.to_opaque(), border, 0.08) };
                    ui.painter().rect(rect, c.round(8), fill, Stroke::new(1.2, border), StrokeKind::Inside);
                    let title = one_line(ui, &task.title, text(13.0), if task.is_done() { c.muted } else { c.text }, BOX.x - 16.0);
                    ui.painter().galley(rect.min + vec2(8.0, 5.0), title, c.text);
                    let below = slot.map_or("done".into(), |slot| format!("{}  ·  {}", hours(task.hours), day_name(slot.last)));
                    ui.painter().text(rect.min + vec2(8.0, 24.0), Align2::LEFT_TOP, below, text(11.5), c.muted);
                    if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        self.task = Some(task.clone());
                    }
                }
            });
        });
        let worst = plan.bottlenecks();
        if !worst.is_empty() {
            section(ui, "What holds up the most", |ui| {
                let values: Vec<_> = worst.iter().take(6).filter_map(|(id, hours)| Some((tasks[*places.get(id)?].title.clone(), *hours, c.warn))).collect();
                rows(ui, &values, |value| format!("{} wait", hours(value)));
            });
        }
    }

    fn what_if(&mut self, ui: &mut Ui, project: &Project, tasks: &[Task], plan: &Schedule, actions: &mut Vec<Action>) {
        let c = colors(ui);
        section(ui, "What if…", |ui| {
            let mut a_day = self.change.hours.unwrap_or(project.hours);
            if ui.add(Slider::new(&mut a_day, 0.5..=16.0).step_by(0.5).text("hours of work a day")).changed() {
                self.change.hours = Some(a_day);
            }
            ui.add(Slider::new(&mut self.change.effort, 25.0..=300.0).step_by(5.0).suffix(" %").text("of the time that was estimated"));
            ui.add(Slider::new(&mut self.change.delay, 0..=60).text("days until work goes on"));
            ui.horizontal_wrapped(|ui| {
                let weekends = self.change.weekends.unwrap_or(project.weekends);
                if button(ui, if weekends { Kind::On } else { Kind::Plain }, None, "Weekends too").clicked() {
                    self.change.weekends = Some(!weekends);
                }
                let label = if self.change.without.is_empty() { "Leave tasks out…".into() } else { format!("Without {}", count(self.change.without.len(), "task")) };
                let response = button(ui, if self.change.without.is_empty() { Kind::Plain } else { Kind::On }, None, &label);
                menu(&response, |ui| {
                    ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                        for task in tasks.iter().filter(|task| !task.is_done()) {
                            let is_out = self.change.without.contains(&task.id);
                            if menu_choice(ui, None, &task.title, is_out, false) {
                                if is_out { self.change.without.retain(|id| *id != task.id) } else { self.change.without.push(task.id.clone()) }
                            }
                        }
                    });
                });
                if self.change != Change::default() && button(ui, Kind::Plain, None, "Reset").clicked() {
                    self.change = Change::default();
                }
            });
        });
        let other = schedule(project, tasks, this_day(), &self.change);
        let late = |plan: &Schedule| plan.slots.values().filter(|slot| slot.is_late).count();
        section(ui, "Then", |ui| {
            ui.horizontal_wrapped(|ui| {
                let is_late = project.deadline.is_some_and(|deadline| other.end > deadline);
                figure(ui, &day_name(other.end), "is when it is done", is_late.then_some(c.danger));
                let by = other.end - plan.end;
                figure(ui, &match by { 0 => "Same day".into(), 1.. => format!("{} later", count(by as usize, "day")), _ => format!("{} earlier", count(-by as usize, "day")) }, "than now", if by > 0 { Some(c.danger) } else if by < 0 { Some(c.primary) } else { None });
                figure(ui, &late(&other).to_string(), "tasks late", None);
                figure(ui, &hours(other.hours), "of work", None);
            });
            ui.horizontal(|ui| {
                ui.add(field(&mut self.name, "Name of this scenario", 80).desired_width(240.0));
                if button(ui, Kind::Plain, None, "Keep to compare").clicked() {
                    let name = if self.name.trim().is_empty() { format!("Scenario {}", self.kept.len() + 1) } else { std::mem::take(&mut self.name) };
                    let (id, data): (_, PlanData) = (project.id.clone(), other.keep(self.change.clone()));
                    actions.push(Action::change(move |store| store.save_plan(&id, false, &name, &data, now())));
                }
                let same = self.change.hours.is_none_or(|hours| hours == project.hours) && self.change.weekends.is_none_or(|weekends| weekends == project.weekends);
                if !same && button(ui, Kind::Primary, None, "Work like this").on_hover_text("Uses these hours and weekends for the project").clicked() {
                    let mut project = project.clone();
                    project.hours = self.change.hours.unwrap_or(project.hours);
                    project.weekends = self.change.weekends.unwrap_or(project.weekends);
                    actions.push(Action::change(move |store| store.save_project(&project, now()).map(drop)));
                }
            });
        });
        let kept: Vec<&Plan> = self.kept.iter().filter(|plan| !plan.is_baseline).collect();
        if !kept.is_empty() {
            let mut change = None;
            section(ui, "Kept scenarios", |ui| {
                let now_line = vec![("As it is now".into(), None), (day_name(plan.end), None), (hours(plan.hours), None), (hours(project.hours), None), ("100 %".into(), None)];
                let lines = std::iter::once(now_line).chain(kept.iter().map(|item| {
                    let is_late = project.deadline.is_some_and(|deadline| item.data.end > deadline);
                    vec![(item.name.clone(), None), (day_name(item.data.end), is_late.then_some(c.danger)), (hours(item.data.hours), None), (hours(item.data.change.hours.unwrap_or(project.hours)), None), (format!("{:.0} %", item.data.change.effort), None)]
                }));
                if let Some(index) = table(ui, &["Scenario", "Done by", "Work", "A day", "Effort"], &[130.0, 80.0, 80.0, 80.0], lines) {
                    change = Some(index.checked_sub(1).map_or_else(Change::default, |index| kept[index].data.change.clone()));
                }
                note_line(ui, "Click one to try it again.");
                ui.horizontal_wrapped(|ui| {
                    for item in &kept {
                        if pill(ui, Mark::Symbol(icon::TRASH), &item.name, "Delete this scenario", None).clicked() {
                            let id = item.id.clone();
                            actions.push(Action::change(move |store| store.delete_plan(&id)));
                        }
                    }
                });
            });
            if let Some(change) = change {
                self.change = change;
            }
        }
    }
}

fn delete_project(project: &Project) -> Action {
    let id = project.id.clone();
    Action::ask(&format!("Delete \"{}\"?", project.name), "Its tasks, plans and times are deleted. The notes stay. This cannot be undone.", "Delete", Action::change(move |store| store.delete_project(&id)))
}

/// A task of its own can come back. One from a note is a line there, so that needs a yes first.
fn delete_task(task: &Task) -> Action {
    let task = task.clone();
    let id = task.id.clone();
    if task.note_id.is_some() {
        let delete = Action::change(move |store| store.delete_task(&id, now()));
        return Action::ask("Delete this task?", &format!("\"{}\" is a line in a note. It is removed there as well.", task.title), "Delete", delete);
    }
    let back = Action::change(move |store| store.save_task(&task, now()).map(drop));
    Action::Both(Box::new(Action::change(move |store| store.delete_task(&id, now()))), Box::new(Action::Say("The task was deleted.".into(), Some(Box::new(back)))))
}

/// Asks what should happen to notes and groups of a project: `(id, name, is it a group)`.
fn ask_to_remove(project: &Project, items: &[(String, String, bool)]) -> Action {
    let of = |is_group: bool| items.iter().filter(|item| item.2 == is_group).map(|item| item.0.clone()).collect::<Vec<_>>();
    let (notes, groups) = (of(false), of(true));
    let mut rest = project.clone();
    rest.note_ids.retain(|id| !notes.contains(id));
    rest.group_ids.retain(|id| !groups.contains(id));
    let mut text = String::from("\"Remove from project\" changes nothing else.");
    if !notes.is_empty() {
        text += &format!(" Delete moves {} to the trash.", if notes.len() == 1 { "the note".into() } else { count(notes.len(), "note") });
    }
    if !groups.is_empty() {
        text += &format!(" Delete{} deletes {}, but not the notes inside.", if notes.is_empty() { "" } else { " also" }, if groups.len() == 1 { "the group".into() } else { count(groups.len(), "group") });
    }
    let mut delete: Vec<Action> = groups.into_iter().map(Action::DeleteGroup).collect();
    if !notes.is_empty() {
        delete.push(Action::Many(notes, Many::Trash));
    }
    let title = match items {
        [(_, name, _)] => format!("Remove \"{name}\"?"),
        _ => format!("Remove {}?", count(items.len(), "item")),
    };
    Action::Ask(Box::new(Confirm {
        title,
        text,
        button: "Delete",
        action: delete.into_iter().reduce(|all, next| Action::Both(Box::new(all), Box::new(next))).unwrap_or(Action::Refresh),
        other: Some(("Remove from project", Action::change(move |store| store.save_project(&rest, now()).map(drop)))),
    }))
}

/// Opens a new note that belongs to the project.
fn new_note(project: &Project, actions: &mut Vec<Action>) {
    let (id, mut project) = (uuid::Uuid::new_v4().to_string(), project.clone());
    project.note_ids.push(id.clone());
    let title = format!("{} – notes", project.name);
    let new = id.clone();
    actions.push(Action::change(move |store| {
        store.save_note(NoteInput { id: new.clone(), title: title.clone(), ..Default::default() }, now())?;
        store.save_project(&project, now()).map(drop)
    }));
    actions.push(Action::Edit(id));
}

fn toggle(chosen: &mut Vec<String>, id: String) {
    if chosen.contains(&id) { chosen.retain(|other| *other != id) } else { chosen.push(id) }
}

/// Puts a note or group into the project, or takes it out.
fn put(project: &Project, id: String, is_group: bool) -> Action {
    let mut project = project.clone();
    toggle(if is_group { &mut project.group_ids } else { &mut project.note_ids }, id);
    Action::change(move |store| store.save_project(&project, now()).map(drop))
}

fn pick_notes(ui: &mut Ui, project: &Project, is_group: bool, find: &mut String, names: &[NoteName], groups: &[Group], actions: &mut Vec<Action>) {
    let chosen = if is_group { &project.group_ids } else { &project.note_ids };
    if let Some(id) = pick(ui, is_group, chosen, find, names, groups) {
        actions.push(put(project, id, is_group));
    }
}

/// A list of all notes or groups with a search. Returns the one that was clicked.
fn pick(ui: &mut Ui, is_group: bool, chosen: &[String], find: &mut String, names: &[NoteName], groups: &[Group]) -> Option<String> {
    let response = search_field(ui, Id::new("find for project"), find, "Find", 240.0);
    // Typing finds something right away.
    if ui.memory(|memory| memory.focused().is_none()) {
        response.request_focus();
    }
    let words = find.trim().to_lowercase();
    let items: Vec<(&String, &str)> = if is_group { groups.iter().map(|group| (&group.id, group.name.as_str())).collect() } else { names.iter().map(|note| (&note.id, title_or_untitled(&note.title))).collect() };
    let mut found = None;
    ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
        for (id, name) in items.into_iter().filter(|(_, name)| name.to_lowercase().contains(&words)).take(60) {
            if menu_choice(ui, None, name, chosen.contains(id), false) {
                found = Some(id.clone());
            }
        }
    });
    found
}

fn state(ui: &mut Ui, project: &Project, tasks: &[Task], plan: &Schedule) {
    let c = colors(ui);
    let (label, color) = match project.deadline {
        _ if !tasks.is_empty() && plan.hours <= 0.0 => ("Done".into(), c.primary),
        Some(deadline) if plan.end > deadline => (format!("{} too late", count((plan.end - deadline) as usize, "day")), c.danger),
        Some(_) if plan.free.is_some_and(|free| plan.hours > free * 0.8) => ("Tight".into(), c.warn),
        Some(_) => ("On time".into(), c.primary),
        None => return,
    };
    chip(ui, &label, color);
}

fn summary(project: &Project, tasks: &[Task], plan: &Schedule) -> String {
    let done = tasks.iter().filter(|task| task.is_done()).count();
    let mut parts = vec![format!("{done} of {} done", count(tasks.len(), "task"))];
    if plan.hours > 0.0 {
        parts.push(format!("{} left, done by {}", hours(plan.hours), day_name(plan.end)));
    }
    if let Some(deadline) = project.deadline {
        parts.push(format!("deadline {}", day_name(deadline)));
    }
    parts.join("  ·  ")
}

/// What would help, in words.
fn advice(project: &Project, tasks: &[Task], plan: &Schedule) -> Vec<String> {
    let mut found = Vec::new();
    let title = |id: &str| tasks.iter().find(|task| task.id == id).map_or("", |task| task.title.as_str());
    if !plan.circle.is_empty() {
        found.push(format!("These tasks wait for each other in a circle: {}.", plan.circle.iter().map(|id| title(id)).collect::<Vec<_>>().join(", ")));
    }
    if let (Some(deadline), Some(free)) = (project.deadline, plan.free) {
        if plan.hours > free {
            let days = (free / project.hours).max(1.0);
            found.push(if deadline < this_day() { "The deadline is over.".into() } else { format!("It cannot be done in time like this. It would take {} a day until the deadline, or {} less work.", hours((plan.hours / days * 2.0).ceil() / 2.0), hours(plan.hours - free)) });
        } else if plan.hours * 1.3 > free && plan.hours > 0.0 {
            found.push("If tasks take a third longer than estimated, the deadline is missed.".into());
        }
    }
    if let Some((id, waiting)) = plan.bottlenecks().first().filter(|(_, waiting)| *waiting >= 4.0) {
        found.push(format!("\"{}\" holds up {} of other work. Do it first.", title(id), hours(*waiting)));
    }
    found
}
