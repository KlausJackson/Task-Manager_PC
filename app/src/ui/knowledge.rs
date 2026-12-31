//! How the notes belong together: a map of them, topics, clusters and what is missing.

use std::collections::{HashMap, HashSet};

use egui::{pos2, vec2, Align2, Color32, CursorIcon, Id, Layout, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, Ui, Vec2, WidgetType};
use task_core::{EdgeKind, Knowledge, Result, Store, TOPIC_KINDS};

use super::cards::SCROLL_BAR;
use super::theme::{bold, colors, icon, mix, tag_color, text, TAG_COLORS};
use super::widgets::*;
use super::{Action, Data};

/// More dots than this cannot be told apart anyway.
const MAX_DOTS: usize = 500;

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Map,
    Topics,
    Clusters,
    Review,
}

#[derive(Clone, Copy, PartialEq)]
enum Dot {
    Note(usize),
    Topic(usize),
}

#[derive(Default)]
pub struct Mind {
    all: Knowledge,
    clusters: Vec<task_core::Cluster>,
    duplicates: Vec<(usize, usize, f32)>,
    ideas: Vec<(String, &'static str, usize)>,
    same: Vec<(usize, usize)>,
    findings: Vec<(&'static str, Vec<task_core::Finding>)>,
    tab: Tab,
    dots: Vec<(Dot, Pos2)>,
    lines: Vec<(usize, usize, bool)>,
    offset: Vec2,
    zoom: f32,
    has_topics: bool,
    has_similar: bool,
    selected: Option<Dot>,
    /// The topic whose notes are listed, by its id.
    topic: Option<String>,
    form: Option<Form>,
    words: String,
}

/// A topic that is being changed.
struct Form {
    id: String,
    name: String,
    kind: String,
    aliases: String,
}

impl Mind {
    pub fn load(&mut self, store: &Store) -> Result<()> {
        self.all = store.knowledge()?;
        self.clusters = self.all.clusters();
        self.duplicates = self.all.duplicates();
        self.ideas = self.all.topic_ideas();
        self.same = self.all.same_topics();
        self.findings = self.all.audit(&store.sources(None)?, super::now());
        if self.zoom == 0.0 {
            (self.zoom, self.has_topics) = (1.0, true);
        }
        self.arrange();
        Ok(())
    }

    pub fn show_topic(&mut self, id: String) {
        self.tab = Tab::Topics;
        self.topic = Some(id);
    }

    /// Finds places where connected dots are close to each other. Done once, so nothing moves later.
    fn arrange(&mut self) {
        let old: HashMap<String, Pos2> = self.dots.iter().map(|(dot, at)| (self.id(*dot), *at)).collect();
        let mut degree = vec![0; self.all.notes.len()];
        self.all.edges.iter().for_each(|edge| [edge.from, edge.to].into_iter().for_each(|note| degree[note] += 1));
        let mut notes: Vec<usize> = (0..self.all.notes.len()).collect();
        notes.sort_by_key(|note| std::cmp::Reverse(degree[*note]));
        notes.truncate(MAX_DOTS);
        let mut dots: Vec<Dot> = notes.iter().map(|note| Dot::Note(*note)).collect();
        if self.has_topics {
            dots.extend((0..self.all.topics.len()).filter(|topic| !self.all.topic_notes[*topic].is_empty()).map(Dot::Topic));
        }
        let place = |dot: Dot| dots.iter().position(|other| *other == dot);
        let places: HashMap<usize, usize> = dots.iter().enumerate().filter_map(|(index, dot)| if let Dot::Note(note) = dot { Some((*note, index)) } else { None }).collect();
        let mut lines: Vec<(usize, usize, bool)> = Vec::new();
        let mut seen = HashSet::new();
        for edge in &self.all.edges {
            if let (Some(a), Some(b)) = (places.get(&edge.from), places.get(&edge.to)) {
                if seen.insert((*a.min(b), *a.max(b))) {
                    lines.push((*a, *b, true));
                }
            }
        }
        if self.has_topics {
            for (topic, notes) in self.all.topic_notes.iter().enumerate() {
                let Some(from) = place(Dot::Topic(topic)) else { continue };
                lines.extend(notes.iter().filter_map(|note| Some((from, *places.get(note)?, true))));
            }
        }
        if self.has_similar {
            for (note, at) in &places {
                for (other, score) in self.all.similar(*note).into_iter().take(3) {
                    if let Some(to) = places.get(&other).filter(|to| score > 0.18 && seen.insert((*at.min(to), *at.max(to)))) {
                        lines.push((*at, *to, false));
                    }
                }
            }
        }
        // Members of one cluster start next to each other, which saves most of the work.
        let mut order: HashMap<usize, usize> = HashMap::new();
        self.clusters.iter().flat_map(|cluster| &cluster.notes).for_each(|note| { let next = order.len(); order.insert(*note, next); });
        let start = |index: usize, dot: Dot| {
            let number = if let Dot::Note(note) = dot { order.get(&note).copied().unwrap_or(order.len() + index) } else { index * 7 };
            let radius = 26.0 * (number as f32 + 1.0).sqrt();
            Vec2::angled(number as f32 * 2.4) * radius
        };
        let mut at: Vec<Vec2> = dots.iter().enumerate().map(|(index, dot)| old.get(&self.id(*dot)).map_or_else(|| start(index, *dot), |at| at.to_vec2())).collect();
        let steps = if old.is_empty() { 160 } else { 30 };
        for step in 0..steps {
            let heat = 14.0 * (1.0 - step as f32 / steps as f32) + 0.5;
            let mut push = vec![Vec2::ZERO; at.len()];
            for a in 0..at.len() {
                for b in a + 1..at.len() {
                    let way = at[a] - at[b];
                    let far = way.length_sq().max(4.0);
                    if far < 90_000.0 {
                        let by = way * (3200.0 / far / far.sqrt());
                        push[a] += by;
                        push[b] -= by;
                    }
                }
                push[a] -= at[a] * 0.012;
            }
            for (a, b, is_firm) in &lines {
                let way = at[*b] - at[*a];
                let by = way * if *is_firm { 0.05 } else { 0.02 };
                push[*a] += by;
                push[*b] -= by;
            }
            for (at, push) in at.iter_mut().zip(push) {
                let length = push.length();
                *at += if length > heat { push * (heat / length) } else { push };
            }
        }
        self.dots = dots.into_iter().zip(at.into_iter().map(Vec2::to_pos2)).collect();
        self.lines = lines;
        self.selected.take_if(|dot| !self.dots.iter().any(|(other, _)| other == dot));
    }

    fn id(&self, dot: Dot) -> String {
        match dot {
            Dot::Note(note) => self.all.notes.get(note).map(|note| note.id.clone()),
            Dot::Topic(topic) => self.all.topics.get(topic).map(|topic| topic.id.clone()),
        }
        .unwrap_or_default()
    }

    fn name(&self, dot: Dot) -> String {
        match dot {
            Dot::Note(note) => self.all.notes[note].label(),
            Dot::Topic(topic) => self.all.topics[topic].name.clone(),
        }
    }

    pub fn show(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            super::pages::title(ui, "Knowledge");
            ui.add_space(8.0);
            let tabs = [(Tab::Map, "Map"), (Tab::Topics, "Topics"), (Tab::Clusters, "Clusters"), (Tab::Review, "Review")];
            tab_row(ui, &tabs, &mut self.tab);
        });
        ui.add_space(8.0);
        match self.tab {
            Tab::Map => self.map(ui, data, actions),
            Tab::Topics => scrolled(ui, |ui| self.topics(ui, actions)),
            Tab::Clusters => scrolled(ui, |ui| self.clusters(ui, actions)),
            Tab::Review => scrolled(ui, |ui| self.review(ui, actions)),
        }
    }

