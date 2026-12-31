//! What was done and when, boards of one's own, and what else is on the computer.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use chrono::{Datelike, Timelike};
use egui::{vec2, Id, RichText, ScrollArea, Ui};
use task_core::{ask, is_question, Day, Folder, FoundFile, Look, Ran, Result, Store, Table, Widget};

use super::chart::*;
use super::theme::{bold, colors, icon, tag_color, text, TAG_COLORS};
use super::time::{ago, local};
use super::widgets::*;
use super::{now, Action, Data, Part};

const YEAR: Day = 364;

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Activity,
    Time,
    Board,
    Files,
    Data,
}

type Answer = std::result::Result<Table, String>;

#[derive(Default)]
pub struct Insights {
    tab: Tab,
    /// Per day: notes created, edited and tasks done.
    days: BTreeMap<Day, [f32; 3]>,
    /// On how many days something was done in this hour of the day, out of `active` days.
    hours: [f32; 24],
    active: usize,
    density: Vec<(String, f32)>,
    figures: Vec<(String, String)>,
    spent: Vec<(String, f32)>,
    widgets: Vec<(Widget, Option<Answer>)>,
    form: Option<Widget>,
    /// The board has to be asked again.
    is_old: bool,
    sql: String,
    answer: Option<Answer>,
    /// The last run that changed something and can be undone.
    ran: Option<Ran>,
    /// For a chat bot.
    description: String,
    folders: Vec<Folder>,
    find: String,
    files: Vec<FoundFile>,
    is_busy: bool,
    folder: PathBuf,
}

impl Part for Insights {
    fn load(&mut self, store: &Store) -> Result<()> {
        self.folder = store.folder().to_owned();
        self.ran = store.last_run()?;
        if self.description.is_empty() {
            self.description = store.description()?;
        }
        self.days.clear();
        let mut hours = BTreeSet::new();
        for (hour, kind, count) in store.activity(now() - (YEAR + 7) * 86_400_000)? {
            let time = local(hour * 3_600_000);
            let index = match kind.as_str() {
                "created" => 0,
                "edited" => 1,
                _ => 2,
            };
            self.days.entry(day_of(time.date_naive())).or_default()[index] += count as f32;
            hours.insert((time.hour(), day_of(time.date_naive())));
        }
        self.active = self.days.len();
        self.hours = [0.0; 24];
        hours.iter().for_each(|(hour, _)| self.hours[*hour as usize] += 1.0);
        let all = store.knowledge()?;
        let count = all.notes.len();
        let density: Vec<(String, f32)> = store.tags()?.into_iter().filter_map(|tag| {
            let inside: Vec<usize> = (0..count).filter(|index| all.notes[*index].tag_ids.contains(&tag.id)).collect();
            let links = all.edges.iter().filter(|edge| inside.contains(&edge.from) || inside.contains(&edge.to)).count();
            (!inside.is_empty()).then(|| (tag.name, links as f32 / inside.len() as f32))
        }).collect();
        self.density = density;
        self.density.sort_by(|a, b| b.1.total_cmp(&a.1));
        let words: usize = all.notes.iter().map(|note| note.plain().split_whitespace().count()).sum();
        self.figures = vec![
            (count.to_string(), "notes".into()),
            (words.to_string(), "words".into()),
            (format!("{:.1}", all.edges.len() as f32 / count.max(1) as f32), "connections per note".into()),
            (all.orphans().len().to_string(), "notes without a connection".into()),
        ];
        let names: std::collections::HashMap<String, String> = store.projects()?.into_iter().map(|project| (project.id, project.name)).collect();
        let mut spent: BTreeMap<String, f32> = BTreeMap::new();
        for (project, _, hours) in store.time_spent(now())? {
            *spent.entry(names.get(&project).cloned().unwrap_or_default()).or_default() += hours;
        }
        self.spent = spent.into_iter().collect();
        self.spent.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut old = std::mem::take(&mut self.widgets);
        self.widgets = store.widgets()?.into_iter().map(|widget| {
            let answer = old.iter().position(|(other, _)| *other == widget).and_then(|index| old.swap_remove(index).1);
            (widget, answer)
        }).collect();
        self.is_old = true;
        self.folders = store.folders()?;
        self.files = store.find_files(&self.find)?;
        Ok(())
    }

