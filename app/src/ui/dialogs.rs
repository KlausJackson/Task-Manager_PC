//! Questions, and the forms for tags and groups.

use egui::{vec2, Color32, Context, Id, Key, Layout, Modal, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2};
use task_core::{Group, Note, Tag};

use super::theme::{self, bold, colors, tag_color, text, TAG_COLORS};
use super::time::ago;
use super::widgets::*;
use super::details::{self, Details};
use super::{Action, Data, NewFor};

/// A question before something that cannot be undone.
#[derive(Clone, Debug)]
pub struct Confirm {
    pub title: String,
    pub text: String,
    pub button: &'static str,
    pub action: Action,
    /// A milder answer than `action`.
    pub other: Option<(&'static str, Action)>,
}

impl Confirm {
    pub fn delete_group(group: &Group) -> Self {
        Self {
            title: format!("Delete the group \"{}\"?", group.name),
            text: "The notes inside will not be deleted.".into(),
            button: "Delete",
            action: Action::DeleteGroup(group.id.clone()),
            other: None,
        }
    }
}

pub enum Dialog {
    /// `below` is the form that asked. It comes back if the answer is no.
    Confirm { confirm: Confirm, below: Option<Box<Dialog>> },
    Tag(TagForm),
    Group(GroupForm),
    Details(Details),
}

pub struct TagForm {
    pub id: Option<String>,
    pub name: String,
    pub color: String,
    pub error: String,
    pub new_for: NewFor,
    /// All notes, to put the tag on several at once.
    notes: Vec<Note>,
    keywords: String,
    /// The name gets the keyboard in the next frame.
    pub focus: bool,
}

impl TagForm {
    pub fn new(tag: Option<Tag>, new_for: NewFor, notes: Vec<Note>, tag_count: usize) -> Self {
        let color = tag.as_ref().map_or(TAG_COLORS[tag_count % TAG_COLORS.len()].into(), |tag| tag.color.clone());
        let (id, name) = tag.map_or((None, String::new()), |tag| (Some(tag.id), tag.name));
        Self { id, name, color, error: String::new(), new_for, notes, keywords: String::new(), focus: true }
    }
}

pub struct GroupForm {
    pub id: Option<String>,
    pub name: String,
    pub tag_ids: Vec<String>,
    pub error: String,
    /// They go into the new group.
    pub notes: Vec<String>,
    /// The name gets the keyboard in the next frame.
    pub focus: bool,
}

impl GroupForm {
    pub fn new(group: Option<Group>, notes: Vec<String>, tag: Option<String>) -> Self {
        let (id, name, tag_ids) = match group {
            Some(group) => (Some(group.id), group.name, group.tag_ids),
            None => (None, String::new(), tag.into_iter().collect()),
        };
        Self { id, name, tag_ids, error: String::new(), notes, focus: true }
    }
}

pub fn show(ctx: &Context, dialog: &mut Dialog, data: &Data, actions: &mut Vec<Action>) {
    let id = match dialog {
        Dialog::Confirm { .. } => "confirm",
        Dialog::Tag(_) => "tag",
        Dialog::Group(_) => "group",
        Dialog::Details(_) => "details",
    };
    let before = actions.len();
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(24).corner_radius(theme::of(ctx.global_style().visuals.dark_mode).round(14));
    let modal = Modal::new(Id::new(id)).frame(frame).backdrop_color(Color32::from_black_alpha(90));
    let response = modal.show(ctx, |ui| {
        ui.set_width(if matches!(dialog, Dialog::Confirm { .. }) { 370.0 } else { 420.0 });
        ui.spacing_mut().item_spacing.y = 12.0;
        match dialog {
            Dialog::Confirm { confirm, .. } => show_confirm(ui, confirm, actions),
            Dialog::Tag(form) => show_tag(ui, form, actions),
            Dialog::Group(form) => show_group(ui, form, data, actions),
            Dialog::Details(found) => {
                let height = (ui.ctx().content_rect().height() - 140.0).max(200.0);
                ScrollArea::vertical().max_height(height).show(ui, |ui| {
                    ui.set_max_width(ui.available_width() - 12.0);
                    details::show(ui, found, data, actions);
                });
            }
        }
    });
    if response.should_close() && actions.len() == before {
        actions.push(Action::CloseDialog);
    }
}

fn heading(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).font(bold(18.0)));
}

fn show_confirm(ui: &mut Ui, confirm: &Confirm, actions: &mut Vec<Action>) {
    heading(ui, &confirm.title);
    ui.label(RichText::new(&confirm.text).color(colors(ui).muted));
    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
        if button(ui, Kind::Danger, None, confirm.button).clicked() {
            actions.push(Action::CloseDialog);
            actions.push(confirm.action.clone());
        }
        if let Some((label, action)) = &confirm.other {
            if button(ui, Kind::Plain, None, label).clicked() {
                actions.push(Action::CloseDialog);
                actions.push(action.clone());
            }
        }
        if button(ui, Kind::Plain, None, "Cancel").clicked() {
            actions.push(Action::CloseDialog);
        }
    });
}

/// The name of a tag or group. Returns whether Enter was pressed.
fn name_field(ui: &mut Ui, name: &mut String, hint: &str, limit: usize, focus: &mut bool) -> bool {
    let response = ui.add(field(name, hint, limit).desired_width(f32::INFINITY));
    if std::mem::take(focus) {
        response.request_focus();
    }
    response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))
}

