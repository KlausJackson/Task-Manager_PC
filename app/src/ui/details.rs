//! What is known about a note besides its text: dates, size, and what it has to do with other notes.

use egui::{Id, Layout, RichText, Ui};
use task_core::{EdgeKind, Millis, Result, Source, Store, Topic, TOPIC_KINDS};

use super::theme::{bold, colors, icon, text};
use super::time::{ago, local};
use super::widgets::*;
use super::{Action, Data};

pub struct Details {
    pub id: String,
    title: String,
    group: Option<String>,
    created: Millis,
    edited: Millis,
    words: usize,
    characters: usize,
    tasks: (usize, usize),
    links: Vec<Link>,
    linked_from: Vec<Link>,
    similar: Vec<Link>,
    topics: Vec<Topic>,
    sources: Vec<Source>,
}

struct Link {
    id: String,
    title: String,
    kind: Option<EdgeKind>,
}

impl Details {
    pub fn load(store: &Store, id: &str) -> Result<Self> {
        let note = store.note(id)?;
        let all = store.knowledge()?;
        let plain = note.plain();
        let done = note.body.iter().map(|block| block.checks()).fold((0, 0), |all, one| (all.0 + one.0, all.1 + one.1));
        let mut details = Self {
            id: id.into(),
            title: note.title,
            group: note.group_id.and_then(|id| store.group(&id).ok()).map(|group| group.name),
            created: note.created_at,
            edited: note.edited_at,
            words: plain.split_whitespace().count(),
            characters: plain.chars().count(),
            tasks: done,
            links: Vec::new(),
            linked_from: Vec::new(),
            similar: Vec::new(),
            topics: Vec::new(),
            sources: store.sources(Some(id))?,
        };
        let Some(here) = all.position(id) else { return Ok(details) };
        let link = |index: usize, kind| Link { id: all.notes[index].id.clone(), title: all.notes[index].label(), kind };
        for edge in &all.edges {
            // What is connected by hand has no direction.
            let is_manual = edge.kind == EdgeKind::Manual;
            let (list, other) = match () {
                _ if edge.from == here => (&mut details.links, edge.to),
                _ if edge.to == here && is_manual => (&mut details.links, edge.from),
                _ if edge.to == here => (&mut details.linked_from, edge.from),
                _ => continue,
            };
            if !list.iter().any(|link| link.id == all.notes[other].id) {
                list.push(link(other, Some(edge.kind)));
            }
        }
        let is_known = |id: &str| details.links.iter().chain(&details.linked_from).any(|link| link.id == id);
        let similar = all.similar(here).into_iter().filter(|(index, _)| !is_known(&all.notes[*index].id));
        details.similar = similar.take(5).map(|(index, _)| link(index, None)).collect();
        details.topics = all.topics.iter().zip(&all.topic_notes).filter(|(_, notes)| notes.contains(&here)).map(|(topic, _)| topic.clone()).collect();
        Ok(details)
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(12.0);
    ui.label(RichText::new(title).font(bold(13.0)).color(colors(ui).muted));
}

fn fact(ui: &mut Ui, name: &str, value: &str) {
    let c = colors(ui);
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 22.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new(name).font(text(13.5)).color(c.muted));
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| ui.label(RichText::new(value).font(text(13.5))));
        });
    });
}

fn note_row(ui: &mut Ui, link: &Link, here: &str, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let extra = if link.kind.is_none() || link.kind == Some(EdgeKind::Manual) { 38.0 } else { 0.0 };
        let hint = match link.kind {
            Some(EdgeKind::Reference) => "Named in the text",
            Some(EdgeKind::Embed) => "Shown inside",
            Some(EdgeKind::Map) => "In a mind map",
            Some(EdgeKind::Source) => "A source",
            Some(EdgeKind::Manual) => "Connected by hand",
            None => "Uses similar words",
        };
        if flat(ui, icon::NOTE, &link.title, ui.available_width() - extra).on_hover_text(hint).clicked() {
            actions.push(Action::CloseDialog);
            actions.push(Action::Edit(link.id.clone()));
        }
        match link.kind {
            None if icon_button(ui, icon::LINK, "Connect the two notes", false).clicked() => {
                actions.push(Action::Connect(here.into(), link.id.clone(), true));
            }
            Some(EdgeKind::Manual) if icon_button(ui, icon::CLOSE, "Remove the connection", false).clicked() => {
                actions.push(Action::Connect(here.into(), link.id.clone(), false));
            }
            _ => {}
        }
    });
}