    fn show(&mut self, ui: &mut Ui, _: &Data, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            super::pages::title(ui, "Insights");
            ui.add_space(8.0);
            tab_row(ui, &[(Tab::Activity, "Activity"), (Tab::Time, "Time"), (Tab::Board, "My board"), (Tab::Files, "Files"), (Tab::Data, "Data")], &mut self.tab);
        });
        ui.add_space(8.0);
        scrolled(ui, |ui| match self.tab {
            Tab::Activity => self.activity(ui),
            Tab::Time => self.time(ui),
            Tab::Board => self.board(ui, actions),
            Tab::Files => self.find_files(ui, actions),
            Tab::Data => self.data(ui, actions),
        });
    }

    fn back(&mut self) -> bool {
        self.form.take().is_some()
    }

    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl Insights {
    fn sum(&self, from: Day, to: Day, kind: usize) -> f32 {
        self.days.range(from..=to).map(|(_, counts)| counts[kind]).sum()
    }

    fn activity(&mut self, ui: &mut Ui) {
        let today = this_day();
        section(ui, "", |ui| {
            ui.horizontal_wrapped(|ui| self.figures.iter().for_each(|(value, name)| figure(ui, value, name, None)));
        });
        section(ui, "The last twelve months", |ui| {
            let values: BTreeMap<Day, f32> = self.days.iter().map(|(day, [created, edited, done])| (*day, created * 2.0 + edited.min(10.0) + done * 2.0)).collect();
            let top = values.values().copied().fold(4.0, f32::max);
            let tip = |day: Day, _: f32| {
                let [created, edited, done] = self.days.get(&day).copied().unwrap_or_default();
                format!("{}: {} created, {} changes, {} done", day_name(day), count(created as usize, "note"), edited, count(done as usize, "task"))
            };
            ScrollArea::horizontal().stick_to_right(true).show(ui, |ui| heatmap(ui, &values, today - YEAR, today, top, tip));
        });
        section(ui, "Tasks done per week", |ui| {
            let monday = today - (today + 3).rem_euclid(7);
            let weeks: Vec<(String, f32)> = (0..12).rev().map(|back| {
                let start = monday - back * 7;
                (date_of(start).format("%-d %b").to_string(), self.sum(start, start + 6, 2))
            }).collect();
            columns(ui, &weeks, 170.0, |value| format!("{value:.0}"));
            let (new, old) = (self.sum(today - 27, today, 2), self.sum(today - 55, today - 28, 2));
            if old > 0.0 {
                let change = (new / old - 1.0) * 100.0;
                note_line(ui, &format!("{new:.0} in the last four weeks, {:.0} % {} than in the four before.", change.abs(), if change >= 0.0 { "more" } else { "fewer" }));
            }
        });
        section(ui, "At what time of the day you use your notes", |ui| {
            note_line(ui, &format!("The higher the bar, the more days you wrote or finished something in that hour. You did so on {} in the last twelve months.", count(self.active, "day")));
            let hours: Vec<(String, f32)> = self.hours.iter().enumerate().map(|(hour, count)| (format!("{hour}:00"), *count)).collect();
            columns(ui, &hours, 150.0, |value| count(value as usize, "day"));
            let mut weekdays = [0.0_f32; 7];
            self.days.keys().for_each(|day| weekdays[date_of(*day).weekday().num_days_from_monday() as usize] += 1.0);
            let names = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
            if let Some((best, _)) = weekdays.iter().enumerate().filter(|(_, count)| **count > 0.0).max_by(|a, b| a.1.total_cmp(b.1)) {
                note_line(ui, &format!("The weekday you do that most often is {}.", names[best]));
            }
        });
        if !self.density.is_empty() {
            section(ui, "How well notes are connected, by tag", |ui| {
                let values: Vec<_> = self.density.iter().take(12).enumerate().map(|(index, (name, value))| (name.clone(), *value, tag_color(TAG_COLORS[index % TAG_COLORS.len()]))).collect();
                rows(ui, &values, |value| format!("{value:.1}"));
            });
        }
    }

    fn time(&mut self, ui: &mut Ui) {
        if self.spent.iter().all(|(_, hours)| *hours <= 0.0) {
            return empty(ui, icon::CLOCK, "No time was measured yet", "Start the clock of a task on the page of its project.");
        }
        section(ui, "Time per project", |ui| {
            let total: f32 = self.spent.iter().map(|(_, hours)| hours).sum();
            let values: Vec<_> = self.spent.iter().enumerate().map(|(index, (name, hours))| (name.clone(), *hours, tag_color(TAG_COLORS[index % TAG_COLORS.len()]))).collect();
            rows(ui, &values, |value| format!("{} ({:.0} %)", hours(value), value / total * 100.0));
        });
    }

    fn board(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        if std::mem::take(&mut self.is_old) && !self.widgets.is_empty() {
            let (folder, all) = (self.folder.clone(), self.widgets.iter().map(|(widget, _)| widget.clone()).collect::<Vec<_>>());
            actions.push(Action::look(
                move || all.iter().map(|widget| (widget.clone(), ask(&folder, &widget.sql).map_err(|e| e.to_string()))).collect::<Vec<_>>(),
                |part: &mut Insights, found| {
                    for (widget, answer) in found {
                        if let Some(own) = part.widgets.iter_mut().find(|(other, _)| *other == widget) {
                            own.1 = Some(answer);
                        }
                    }
                },
            ));
        }
        ui.horizontal(|ui| {
            let response = button(ui, Kind::Primary, Some(icon::ADD), "Add to the board");
            menu(&response, |ui| {
                for (name, look, sql) in READY {
                    if menu_choice(ui, None, name, false, true) {
                        let widget = Widget { id: String::new(), name: name.into(), look, sql: sql.into() };
                        actions.push(Action::change(move |store| store.save_widget(&widget)));
                    }
                }
                ui.separator();
                if menu_choice(ui, None, "My own…", false, true) {
                    self.form = Some(Widget { sql: "SELECT count(*) FROM notes WHERE is_deleted = 0".into(), ..Default::default() });
                }
            });
        });
        if let Some(form) = &mut self.form {
            let mut is_done = false;
            section(ui, "Widget", |ui| {
                ui.add(field(&mut form.name, "Name", 100).desired_width(320.0));
                ui.horizontal(|ui| {
                    for (look, name) in Look::ALL {
                        if button(ui, if look == form.look { Kind::On } else { Kind::Plain }, None, name).clicked() {
                            form.look = look;
                        }
                    }
                });
                sql_field(ui, &mut form.sql);
                note_line(ui, "Bars and columns need two results per line: a name and a number.");
                ui.horizontal(|ui| {
                    if button(ui, Kind::Primary, None, "Save").clicked() {
                        let widget = form.clone();
                        is_done = !widget.name.trim().is_empty() && !widget.sql.trim().is_empty();
                        actions.push(Action::change(move |store| store.save_widget(&widget)));
                    }
                    is_done |= button(ui, Kind::Plain, None, "Cancel").clicked();
                });
            });
            if is_done {
                self.form = None;
            }
        } else if self.widgets.is_empty() {
            return empty(ui, icon::CHART, "Your board is empty", "Put the numbers on it that you want to see every day.");
        }
        let mut form = None;
        for (index, (widget, answer)) in self.widgets.iter().enumerate() {
            section(ui, "", |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&widget.name).font(bold(15.0)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let id = widget.id.clone();
                        if icon_button(ui, icon::TRASH, &format!("Remove {}", widget.name), false).clicked() {
                            let id = id.clone();
                            actions.push(Action::change(move |store| store.delete_widget(&id)));
                        }
                        if icon_button(ui, icon::EDIT, &format!("Change {}", widget.name), false).clicked() {
                            form = Some(widget.clone());
                        }
                        if index > 0 && icon_button(ui, icon::UP, &format!("Move {} up", widget.name), false).clicked() {
                            actions.push(Action::change(move |store| store.move_widget_up(&id)));
                        }
                    });
                });
                ui.push_id(&widget.id, |ui| match answer {
                    None => note_line(ui, "…"),
                    Some(Err(error)) => note_line(ui, error),
                    Some(Ok(table)) => draw(ui, widget.look, table),
                });
            });
        }
        if form.is_some() {
            self.form = form;
        }
    }

    fn find_files(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        section(ui, "", |ui| {
            if search_field(ui, Id::new("find files"), &mut self.find, "Find files by name or by the words in them", ui.available_width().min(520.0)).changed() {
                actions.push(Action::Refresh);
            }
            for file in &self.files {
                let path = PathBuf::from(&file.path);
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let response = flat(ui, icon::NOTE, "", ui.available_width());
                describe(&response, egui::WidgetType::Button, &name);
                let c = colors(ui);
                let rect = response.rect;
                let label = one_line(ui, &name, text(14.0), c.text, rect.width() * 0.4);
                let place = one_line(ui, &path.parent().unwrap_or(&path).to_string_lossy(), text(12.5), c.muted, rect.width() * 0.38);
                ui.painter().galley(rect.left_center() + vec2(30.0, -label.size().y / 2.0), label, c.text);
                ui.painter().galley(rect.left_center() + vec2(40.0 + rect.width() * 0.4, -place.size().y / 2.0), place, c.muted);
                ui.painter().text(rect.right_center() - vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, ago(file.changed), text(12.5), c.muted);
                if response.on_hover_text(&file.path).clicked() {
                    actions.push(Action::change(move |_| Ok(crate::system::open_file(&path)?)));
                }
            }
            if self.files.is_empty() && !self.find.trim().is_empty() {
                note_line(ui, "Nothing was found.");
            }
        });
        section(ui, "Folders", |ui| {
            for folder in &self.folders {
                ui.horizontal(|ui| {
                    let hint = folder.scanned_at.map_or("not read yet".into(), |at| format!("{}, read {}", count(folder.files, "file"), ago(at).to_lowercase()));
                    if removable(ui, &folder.path, &hint) {
                        let path = folder.path.clone();
                        actions.push(Action::change(move |store| store.delete_folder(&path)));
                    }
                });
            }
            let scan = |paths: Vec<String>, data: PathBuf| {
                Action::work(
                    move || {
                        let paths = if paths.is_empty() { rfd::FileDialog::new().pick_folder().map(|path| path.display().to_string()).into_iter().collect() } else { paths.clone() };
                        // A connection of its own, so that the app goes on meanwhile.
                        let mut store = Store::open(&data).map_err(|e| e.to_string())?;
                        paths.iter().try_fold(0, |all, path| store.scan(path, now()).map(|count| all + count)).map_err(|e| e.to_string())
                    },
                    |part: Option<&mut Insights>, found, _| {
                        part.into_iter().for_each(|part| part.is_busy = false);
                        Ok(match found {
                            Ok(0) => None,
                            Ok(files) => Some(format!("{} can be found now.", count(files, "file"))),
                            Err(error) => Some(error),
                        })
                    },
                )
            };
            ui.horizontal(|ui| {
                if self.is_busy {
                    return note_line(ui, "Reading…");
                }
                if button(ui, Kind::Plain, Some(icon::ADD), "Add a folder").clicked() {
                    self.is_busy = true;
                    actions.push(scan(vec![], self.folder.clone()));
                }
                if !self.folders.is_empty() && button(ui, Kind::Plain, Some(icon::RESTORE), "Read again").clicked() {
                    self.is_busy = true;
                    actions.push(scan(self.folders.iter().map(|folder| folder.path.clone()).collect(), self.folder.clone()));
                }
            });
            note_line(ui, "Names of all files and the words of text files are remembered, not the files themselves. Nothing leaves this computer.");
        });
    }

    fn data(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        section(ui, "Let an AI write it", |ui| {
            note_line(ui, "Copy the description, send it to any chat bot together with what you want, for example \"add a note with a packing list for a week at the sea\". Then paste its whole answer below and press Run. The description explains the tables; none of your notes are in it.");
            if button(ui, Kind::Plain, Some(icon::PASTE), "Copy the description for an AI").clicked() {
                ui.ctx().copy_text(self.description.clone());
                actions.push(Action::Say("Copied. Send it to the chat bot with your wish.".into(), None));
            }
        });
        section(ui, "Ask or change the database", |ui| {
            ui.horizontal_wrapped(|ui| {
                for (name, _, sql) in READY.iter().take(5) {
                    if button(ui, Kind::Plain, None, name).clicked() {
                        self.sql = sql.to_string();
                    }
                }
            });
            ScrollArea::vertical().id_salt("sql").max_height(340.0).show(ui, |ui| sql_field(ui, &mut self.sql));
            ui.horizontal(|ui| {
                if button(ui, Kind::Primary, Some(icon::PLAY), "Run").clicked() && !self.is_busy && !self.sql.trim().is_empty() {
                    self.is_busy = true;
                    let (folder, sql) = (self.folder.clone(), self.sql.clone());
                    if is_question(&folder, &sql) {
                        actions.push(Action::look(move || ask(&folder, &sql).map_err(|e| e.to_string()), |part: &mut Insights, found| {
                            part.is_busy = false;
                            part.answer = Some(found);
                        }));
                    } else {
                        actions.push(Action::work(|| (), move |part: Option<&mut Insights>, (), store| {
                            let result = store.run(&sql, now());
                            let done = result.is_ok().then(|| store.last_run()).transpose()?.flatten().map(|ran| format!("Done: {}.", ran.what));
                            if let Some(part) = part {
                                part.is_busy = false;
                                part.answer = result.map_err(|e| e.to_string()).transpose();
                            }
                            Ok(done)
                        }));
                    }
                }
                if let Some(ran) = &self.ran {
                    let undo = button(ui, Kind::Plain, Some(icon::RESTORE), "Undo the last run");
                    if undo.on_hover_text(format!("{}: {}. What you changed yourself since then stays.", ago(ran.at), ran.what)).clicked() {
                        self.answer = None;
                        actions.push(Action::work(|| (), |_: Option<&mut Insights>, (), store| store.undo_run().map(|()| Some("The run was undone.".into()))));
                    }
                }
                if let Some(Ok(table)) = &self.answer {
                    if button(ui, Kind::Plain, Some(icon::PASTE), "Copy as CSV").clicked() {
                        ui.ctx().copy_text(csv(table));
                    }
                }
            });
            note_line(ui, "In SQL. If one command fails, nothing is changed. Notes, groups, tags, projects and tasks can be changed; settings, workflows and files only looked at.");
            if let Some(ran) = &self.ran {
                note_line(ui, &format!("Last run, {}: {}.", ago(ran.at).to_lowercase(), ran.what));
            }
        });
        match &self.answer {
            Some(Ok(table)) => section(ui, &count(table.rows.len(), "line"), |ui| {
                draw(ui, Look::Table, table);
                if table.is_cut {
                    note_line(ui, "There are more, only the first ones are shown.");
                }
            }),
            Some(Err(error)) => section(ui, "This did not work", |ui| note_line(ui, error)),
            None => {}
        }
    }
}