/// Error text and buttons at the end of a form.
fn finish(ui: &mut Ui, error: &str, is_existing: bool, submit: bool, save: Action, delete: Action, actions: &mut Vec<Action>) {
    if !error.is_empty() {
        ui.label(RichText::new(error).color(colors(ui).danger));
    }
    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
        if button(ui, Kind::Primary, None, if is_existing { "Save" } else { "Create" }).clicked() || submit {
            actions.push(save);
        }
        if button(ui, Kind::Plain, None, "Cancel").clicked() {
            actions.push(Action::CloseDialog);
        }
        if is_existing {
            ui.with_layout(Layout::left_to_right(egui::Align::Center), |ui| {
                if button(ui, Kind::Danger, None, "Delete").clicked() {
                    actions.push(delete);
                }
            });
        }
    });
}

fn show_tag(ui: &mut Ui, form: &mut TagForm, actions: &mut Vec<Action>) {
    heading(ui, if form.id.is_some() { "Edit tag" } else { "New tag" });
    let submit = name_field(ui, &mut form.name, "Name", 50, &mut form.focus);
    ui.horizontal(|ui| {
        for value in TAG_COLORS {
            let is_chosen = form.color.eq_ignore_ascii_case(value);
            if swatch(ui, tag_color(value), is_chosen, &format!("Color {value}")) {
                form.color = value.into();
            }
        }
        let mut color = tag_color(&form.color);
        let picker = ui.color_edit_button_srgba(&mut color).on_hover_text("Custom color");
        if picker.changed() {
            form.color = format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b());
        }
    });
    if let Some(tag) = form.id.clone() {
        ui.label(RichText::new("Notes with this tag").font(bold(13.5)).color(colors(ui).muted));
        ui.add(field(&mut form.keywords, "Search notes to add…", 200).desired_width(f32::INFINITY));
        tagged_notes(ui, form, &tag, actions);
    }
    let delete = Action::Ask(Box::new(Confirm {
        title: format!("Delete the tag \"{}\"?", form.name),
        text: "It is taken off all notes and groups. They stay.".into(),
        button: "Delete",
        action: Action::DeleteTag(form.id.clone().unwrap_or_default()),
        other: None,
    }));
    finish(ui, &form.error, form.id.is_some(), submit, Action::SaveTag, delete, actions);
}

fn swatch(ui: &mut Ui, color: Color32, is_chosen: bool, label: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    describe(&response, egui::WidgetType::Button, label);
    ui.painter().circle_filled(rect.center(), 10.0, color);
    if is_chosen || response.hovered() || response.has_focus() {
        ui.painter().circle_stroke(rect.center(), 12.0, Stroke::new(2.0, if is_chosen { color } else { colors(ui).line }));
    }
    response.clicked()
}

fn tagged_notes(ui: &mut Ui, form: &mut TagForm, tag: &str, actions: &mut Vec<Action>) {
    let c = colors(ui);
    let keywords = form.keywords.trim().to_lowercase();
    list_frame(ui).show(ui, |ui| {
        ScrollArea::vertical().max_height(216.0).min_scrolled_height(216.0).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut found = form.notes.iter_mut().filter(|note| note.matches(&keywords)).take(30).peekable();
            if found.peek().is_none() {
                ui.add_space(10.0);
                ui.vertical_centered(|ui| ui.label(RichText::new("No matching notes.").color(c.muted)));
                ui.add_space(10.0);
            }
            for note in found {
                let is_on = note.tag_ids.iter().any(|id| id == tag);
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
                let label = title_or_untitled(&note.title);
                response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, is_on, label));
                if response.hovered() || response.has_focus() {
                    ui.painter().rect_filled(rect, 0, c.hover);
                }
                let check = egui::Rect::from_center_size(rect.left_center() + vec2(20.0, 0.0), Vec2::splat(16.0));
                paint_check(ui.painter(), &c, check, is_on, response.hovered());
                let time = one_line(ui, &ago(note.edited_at), text(13.0), c.muted, 110.0);
                let time_left = rect.right() - 12.0 - time.size().x;
                let name = one_line(ui, label, text(14.0), c.text, time_left - rect.left() - 46.0);
                let y = |height: f32| rect.center().y - height / 2.0;
                ui.painter().galley(egui::pos2(rect.left() + 36.0, y(name.size().y)), name, c.text);
                ui.painter().galley(egui::pos2(time_left, y(time.size().y)), time, c.muted);
                if response.clicked() {
                    actions.push(Action::TagNote { tag: tag.into(), note: note.id.clone(), on: !is_on });
                    if is_on { note.tag_ids.retain(|id| id != tag) } else { note.tag_ids.push(tag.into()) }
                }
            }
        });
    });
}

fn show_group(ui: &mut Ui, form: &mut GroupForm, data: &Data, actions: &mut Vec<Action>) {
    heading(ui, if form.id.is_some() { "Edit group" } else { "New group" });
    let submit = name_field(ui, &mut form.name, "Group name", 100, &mut form.focus);
    if !data.tags.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(6.0);
            for tag in &data.tags {
                let is_on = form.tag_ids.contains(&tag.id);
                let c = colors(ui);
                let response = pill(ui, Mark::tag(tag), &tag.name, "Tag", is_on.then_some(c.on_soft));
                if is_on {
                    ui.painter().rect_stroke(response.rect, 16, Stroke::new(2.0, c.primary), StrokeKind::Inside);
                }
                if response.clicked() {
                    if is_on { form.tag_ids.retain(|id| *id != tag.id) } else { form.tag_ids.push(tag.id.clone()) }
                }
            }
        });
    }
    let group = data.group(form.id.as_deref().unwrap_or_default());
    let delete = group.map_or(Action::CloseDialog, |group| Action::Ask(Box::new(Confirm::delete_group(group))));
    finish(ui, &form.error, form.id.is_some(), submit, Action::SaveGroup, delete, actions);
}
