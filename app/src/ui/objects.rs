//! How drawings, mind maps and other notes look between the lines of a note.

use egui::text::TextFormat;
use egui::{pos2, vec2, Align2, CursorIcon, Id, Rect, Sense, Stroke, StrokeKind, Ui, WidgetType};

use super::canvas::{aspect, paint_preview};
use super::doc::{Object, Thing};
use super::theme::{bold, colors, icon, symbols, text};
use super::widgets::*;
use super::Data;

const CLOSED: f32 = 52.0;
/// Free space between two of them.
const GAP: f32 = 8.0;

pub enum Event {
    Toggle,
    Edit,
    Copy,
    Cut,
    Duplicate,
    Move { up: bool },
    Delete,
}

pub fn name(thing: &Thing) -> &'static str {
    match thing {
        Thing::Drawing(_) => "Drawing",
        Thing::Mindmap(_) => "Mind map",
        Thing::Table(_) => "Table",
        Thing::Embed(_) => "Note",
        Thing::Unreadable(..) => "Unknown block",
    }
}

/// The rest of the line on the right stays empty.
fn width(available: f32, is_open: bool) -> f32 {
    let usual = if is_open { (available * 0.72).min(680.0) } else { (available * 0.6).min(440.0) };
    usual.max(200.0).min(available)
}

pub fn height(ui: &Ui, id: Id, object: &Object, is_open: bool, available: f32, data: &Data) -> f32 {
    if let Thing::Table(table) = &object.thing {
        return super::table::height(ui, id, table, available);
    }
    let inner = match &object.thing {
        _ if !is_open => CLOSED,
        Thing::Drawing(_) | Thing::Mindmap(_) => (width(available, true) * aspect(&object.thing)).clamp(130.0, 380.0),
        Thing::Embed(id) => 46.0 + embedded(ui, id, width(available, true) - 32.0, data).map_or(24.0, |galley| galley.size().y),
        Thing::Table(_) | Thing::Unreadable(..) => CLOSED,
    };
    (inner + GAP).round()
}

fn embedded(ui: &Ui, id: &str, width: f32, data: &Data) -> Option<std::sync::Arc<egui::Galley>> {
    let note = data.embeds.get(id)?;
    let content: String = note.plain().trim().chars().take(4000).collect();
    let content = if content.is_empty() { "This note has no text yet.".into() } else { content };
    Some(lines(ui, &content, TextFormat::simple(text(14.0), colors(ui).text), width, 14))
}

/// `row` is all of the line. One click opens or closes the preview, two edit it.
pub fn show(ui: &mut Ui, row: Rect, id: Id, object: &Object, is_selected: bool, data: &Data) -> Option<Event> {
    let c = colors(ui);
    // Nothing happens on the empty part, not even a caret is set there.
    ui.interact(row, id.with("free"), Sense::click());
    let is_open = object.is_open;
    let place = Rect::from_min_size(row.min + vec2(0.0, GAP / 2.0), vec2(width(row.width(), is_open), (row.height() - GAP).max(8.0)));
    let response = ui.interact(place, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let kind = name(&object.thing);
    describe(&response, WidgetType::Button, kind);
    if !ui.is_rect_visible(place) {
        return None;
    }
    let border = if is_selected { Stroke::new(2.0, c.primary) } else if response.hovered() { Stroke::new(1.0, c.muted) } else { Stroke::new(1.0, c.line) };
    ui.painter().rect(place, c.round(9), c.card, border, StrokeKind::Inside);
    let painter = ui.painter().with_clip_rect(place.shrink(1.0).intersect(ui.clip_rect()));
    let symbol = match object.thing {
        Thing::Mindmap(_) => icon::GRAPH,
        Thing::Embed(_) => icon::NOTE,
        _ => icon::DRAW,
    };

    if let (true, Thing::Embed(note)) = (is_open, &object.thing) {
        let title = data.embeds.get(note).map_or("This note is gone", |note| title_or_untitled(&note.title));
        let title = one_line(ui, title, bold(15.0), c.text, place.width() - 60.0);
        painter.vline(place.left() + 2.0, place.y_range().shrink(2.0), Stroke::new(3.0, c.primary));
        painter.text(place.min + vec2(24.0, 20.0), Align2::CENTER_CENTER, symbol, symbols(14.0), c.muted);
        painter.galley(place.min + vec2(40.0, 20.0 - title.size().y / 2.0), title, c.text);
        if let Some(galley) = embedded(ui, note, place.width() - 32.0, data) {
            painter.galley(place.min + vec2(16.0, 36.0), galley, c.text);
        }
    } else if is_open && paint_preview(&painter, place.shrink(6.0), &object.thing, &data.pictures, &c) {
        // The picture says it all.
    } else {
        let thumbnail = Rect::from_min_size(place.min + vec2(5.0, 5.0), vec2((place.width() * 0.4).min(150.0), place.height() - 10.0));
        painter.rect_filled(thumbnail, c.round(6), c.hover);
        let is_seen = paint_preview(&painter, thumbnail.shrink(1.0), &object.thing, &data.pictures, &c);
        if !is_seen {
            painter.text(thumbnail.center(), Align2::CENTER_CENTER, symbol, symbols(18.0), c.muted);
        }
        let details = match &object.thing {
            Thing::Drawing(art) if art.shapes.is_empty() && art.picture.is_none() => "Empty, double-click to draw".into(),
            Thing::Drawing(_) => "Click for a preview, double-click to edit, right-click for more".into(),
            Thing::Mindmap(map) => count(map.nodes.len(), "idea"),
            Thing::Embed(_) => "Shown from another note".into(),
            Thing::Table(_) => String::new(),
            Thing::Unreadable(..) => "Made by a newer version".into(),
        };
        let title = match &object.thing {
            Thing::Embed(id) => data.embeds.get(id).map_or("This note is gone", |note| title_or_untitled(&note.title)),
            Thing::Mindmap(map) => map.nodes.first().map(|node| node.text.as_str()).filter(|text| !text.is_empty()).unwrap_or(kind),
            _ => kind,
        };
        let left = thumbnail.right() + 12.0;
        let room = place.right() - left - 10.0;
        let title = one_line(ui, title, bold(14.0), c.text, room);
        let details = one_line(ui, &details, text(13.0), c.muted, room);
        painter.galley(pos2(left, place.center().y - title.size().y), title, c.text);
        painter.galley(pos2(left, place.center().y + 1.0), details, c.muted);
    }
    let mut event = None;
    context_menu(&response, |ui| {
        if !matches!(object.thing, Thing::Unreadable(..)) && menu_hint(ui, if matches!(object.thing, Thing::Embed(_)) { "Open the note" } else { "Edit" }, "Double-click") {
            event = Some(Event::Edit);
        }
        if menu_hint(ui, if is_open { "Make small" } else { "Make large" }, "Click") {
            event = Some(Event::Toggle);
        }
        ui.separator();
        for (label, happens) in [("Copy", Event::Copy), ("Cut", Event::Cut), ("Duplicate", Event::Duplicate), ("Move up", Event::Move { up: true }), ("Move down", Event::Move { up: false })] {
            if menu_hint(ui, label, "") {
                event = Some(happens);
            }
        }
        ui.separator();
        if menu_danger(ui, icon::TRASH, &format!("Delete the {}", kind.to_lowercase())) {
            event = Some(Event::Delete);
        }
    });
    if event.is_some() {
        return event;
    }
    if response.double_clicked() {
        return Some(Event::Edit);
    }
    response.clicked().then_some(Event::Toggle)
}