const READY: [(&str, Look, &str); 7] = [
    ("Open tasks per project", Look::Bars, "SELECT p.name, count(*) FROM tasks t JOIN projects p ON p.id = t.project_id\nWHERE t.progress < 100 GROUP BY p.id ORDER BY 2 DESC"),
    ("Notes per tag", Look::Bars, "SELECT t.name, count(*) FROM note_tags nt JOIN tags t ON t.id = nt.tag_id\nJOIN notes n ON n.id = nt.note_id WHERE n.is_deleted = 0 GROUP BY t.id ORDER BY 2 DESC"),
    ("Notes per group", Look::Bars, "SELECT g.name, count(*) FROM notes n JOIN groups g ON g.id = n.group_id\nWHERE n.is_deleted = 0 GROUP BY g.id ORDER BY 2 DESC"),
    ("Notes created per month", Look::Columns, "SELECT strftime('%Y-%m', created_at / 1000, 'unixepoch', 'localtime'), count(*) FROM notes\nWHERE is_deleted = 0 GROUP BY 1 ORDER BY 1"),
    ("Longest untouched notes", Look::Table, "SELECT title, date(edited_at / 1000, 'unixepoch', 'localtime') AS edited FROM notes\nWHERE is_deleted = 0 AND title <> '' ORDER BY edited_at LIMIT 10"),
    ("Deadlines that passed", Look::Number, "SELECT count(*) FROM notes WHERE is_deleted = 0 AND deadline < unixepoch() * 1000"),
    ("Tasks done this week", Look::Number, "SELECT ifnull(sum(count), 0) FROM activity\nWHERE kind = 'done' AND hour >= unixepoch('now', 'localtime', 'weekday 0', '-6 days', 'start of day') / 3600"),
];