    // ------------------------------------------------------------- the map

    fn map(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>) {
        if self.all.notes.is_empty() {
            return empty(ui, icon::GRAPH, "Nothing to show yet", "Notes and the links between them show up here.");
        }
        let c = colors(ui);
        ui.horizontal(|ui| {
            search_field(ui, Id::new("find on the map"), &mut self.words, "Find on the map", (ui.available_width() - 400.0).clamp(120.0, 260.0));
            let mut is_new = false;
            for (label, is_on) in [("Topics", &mut self.has_topics), ("Similar notes", &mut self.has_similar)] {
                if button(ui, if *is_on { Kind::On } else { Kind::Plain }, None, label).clicked() {
                    *is_on = !*is_on;
                    is_new = true;
                }
            }
            if icon_button(ui, icon::FIT, "Show everything", false).clicked() {
                (self.offset, self.zoom) = (Vec2::ZERO, 1.0);
            }
            if is_new {
                self.arrange();
            }
        });
        ui.add_space(4.0);
        let rect = ui.available_rect_before_wrap();
        let rect = Rect::from_min_max(rect.min, rect.max - vec2(SCROLL_BAR, 14.0));
        ui.painter().rect(rect, c.round(10), c.card, Stroke::new(1.0, c.line), egui::StrokeKind::Inside);
        let response = ui.interact(rect, Id::new("knowledge map"), Sense::click_and_drag());
        self.offset += response.drag_delta();
        let (wheel, pointer) = ui.input(|input| (input.smooth_scroll_delta().y + (input.zoom_delta() - 1.0) * 300.0, input.pointer.hover_pos()));
        // It fits into the view at a zoom of 1.
        let reach = self.dots.iter().map(|(_, at)| at.to_vec2().abs().max_elem()).fold(60.0, f32::max) + 40.0;
        let base = (rect.size().min_elem() / 2.0 / reach).min(1.6);
        if let Some(pos) = pointer.filter(|_| response.contains_pointer() && wheel != 0.0) {
            let zoom = (self.zoom * (wheel / 300.0).exp()).clamp(0.3, 8.0);
            let from = pos - rect.center();
            self.offset = from - (from - self.offset) * (zoom / self.zoom);
            self.zoom = zoom;
        }
        let scale = base * self.zoom;
        let screen = |at: Pos2| rect.center() + self.offset + at.to_vec2() * scale;
        let painter = ui.painter().with_clip_rect(rect.shrink(1.0));

        let mut degree = vec![0_usize; self.dots.len()];
        self.lines.iter().for_each(|(a, b, _)| [*a, *b].into_iter().for_each(|dot| degree[dot] += 1));
        let size = |index: usize| (5.0 + (degree[index] as f32).sqrt() * 2.2) * scale.clamp(0.6, 1.6);
        let hovered = pointer.filter(|_| response.contains_pointer()).and_then(|pos| {
            let near = self.dots.iter().enumerate().map(|(index, (_, at))| (index, screen(*at).distance(pos) - size(index)));
            near.filter(|(_, far)| *far < 6.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(index, _)| index)
        });
        let chosen = self.selected.and_then(|dot| self.dots.iter().position(|(other, _)| *other == dot));
        let focus = hovered.or(chosen);
        let near: HashSet<usize> = self.lines.iter().filter(|(a, b, _)| Some(*a) == focus || Some(*b) == focus).flat_map(|(a, b, _)| [*a, *b]).collect();
        for (a, b, is_firm) in &self.lines {
            let is_lit = focus.is_some_and(|focus| focus == *a || focus == *b);
            let color = if is_lit { c.primary } else if focus.is_some() { c.line } else { mix(c.line, c.muted, 0.4) };
            let line = [screen(self.dots[*a].1), screen(self.dots[*b].1)];
            if *is_firm {
                painter.line_segment(line, Stroke::new(if is_lit { 1.8 } else { 1.0 }, color));
            } else {
                painter.extend(egui::Shape::dashed_line(&line, Stroke::new(1.0, color), 4.0, 4.0));
            }
        }
        let words = self.words.trim().to_lowercase();
        let label_all = self.dots.len() as f32 / (scale * scale).max(0.05) < 160.0;
        for (index, (dot, at)) in self.dots.iter().enumerate() {
            let center = screen(*at);
            if !rect.contains(center) {
                continue;
            }
            let name = self.name(*dot);
            let is_found = !words.is_empty() && name.to_lowercase().contains(&words);
            let is_dim = (focus.is_some() && Some(index) != focus && !near.contains(&index)) || (!words.is_empty() && !is_found);
            let color = match dot {
                Dot::Topic(_) => c.warn,
                Dot::Note(note) => self.all.notes[*note].tag_ids.first().and_then(|id| data.tag(id)).map_or(c.primary, |tag| tag_color(&tag.color)),
            };
            let color = if is_dim { mix(c.card.to_opaque(), color, 0.3) } else { color };
            if matches!(dot, Dot::Topic(_)) {
                let half = Vec2::splat(size(index));
                painter.rect_filled(Rect::from_center_size(center, half * 1.7), 3, color);
            } else {
                painter.circle_filled(center, size(index), color);
            }
            if Some(index) == chosen {
                painter.circle_stroke(center, size(index) + 3.0, Stroke::new(2.0, c.text));
            }
            if is_found || Some(index) == focus || near.contains(&index) || (label_all && !is_dim) {
                let galley = one_line(ui, &name, if Some(index) == focus { bold(13.0) } else { text(12.5) }, if is_dim { c.muted } else { c.text }, 150.0);
                painter.galley(pos2(center.x - galley.size().x / 2.0, center.y + size(index) + 3.0), galley, c.text);
            }
        }
        if hovered.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if response.clicked() {
            self.selected = hovered.map(|index| self.dots[index].0);
        }
        if let (true, Some(index)) = (response.double_clicked(), hovered) {
            self.open(self.dots[index].0, actions);
        }
        let density = self.density();
        painter.text(rect.left_bottom() + vec2(14.0, -12.0), Align2::LEFT_BOTTOM, density, text(12.5), c.muted);
        if let Some(dot) = self.selected {
            self.selection(ui, rect, dot, actions);
        }
    }