pub fn show(ui: &mut Ui, details: &Details, data: &Data, actions: &mut Vec<Action>) {
    let c = colors(ui);
    let date = |time: Millis| local(time).format("%-d %b %Y, %H:%M").to_string();
    ui.spacing_mut().item_spacing.y = 3.0;
    let title = one_line(ui, title_or_untitled(&details.title), bold(16.0), c.text, ui.available_width());
    ui.label(title);
    ui.add_space(6.0);
    fact(ui, "Created", &date(details.created));
    fact(ui, "Edited", &if super::now() - details.edited < 86_400_000 { ago(details.edited) } else { date(details.edited) });
    fact(ui, "Words", &details.words.to_string());
    fact(ui, "Characters", &details.characters.to_string());
    if details.tasks.1 > 0 {
        fact(ui, "Tasks done", &format!("{} of {}", details.tasks.0, details.tasks.1));
    }
    if let Some(name) = &details.group {
        fact(ui, "Group", name);
    }

    section(ui, "Links to");
    if details.links.is_empty() {
        ui.label(RichText::new("Write [[ to name another note.").font(text(13.0)).color(c.muted));
    }
    details.links.iter().for_each(|link| note_row(ui, link, &details.id, actions));
    let connect = button(ui, Kind::Plain, Some(icon::LINK), "Connect a note");
    menu(&connect, |ui| {
        if let Some((id, _)) = choose_note(ui, data, &details.id) {
            actions.push(Action::Connect(details.id.clone(), id, true));
        }
    });

    if !details.linked_from.is_empty() {
        section(ui, "Linked from");
        details.linked_from.iter().for_each(|link| note_row(ui, link, &details.id, actions));
    }
    if !details.similar.is_empty() {
        section(ui, "May belong together");
        details.similar.iter().for_each(|link| note_row(ui, link, &details.id, actions));
    }

    section(ui, "Topics");
    if details.topics.is_empty() {
        ui.label(RichText::new("Right-click a word in the text to make it a topic.").font(text(13.0)).color(c.muted));
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::splat(6.0);
        for topic in &details.topics {
            if pill(ui, Mark::Symbol(icon::TAG), &topic.name, &topic.kind, Some(c.text)).clicked() {
                actions.push(Action::CloseDialog);
                actions.push(Action::ShowTopic(topic.id.clone()));
            }
        }
    });

    section(ui, "Sources");
    for source in &details.sources {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let symbol = if source.kind == "link" { icon::WEB } else { icon::NOTE };
            if flat(ui, symbol, title_or_untitled(&source.title), ui.available_width() - 38.0).on_hover_text(&source.target).clicked() {
                actions.push(if source.kind == "note" { Action::Edit(source.target.clone()) } else { Action::OpenLink(source.target.clone()) });
            }
            if icon_button(ui, icon::CLOSE, "Remove source", false).clicked() {
                actions.push(Action::DeleteSource(source.id.clone()));
            }
        });
    }
    let id = Id::new("new source");
    let mut target: String = ui.data_mut(|data| data.get_temp(id)).unwrap_or_default();
    let edit = ui.add(field(&mut target, "Add a link or a file path", 2000).desired_width(ui.available_width()));
    if edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) && !target.trim().is_empty() {
        actions.push(Action::AddSource(details.id.clone(), target.trim().into()));
        target.clear();
    }
    ui.data_mut(|data| data.insert_temp(id, target));
}

/// The rows of a menu that finds a note by its title. Returns id and title.
pub fn choose_note(ui: &mut Ui, data: &Data, except: &str) -> Option<(String, String)> {
    let id = Id::new("choose note");
    let mut words: String = ui.data_mut(|data| data.get_temp(id)).unwrap_or_default();
    ui.add(field(&mut words, "Find a note…", 100).desired_width(ui.available_width()));
    let lower = words.trim().to_lowercase();
    let mut chosen = None;
    for entry in data.names.iter().filter(|entry| entry.id != except && entry.title.to_lowercase().contains(&lower)).take(12) {
        if menu_item(ui, icon::NOTE, title_or_untitled(&entry.title)) {
            chosen = Some((entry.id.clone(), entry.title.clone()));
            words.clear();
        }
    }
    ui.data_mut(|data| data.insert_temp(id, words));
    chosen
}

/// The kinds of topics as rows of a menu.
pub fn choose_kind(ui: &mut Ui) -> Option<&'static str> {
    TOPIC_KINDS.into_iter().find(|kind| {
        let mut label = kind.to_string();
        label[..1].make_ascii_uppercase();
        menu_item(ui, icon::TAG, &label)
    })
}