fn sql_field(ui: &mut Ui, sql: &mut String) {
    let id = ui.next_auto_id();
    many_lines(ui, id, sql, "SELECT title FROM notes", 3, Some(super::theme::code(13.5)));
}

fn draw(ui: &mut Ui, look: Look, all: &Table) {
    let c = colors(ui);
    if all.rows.is_empty() {
        return note_line(ui, "Nothing");
    }
    let number = |row: &Vec<String>| row.last().and_then(|value| value.parse::<f32>().ok()).unwrap_or(0.0);
    let short = |value: f32| if value.fract() == 0.0 { format!("{value:.0}") } else { format!("{value:.2}") };
    match look {
        Look::Number => {
            ui.label(RichText::new(&all.rows[0][0]).font(bold(30.0)));
        }
        Look::Bars => rows(ui, &all.rows.iter().take(30).enumerate().map(|(index, row)| (row[0].clone(), number(row), tag_color(TAG_COLORS[index % TAG_COLORS.len()]))).collect::<Vec<_>>(), short),
        Look::Columns => columns(ui, &all.rows.iter().map(|row| (row[0].clone(), number(row))).collect::<Vec<_>>(), 170.0, short),
        Look::Table => {
            let others = all.columns.len() - 1;
            let width = (ui.available_width() * 0.6 / others.max(1) as f32).clamp(110.0, 260.0);
            ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| {
                ui.set_min_width(width * others as f32 + 160.0);
                let head: Vec<&str> = all.columns.iter().map(String::as_str).collect();
                table(ui, &head, &vec![width; others], all.rows.iter().take(300).map(|row| row.iter().map(|cell| (cell.replace('\n', " "), Some(c.text))).collect()));
            });
        }
    }
}

fn csv(table: &Table) -> String {
    let line = |cells: &[String]| cells.iter().map(|cell| if cell.contains([',', '"', '\n']) { format!("\"{}\"", cell.replace('"', "\"\"")) } else { cell.clone() }).collect::<Vec<_>>().join(",");
    std::iter::once(&table.columns).chain(&table.rows).map(|cells| line(cells)).collect::<Vec<_>>().join("\n")
}