    /// How closely connected everything is, in words.
    fn density(&self) -> String {
        let notes = self.all.notes.len();
        let links = self.all.edges.len();
        let orphans = self.all.orphans().len();
        format!("{}  ·  {}  ·  {:.1} per note  ·  {} on their own", count(notes, "note"), count(links, "link"), links as f32 * 2.0 / notes.max(1) as f32, orphans)
    }

    fn open(&mut self, dot: Dot, actions: &mut Vec<Action>) {
        match dot {
            Dot::Note(_) => actions.push(Action::Edit(self.id(dot))),
            Dot::Topic(_) => self.show_topic(self.id(dot)),
        }
    }

    /// What is known about the chosen dot, on top of the map.
    fn selection(&mut self, ui: &mut Ui, map: Rect, dot: Dot, actions: &mut Vec<Action>) {
        let c = colors(ui);
        let mut near: Vec<(String, String, bool)> = Vec::new();
        match dot {
            Dot::Note(note) => {
                for edge in &self.all.edges {
                    let (other, is_out) = if edge.from == note { (edge.to, true) } else if edge.to == note { (edge.from, false) } else { continue };
                    let id = self.id(Dot::Note(other));
                    if !near.iter().any(|(known, ..)| *known == id) {
                        near.push((id, self.name(Dot::Note(other)), is_out || edge.kind == EdgeKind::Manual));
                    }
                }
            }
            Dot::Topic(topic) => near.extend(self.all.topic_notes[topic].iter().map(|note| (self.id(Dot::Note(*note)), self.name(Dot::Note(*note)), true))),
        }
        let height = (110.0 + near.len().min(8) as f32 * 33.0 + 10.0).min(map.height() - 24.0);
        let place = Rect::from_min_size(pos2(map.right() - 252.0, map.top() + 12.0), vec2(240.0, height));
        ui.interact(place, Id::new("chosen dot"), Sense::click_and_drag());
        ui.painter().rect(place, c.round(10), c.raised, Stroke::new(1.0, c.line), egui::StrokeKind::Inside);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(place.shrink(12.0)));
        ui.spacing_mut().item_spacing.y = 1.0;
        let title = one_line(&ui, &self.name(dot), bold(15.0), c.text, 210.0);
        ui.label(title);
        ui.add_space(4.0);
        if button(&mut ui, Kind::Primary, None, if matches!(dot, Dot::Note(_)) { "Open note" } else { "Show topic" }).clicked() {
            self.open(dot, actions);
        }
        ui.add_space(4.0);
        ScrollArea::vertical().show(&mut ui, |ui| {
            if near.is_empty() {
                ui.label(RichText::new("Not connected to anything.").font(text(13.0)).color(c.muted));
            }
            for (id, name, is_out) in near {
                let symbol = if is_out { icon::ARROW } else { icon::BACK };
                if flat(ui, symbol, &name, ui.available_width()).clicked() {
                    self.selected = self.dots.iter().map(|(dot, _)| *dot).find(|dot| self.id(*dot) == id);
                }
            }
        });
    }

    // -------------------------------------------------------------- topics

    fn topics(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors(ui);
        if self.form.is_none() && button(ui, Kind::Plain, Some(icon::ADD), "New topic").clicked() {
            self.form = Some(Form { id: String::new(), name: String::new(), kind: "concept".into(), aliases: String::new() });
        }
        self.topic_form(ui, actions);
        if self.all.topics.is_empty() {
            note_line(ui, "A topic is a word or name that several notes are about. Right-click a word in a note to add one, or take one of the names below.");
        }
        let same: Vec<_> = self.same.clone();
        for (a, b) in same {
            let (first, second) = (self.all.topics[a].clone(), self.all.topics[b].clone());
            section(ui, "", |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("\"{}\" and \"{}\" may be the same.", first.name, second.name)));
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        if button(ui, Kind::Plain, None, "Merge").clicked() {
                            actions.push(Action::change(move |store| store.merge_topics(&first.id, &second.id)));
                        }
                    });
                });
            });
        }
        for kind in TOPIC_KINDS {
            let of_kind: Vec<usize> = (0..self.all.topics.len()).filter(|topic| self.all.topics[*topic].kind == kind).collect();
            if of_kind.is_empty() {
                continue;
            }
            section(ui, &plural(kind), |ui| {
                for index in of_kind {
                    let topic = self.all.topics[index].clone();
                    let notes = &self.all.topic_notes[index];
                    let is_open = self.topic.as_ref() == Some(&topic.id);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let label = if topic.aliases.is_empty() { topic.name.clone() } else { format!("{}  ({})", topic.name, topic.aliases.join(", ")) };
                        let label = format!("{label}  ·  {}", count(notes.len(), "note"));
                        if flat(ui, if is_open { icon::OPENED } else { icon::RIGHT }, &label, ui.available_width() - 76.0).clicked() {
                            self.topic = (!is_open).then(|| topic.id.clone());
                        }
                        if icon_button(ui, icon::EDIT, "Edit topic", false).clicked() {
                            self.form = Some(Form { id: topic.id.clone(), name: topic.name.clone(), kind: topic.kind.clone(), aliases: topic.aliases.join(", ") });
                        }
                        let id = topic.id.clone();
                        if icon_button(ui, icon::TRASH, "Delete topic", false).clicked() {
                            actions.push(Action::change(move |store| store.delete_topic(&id)));
                        }
                    });
                    if is_open {
                        ui.indent(&topic.id, |ui| {
                            for note in notes {
                                note_link(ui, &self.all.notes[*note], "", actions);
                            }
                            // Where the notes meet other topics.
                            let related: Vec<String> = self.all.topics.iter().enumerate()
                                .filter(|(other, _)| *other != index && self.all.topic_notes[*other].iter().any(|note| notes.contains(note)))
                                .map(|(_, other)| other.name.clone())
                                .collect();
                            if !related.is_empty() {
                                ui.label(RichText::new(format!("Together with: {}", related.join(", "))).font(text(13.0)).color(c.muted));
                            }
                        });
                    }
                }
            });
        }
        if !self.ideas.is_empty() {
            section(ui, "Names found in the notes", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(6.0);
                    for (name, kind, notes) in &self.ideas {
                        let tip = format!("Add as {kind}, found in {}", count(*notes, "note"));
                        if pill(ui, Mark::Symbol(icon::ADD), name, &tip, None).clicked() {
                            actions.push(Action::AddTopic(name.clone(), kind));
                        }
                    }
                });
            });
        }
    }

    fn topic_form(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(form) = &mut self.form else { return };
        let mut is_done = false;
        section(ui, if form.id.is_empty() { "New topic" } else { "Edit topic" }, |ui| {
            ui.add(field(&mut form.name, "Name", 100).desired_width(320.0));
            ui.horizontal_wrapped(|ui| {
                for kind in TOPIC_KINDS {
                    if button(ui, if form.kind == kind { Kind::On } else { Kind::Plain }, None, kind).clicked() {
                        form.kind = kind.into();
                    }
                }
            });
            ui.add(field(&mut form.aliases, "Other names, with commas between them", 500).desired_width(420.0));
            ui.horizontal(|ui| {
                if button(ui, Kind::Primary, None, "Save").clicked() {
                    let aliases: Vec<String> = form.aliases.split(',').map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned).collect();
                    let (id, name, kind) = (form.id.clone(), form.name.clone(), form.kind.clone());
                    actions.push(Action::change(move |store| store.save_topic(&id, &name, &kind, &aliases).map(drop)));
                    is_done = !form.name.trim().is_empty();
                }
                is_done |= button(ui, Kind::Plain, None, "Cancel").clicked();
            });
        });
        if is_done {
            self.form = None;
        }
    }

    // ------------------------------------------------ clusters and review

    fn clusters(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        if self.clusters.is_empty() {
            return empty(ui, icon::GRAPH, "No clusters yet", "Notes that link to each other or use the same words are put together here.");
        }
        for (index, cluster) in self.clusters.iter().enumerate() {
            let title = format!("{}  ·  {}", cluster.name, count(cluster.notes.len(), "note"));
            section(ui, &title, |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 3.0), Sense::hover());
                ui.painter().rect_filled(rect.with_max_x(rect.left() + 60.0), 1, tag_color(TAG_COLORS[index % TAG_COLORS.len()]));
                for note in &cluster.notes {
                    note_link(ui, &self.all.notes[*note], "", actions);
                }
                let ids: Vec<String> = cluster.notes.iter().map(|note| self.all.notes[*note].id.clone()).collect();
                if button(ui, Kind::Plain, Some(icon::FOLDER), "Make this a group").clicked() {
                    actions.push(Action::EditGroup(None, ids));
                }
            });
        }
    }

    fn review(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        if self.findings.is_empty() && self.duplicates.is_empty() {
            return empty(ui, icon::CHECK, "Everything looks fine", "Notes without links, sources or titles would be listed here.");
        }
        if !self.duplicates.is_empty() {
            section(ui, "Nearly the same", |ui| {
                for (a, b, score) in &self.duplicates {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let half = (ui.available_width() - 60.0) / 2.0;
                        for note in [a, b] {
                            let note = &self.all.notes[*note];
                            if flat(ui, icon::NOTE, &note.label(), half).clicked() {
                                actions.push(Action::Edit(note.id.clone()));
                            }
                        }
                        ui.label(RichText::new(format!("{:.0} %", score * 100.0)).color(colors(ui).muted));
                    });
                }
            });
        }
        for (title, items) in &self.findings {
            section(ui, &format!("{title}  ·  {}", items.len()), |ui| {
                for item in items.iter().take(60) {
                    note_link(ui, &self.all.notes[item.note], &item.text, actions);
                }
                if items.len() > 60 {
                    note_line(ui, &format!("and {} more", items.len() - 60));
                }
            });
        }
    }

    #[cfg(test)]
    pub fn dots(&self) -> usize {
        self.dots.len()
    }
}

fn plural(kind: &str) -> String {
    let name = match kind {
        "person" => "People",
        "technology" => "Technologies",
        "concept" => "Concepts",
        "organization" => "Organizations",
        "location" => "Locations",
        other => other,
    };
    name.into()
}

/// A row that opens a note, with something about it on the right.
/// The same as a small button.
pub fn note_link_named(ui: &mut Ui, id: &str, label: &str, actions: &mut Vec<Action>) {
    if pill(ui, Mark::Symbol(icon::NOTE), label, "Open the note", None).clicked() {
        actions.push(Action::Edit(id.into()));
    }
}

pub fn note_link(ui: &mut Ui, note: &task_core::Note, hint: &str, actions: &mut Vec<Action>) {
    let c = colors(ui);
    let response = flat(ui, icon::NOTE, "", ui.available_width());
    response.widget_info(|| egui::WidgetInfo::labeled(WidgetType::Button, true, note.label()));
    let rect = response.rect;
    let hint = one_line(ui, hint, text(13.0), c.muted, rect.width() * 0.5);
    let label = one_line(ui, &note.label(), text(13.5), c.text, rect.width() - hint.size().x - 50.0);
    ui.painter().galley(pos2(rect.left() + 28.0, rect.center().y - label.size().y / 2.0), label, c.text);
    ui.painter().galley(pos2(rect.right() - 8.0 - hint.size().x, rect.center().y - hint.size().y / 2.0), hint, Color32::GRAY);
    if response.clicked() {
        actions.push(Action::Edit(note.id.clone()));
    }
}
