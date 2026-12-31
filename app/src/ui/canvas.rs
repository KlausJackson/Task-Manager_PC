//! Drawings and mind maps: their previews in a note, and the page where they are edited.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::{
    pos2, vec2, Align, Align2, Color32, ColorImage, Context, CornerRadius, CursorIcon, Event, FontId, Frame, Id, Key,
    Layout, Modifiers, Painter, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind, TextEdit, TextureHandle,
    TextureOptions, Ui, UiBuilder, Vec2,
};
use task_core::{rounded, Drawing, MindMap, Picture, Shape, Tool};

use super::doc::Thing;
use super::theme::{bold, colors, icon, tag_color, text, Colors, TAG_COLORS};
use super::widgets::*;
use super::{Action, Data};
use mindmap::{Picked, Wire};

#[path = "mindmap.rs"]
mod mindmap;

const MAX_UNDO: usize = 100;
const WIDTHS: [(f32, &str); 4] = [(2.0, "Thin"), (4.0, "Medium"), (8.0, "Thick"), (16.0, "Very thick")];
const NODE_TEXT: f32 = 14.0;
const NODE_WIDTH: f32 = 170.0;
/// The largest side of a texture. Larger pictures are cut into tiles.
const TILE: usize = 1024;

/// Where the paper is on the screen.
#[derive(Clone, Copy, Debug)]
struct Camera {
    offset: Vec2,
    zoom: f32,
}

impl Camera {
    fn screen(&self, point: [f32; 2]) -> Pos2 {
        (vec2(point[0], point[1]) * self.zoom + self.offset).to_pos2()
    }

    fn paper(&self, pos: Pos2) -> [f32; 2] {
        let point = (pos.to_vec2() - self.offset) / self.zoom;
        rounded([point.x, point.y])
    }

    /// Shows everything between two corners. Small things are not blown up.
    fn fit(bounds: ([f32; 2], [f32; 2]), rect: Rect, max_zoom: f32) -> Self {
        let (min, max) = (pos2(bounds.0[0], bounds.0[1]), pos2(bounds.1[0], bounds.1[1]));
        let size = (max - min).max(Vec2::splat(1.0));
        let zoom = (rect.width() / size.x).min(rect.height() / size.y).min(max_zoom).max(0.001);
        Self { offset: rect.center().to_vec2() - (min + size / 2.0).to_vec2() * zoom, zoom }
    }

    fn zoom_at(&mut self, pos: Pos2, factor: f32) {
        let zoom = (self.zoom * factor).clamp(0.1, 8.0);
        self.offset = pos.to_vec2() - (pos.to_vec2() - self.offset) * (zoom / self.zoom);
        self.zoom = zoom;
    }
}

// ---------------------------------------------------------------- pictures

/// Decoded pictures behind drawings. They live as long as the open note.
#[derive(Default)]
pub struct Pictures {
    folder: PathBuf,
    loaded: RefCell<HashMap<String, Vec<(Rect, TextureHandle)>>>,
}

impl Pictures {
    pub fn new(folder: &Path) -> Self {
        Self { folder: folder.join("attachments"), loaded: RefCell::default() }
    }

    pub fn forget(&self) {
        self.loaded.borrow_mut().clear();
    }

    fn paint(&self, painter: &Painter, picture: &Picture, camera: &Camera, c: &Colors) {
        let mut loaded = self.loaded.borrow_mut();
        let tiles = loaded.entry(picture.file.clone()).or_insert_with(|| self.load(painter.ctx(), picture).unwrap_or_default());
        if tiles.is_empty() {
            let rect = Rect::from_two_pos(camera.screen([0.0, 0.0]), camera.screen([picture.width, picture.height]));
            painter.rect(rect, 0, c.hover, Stroke::new(1.0, c.line), StrokeKind::Inside);
            painter.text(rect.center(), Align2::CENTER_CENTER, "The picture is missing", text(13.0), c.muted);
        }
        for (part, texture) in tiles.iter() {
            let rect = Rect::from_min_max(camera.screen(part.min.into()), camera.screen(part.max.into()));
            painter.image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        }
    }

    fn load(&self, ctx: &Context, picture: &Picture) -> Option<Vec<(Rect, TextureHandle)>> {
        // The name comes from the database, but it must not lead out of the folder.
        if Path::new(&picture.file).components().any(|part| !matches!(part, std::path::Component::Normal(_))) {
            return None;
        }
        let (width, height, pixels) = crate::system::read_png(&self.folder.join(&picture.file)).ok()?;
        let scale = vec2(picture.width / width as f32, picture.height / height as f32);
        let mut tiles = Vec::new();
        for top in (0..height).step_by(TILE) {
            for left in (0..width).step_by(TILE) {
                let (w, h) = ((width - left).min(TILE), (height - top).min(TILE));
                let part = (top..top + h).flat_map(|y| &pixels[(y * width + left) * 4..][..w * 4]).copied().collect::<Vec<u8>>();
                let image = ColorImage::from_rgba_unmultiplied([w, h], &part);
                let texture = ctx.load_texture(format!("{} {left} {top}", picture.file), image, TextureOptions::LINEAR);
                let min = vec2(left as f32, top as f32) * scale;
                tiles.push((Rect::from_min_size(min.to_pos2(), vec2(w as f32, h as f32) * scale), texture));
            }
        }
        Some(tiles)
    }
}

// ---------------------------------------------------------------- painting

fn ink(color: &str, c: &Colors) -> Color32 {
    if color.is_empty() { c.text } else { tag_color(color) }
}

fn font(size: f32, zoom: f32) -> FontId {
    // In steps, or every step of zooming would draw a new set of letters.
    text(((size * zoom * 2.0).round() / 2.0).clamp(1.0, 200.0))
}

fn paint_shape(painter: &Painter, shape: &Shape, camera: &Camera, c: &Colors) {
    let color = ink(&shape.color, c);
    let stroke = Stroke::new((shape.width * camera.zoom).max(0.7), color);
    let (Some(first), Some(last)) = (shape.points.first(), shape.points.last()) else { return };
    let (first, last) = (camera.screen(*first), camera.screen(*last));
    match shape.tool {
        Tool::Pen | Tool::Marker => {
            let stroke = if shape.tool == Tool::Marker { Stroke::new(stroke.width * 3.0, color.gamma_multiply(0.35)) } else { stroke };
            // Points closer than a pixel cannot be seen, but they would cost time.
            let mut points = vec![first];
            for point in shape.points.iter().map(|point| camera.screen(*point)) {
                if points.last().is_none_or(|last| last.distance_sq(point) >= 1.0) {
                    points.push(point);
                }
            }
            let is_solid = shape.tool == Tool::Pen && stroke.width > 2.0;
            if points.len() == 1 || is_solid {
                painter.circle_filled(first, stroke.width / 2.0, stroke.color);
            }
            if points.len() > 1 {
                if is_solid {
                    painter.circle_filled(points[points.len() - 1], stroke.width / 2.0, stroke.color);
                }
                painter.line(points, stroke);
            }
        }
        Tool::Line => drop(painter.line_segment([first, last], stroke)),
        Tool::Arrow => {
            painter.line_segment([first, last], stroke);
            let back = (first - last).normalized() * (shape.width * 2.0 + 8.0) * camera.zoom;
            for angle in [0.5_f32, -0.5] {
                painter.line_segment([last, last + egui::emath::Rot2::from_angle(angle) * back], stroke);
            }
        }
        Tool::Box => drop(painter.rect_stroke(Rect::from_two_pos(first, last), 0, stroke, StrokeKind::Middle)),
        Tool::Oval => {
            let rect = Rect::from_two_pos(first, last);
            // As many corners as nobody can see.
            let count = (rect.size().max_elem().sqrt() * 4.0).clamp(24.0, 160.0) as usize;
            let point = |index: usize| {
                let angle = index as f32 / count as f32 * std::f32::consts::TAU;
                rect.center() + vec2(angle.cos() * rect.width(), angle.sin() * rect.height()) / 2.0
            };
            painter.add(egui::Shape::closed_line((0..count).map(point).collect(), stroke));
        }
        Tool::Text => {
            let font = font(shape.width * 6.0, camera.zoom);
            if font.size >= 3.0 {
                painter.text(first, Align2::LEFT_TOP, &shape.text, font, color);
            } else {
                painter.hline(first.x..=first.x + shape.text.chars().count() as f32 * font.size * 0.5, first.y + 1.0, Stroke::new(1.0, color));
            }
        }
    }
}

fn paint_drawing(painter: &Painter, art: &Drawing, camera: &Camera, pictures: &Pictures, c: &Colors) {
    if let Some(picture) = &art.picture {
        pictures.paint(painter, picture, camera, c);
    }
    for shape in &art.shapes {
        paint_shape(painter, shape, camera, c);
    }
}

/// Returns where the nodes are.
fn paint_map(painter: &Painter, map: &MindMap, camera: &Camera, selected: &[u32], picked: Option<Wire>, c: &Colors) -> Vec<(u32, Rect)> {
    let font = font(NODE_TEXT, camera.zoom);
    let is_readable = font.size >= 4.0;
    let places: Vec<_> = map
        .nodes
        .iter()
        .map(|node| {
            let label = if node.text.is_empty() { " " } else { &node.text };
            let is_root = node.parent.is_none();
            let font = if is_root { FontId::new(font.size, bold(1.0).family) } else { font.clone() };
            let front = if is_root { c.on_primary } else { c.text };
            let galley = is_readable.then(|| painter.layout(label.into(), font, front, NODE_WIDTH * camera.zoom));
            let size = galley.as_ref().map_or_else(
                || vec2((label.chars().count() as f32 * 7.0).min(NODE_WIDTH), 18.0) * camera.zoom,
                |galley| galley.size(),
            );
            let more = if node.note.is_some() { 20.0 } else { 0.0 };
            let rect = Rect::from_center_size(camera.screen(node.at), size + vec2(24.0 + more, 14.0) * camera.zoom);
            (node, rect, galley)
        })
        .collect();
    let rect_of = |id: u32| places.iter().find(|(node, ..)| node.id == id).map(|(_, rect, _)| *rect);
    let width = (2.0 * camera.zoom).max(0.8);
    let stroke = |wire: Wire, color: Color32| if picked == Some(wire) { Stroke::new(width + 2.0, c.primary) } else { Stroke::new(width, color) };
    for (node, rect, _) in &places {
        let Some(parent) = node.parent.and_then(rect_of) else { continue };
        let color = if node.color.is_empty() { mix_line(c) } else { ink(&node.color, c) };
        mindmap::paint_line(painter, mindmap::bend(parent, *rect, camera.zoom), stroke(Wire::Branch(node.id), color), false, camera.zoom);
    }
    for (a, b) in &map.links {
        if let (Some(from), Some(to)) = (rect_of(*a), rect_of(*b)) {
            mindmap::paint_line(painter, mindmap::bend(from, to, camera.zoom), stroke(Wire::Arrow(*a, *b), c.muted), true, camera.zoom);
        }
    }
    let mut rects = Vec::new();
    for (node, rect, galley) in places {
        let is_root = node.parent.is_none();
        let tint = if node.color.is_empty() { c.primary } else { ink(&node.color, c) };
        let fill = if is_root { tint } else { super::theme::mix(c.raised, tint, 0.14) };
        let radius = CornerRadius::same((f32::from(c.round(9)) * camera.zoom).min(18.0) as u8);
        let border = if selected.contains(&node.id) { Stroke::new(2.5, c.primary) } else { Stroke::new(1.0_f32.min(width), tint) };
        painter.rect(rect, radius, fill, border, if selected.contains(&node.id) { StrokeKind::Outside } else { StrokeKind::Inside });
        if let Some(galley) = galley {
            let left = rect.left() + 12.0 * camera.zoom;
            painter.galley(pos2(left, rect.center().y - galley.size().y / 2.0), galley, c.text);
        }
        if node.note.is_some() && is_readable {
            let front = if is_root { c.on_primary } else { c.muted };
            let font = super::theme::symbols(12.0 * camera.zoom);
            painter.text(pos2(rect.right() - 14.0 * camera.zoom, rect.center().y), Align2::CENTER_CENTER, icon::NOTE, font, front);
        }
        rects.push((node.id, rect));
    }
    rects
}

fn mix_line(c: &Colors) -> Color32 {
    super::theme::mix(c.line, c.muted, 0.6)
}

fn map_bounds(map: &MindMap) -> ([f32; 2], [f32; 2]) {
    let mut min = [f32::MAX; 2];
    let mut max = [f32::MIN; 2];
    for node in &map.nodes {
        min = [min[0].min(node.at[0] - NODE_WIDTH / 2.0 - 14.0), min[1].min(node.at[1] - 24.0)];
        max = [max[0].max(node.at[0] + NODE_WIDTH / 2.0 + 14.0), max[1].max(node.at[1] + 24.0)];
    }
    if map.nodes.is_empty() { ([0.0; 2], [100.0; 2]) } else { (min, max) }
}

/// All of it, as large as it fits. Returns false if there is nothing to see.
pub fn paint_preview(painter: &Painter, rect: Rect, thing: &Thing, pictures: &Pictures, c: &Colors) -> bool {
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    match thing {
        Thing::Drawing(art) => {
            let Some(bounds) = art.bounds() else { return false };
            paint_drawing(&painter, art, &Camera::fit(bounds, rect.shrink(3.0), 1.5), pictures, c);
        }
        Thing::Mindmap(map) if !map.nodes.is_empty() => {
            paint_map(&painter, map, &Camera::fit(map_bounds(map), rect.shrink(2.0), 1.0), &[], None, c);
        }
        _ => return false,
    }
    true
}

/// Height divided by width.
pub fn aspect(thing: &Thing) -> f32 {
    let bounds = match thing {
        Thing::Drawing(art) => art.bounds(),
        Thing::Mindmap(map) => Some(map_bounds(map)),
        _ => None,
    };
    bounds.map_or(0.4, |(min, max)| (max[1] - min[1]).max(1.0) / (max[0] - min[0]).max(1.0))
}

// ----------------------------------------------------------------- editing

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Pick and move.
    Hand,
    Draw(Tool),
    Rubber,
}

const MODES: [(Mode, &str, &str, Key); 9] = [
    (Mode::Hand, icon::POINTER, "Select and move (V)", Key::V),
    (Mode::Draw(Tool::Pen), icon::PEN, "Pen (P)", Key::P),
    (Mode::Draw(Tool::Marker), icon::MARKER, "Marker (M)", Key::M),
    (Mode::Draw(Tool::Line), icon::LINE, "Line (L)", Key::L),
    (Mode::Draw(Tool::Arrow), icon::ARROW, "Arrow (A)", Key::A),
    (Mode::Draw(Tool::Box), icon::BOX, "Rectangle (R)", Key::R),
    (Mode::Draw(Tool::Oval), icon::OVAL, "Ellipse (O)", Key::O),
    (Mode::Draw(Tool::Text), icon::TEXT, "Text (T)", Key::T),
    (Mode::Rubber, icon::RUBBER, "Eraser (E)", Key::E),
];

/// A drawing or mind map that is open on a page of its own.
pub struct Canvas {
    /// Which one of the note it is.
    pub object: u32,
    thing: Thing,
    camera: Option<Camera>,
    mode: Mode,
    color: String,
    width: f32,
    /// What is being drawn right now.
    shape: Option<Shape>,
    picked: Option<usize>,
    /// What the mouse holds, and where it was.
    held: Option<(Held, Pos2)>,
    /// Text that is being typed: a new one on a drawing at this place, or that of a node.
    typing: Option<(Typing, String, bool)>,
    /// What is selected on a mind map.
    map: Picked,
    /// The next click on a node connects it with this one.
    connecting: Option<u32>,
    /// The selected node has to be on the screen.
    is_following: bool,
    /// Words to find a note for a node.
    note_words: String,
    /// The held nodes really move, it is not just a click.
    has_moved: bool,
    /// Where the menu was opened that is about to paste.
    paste_at: Option<[f32; 2]>,
    wants_delete: bool,
    undo: Vec<Thing>,
    redo: Vec<Thing>,
}

#[derive(Clone, PartialEq)]
enum Held {
    Paper,
    Shape,
    /// The node below the mouse, and where it and everything that moves along was.
    Nodes(u32, Vec<(u32, [f32; 2])>),
    /// A frame that selects, and what was selected before.
    Frame(Vec<u32>),
    /// One of the arrows around a node.
    Arrow(u32, usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Typing {
    At([f32; 2]),
    Node(u32),
}

/// What happened on the page.
#[derive(Default)]
pub struct Outcome {
    pub is_changed: bool,
    pub is_done: bool,
    /// All of it has to go.
    pub is_deleted: bool,
}

impl Canvas {
    #[cfg(test)]
    pub fn mindmap(&self) -> Option<&MindMap> {
        if let Thing::Mindmap(map) = &self.thing { Some(map) } else { None }
    }

    pub fn new(object: u32, thing: Thing) -> Self {
        let node = if let Thing::Mindmap(map) = &thing { map.nodes.first().map(|node| node.id) } else { None };
        Self {
            object,
            thing,
            camera: None,
            mode: Mode::Draw(Tool::Pen),
            color: String::new(),
            width: WIDTHS[1].0,
            shape: None,
            picked: None,
            held: None,
            typing: None,
            map: Picked::one(node),
            connecting: None,
            is_following: false,
            note_words: String::new(),
            has_moved: false,
            paste_at: None,
            wants_delete: false,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn thing(&self) -> &Thing {
        &self.thing
    }

    /// Before every change.
    fn remember(&mut self) {
        self.undo.push(self.thing.clone());
        self.redo.clear();
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
    }

    fn time_travel(&mut self, back: bool) -> bool {
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some(thing) = from.pop() else { return false };
        to.push(std::mem::replace(&mut self.thing, thing));
        self.picked = None;
        self.typing = None;
        true
    }

    /// Finishes what was being typed. Returns whether that changed anything.
    pub fn finish(&mut self) -> bool {
        let Some((typing, content, _)) = self.typing.take() else { return false };
        let content = content.trim().to_owned();
        match typing {
            Typing::At(_) if content.is_empty() => return false,
            Typing::At(at) => {
                self.remember();
                let shape = Shape { tool: Tool::Text, color: self.color.clone(), width: self.width, points: vec![at], text: content };
                if let Thing::Drawing(art) = &mut self.thing {
                    art.shapes.push(shape);
                }
            }
            Typing::Node(id) => {
                let Thing::Mindmap(map) = &self.thing else { return false };
                if map.node(id).is_none_or(|node| node.text == content) {
                    return false;
                }
                self.remember();
                if let Thing::Mindmap(map) = &mut self.thing {
                    map.node_mut(id).into_iter().for_each(|node| node.text = content.clone());
                }
            }
        }
        true
    }

    pub fn show(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>) -> Outcome {
        let mut outcome = Outcome::default();
        let is_map = matches!(self.thing, Thing::Mindmap(_));
        self.keys(ui, is_map, &mut outcome);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
            if icon_button(ui, icon::BACK, "Back to the note (Esc)", false).clicked() {
                outcome.is_done = true;
            }
            if is_map { self.map_tools(ui, data, actions, &mut outcome) } else { self.drawing_tools(ui, &mut outcome) }
            ui.separator();
            for (symbol, tip, back) in [(icon::UNDO, "Undo (Ctrl+Z)", true), (icon::REDO, "Redo (Ctrl+Y)", false)] {
                if icon_button(ui, symbol, tip, false).clicked() {
                    outcome.is_changed |= self.time_travel(back);
                }
            }
            if icon_button(ui, icon::FIT, "Show everything (F)", false).clicked() {
                self.camera = None;
            }
        });
        ui.add_space(6.0);

        let rect = ui.available_rect_before_wrap().with_max_y(ui.max_rect().bottom() - 10.0);
        let rect = rect.with_max_x(rect.right() - 6.0);
        let c = colors(ui);
        ui.painter().rect(rect, c.round(10), c.card, Stroke::new(1.0, c.line), StrokeKind::Inside);
        let mut paper = ui.new_child(UiBuilder::new().max_rect(rect));
        paper.set_clip_rect(rect.shrink(1.0).intersect(ui.clip_rect()));
        let camera = *self.camera.get_or_insert_with(|| match &self.thing {
            Thing::Mindmap(map) => Camera::fit(map_bounds(map), rect.shrink(30.0), 1.2),
            Thing::Drawing(art) => art.bounds().map_or(Camera { offset: rect.min.to_vec2(), zoom: 1.0 }, |bounds| Camera::fit(bounds, rect.shrink(30.0), 1.0)),
            _ => Camera { offset: rect.min.to_vec2(), zoom: 1.0 },
        });
        let response = paper.interact(rect, Id::new("canvas"), Sense::click_and_drag());
        self.move_paper(&paper, &response);
        let camera = self.camera.unwrap_or(camera);
        if is_map {
            outcome.is_changed |= self.map(&mut paper, &response, camera, data, actions);
            outcome.is_deleted = std::mem::take(&mut self.wants_delete);
        } else {
            outcome.is_changed |= self.drawing(&mut paper, &response, camera, data);
        }
        if outcome.is_done {
            outcome.is_changed |= self.finish();
        }
        outcome
    }

    fn keys(&mut self, ui: &Ui, is_map: bool, outcome: &mut Outcome) {
        // A menu takes Escape and everything else for itself.
        if egui::Popup::is_any_open(ui.ctx()) {
            return;
        }
        let pressed = |modifiers, key| ui.input_mut(|input| input.consume_key(modifiers, key));
        if pressed(Modifiers::NONE, Key::Escape) {
            // One step at a time.
            if self.typing.is_some() {
                outcome.is_changed |= self.finish();
            } else if self.connecting.take().is_none() {
                outcome.is_done = true;
            }
            return;
        }
        if self.typing.is_some() {
            return;
        }
        if pressed(Modifiers::CTRL | Modifiers::SHIFT, Key::Z) || pressed(Modifiers::CTRL, Key::Y) {
            outcome.is_changed |= self.time_travel(false);
        }
        if pressed(Modifiers::CTRL, Key::Z) {
            outcome.is_changed |= self.time_travel(true);
        }
        if pressed(Modifiers::NONE, Key::F) {
            self.camera = None;
        }
        if pressed(Modifiers::NONE, Key::Delete) || pressed(Modifiers::NONE, Key::Backspace) {
            outcome.is_changed |= self.delete();
        }
        if !is_map {
            for (mode, _, _, key) in MODES {
                if pressed(Modifiers::NONE, key) {
                    self.mode = mode;
                }
            }
            return;
        }
        self.map_keys(ui, outcome);
    }

    fn move_paper(&mut self, ui: &Ui, response: &egui::Response) {
        let Some(camera) = &mut self.camera else { return };
        let (wheel, pinch, pointer, space) = ui.input(|input| (input.smooth_scroll_delta(), input.zoom_delta(), input.pointer.hover_pos(), input.key_down(Key::Space)));
        if response.dragged_by(PointerButton::Middle) || response.dragged_by(PointerButton::Secondary) || (space && response.dragged()) {
            camera.offset += response.drag_delta();
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        if let Some(pointer) = pointer.filter(|_| response.contains_pointer()) {
            let factor = pinch * (wheel.y / 300.0).exp();
            if factor != 1.0 {
                camera.zoom_at(pointer, factor);
            }
        }
    }

    fn delete(&mut self) -> bool {
        let picked = self.picked.take();
        match (&self.thing, picked) {
            (Thing::Mindmap(_), _) => self.delete_picked(),
            (Thing::Drawing(art), Some(index)) if index < art.shapes.len() => {
                self.remember();
                if let Thing::Drawing(art) = &mut self.thing {
                    art.shapes.remove(index);
                }
                true
            }
            _ => false,
        }
    }

    // --------------------------------------------------------- drawings

    fn drawing_tools(&mut self, ui: &mut Ui, outcome: &mut Outcome) {
        let c = colors(ui);
        for (mode, symbol, tip, _) in MODES {
            if icon_button(ui, symbol, tip, self.mode == mode).clicked() {
                self.mode = mode;
                self.picked = None;
            }
        }
        ui.separator();
        for color in std::iter::once("").chain(TAG_COLORS) {
            let (rect, response) = ui.allocate_exact_size(vec2(24.0, 36.0), Sense::click());
            describe(&response, egui::WidgetType::Button, &if color.is_empty() { "Color of text".into() } else { format!("Color {color}") });
            ui.painter().circle_filled(rect.center(), 8.0, ink(color, &c));
            if self.color == color || response.hovered() {
                ui.painter().circle_stroke(rect.center(), 10.5, Stroke::new(2.0, if self.color == color { c.primary } else { c.line }));
            }
            if response.clicked() {
                self.color = color.into();
                outcome.is_changed |= self.restyle();
            }
        }
        ui.separator();
        for (width, tip) in WIDTHS {
            let (rect, response) = ui.allocate_exact_size(vec2(28.0, 36.0), Sense::click());
            describe(&response, egui::WidgetType::Button, tip);
            if self.width == width || response.hovered() {
                ui.painter().rect_filled(rect.shrink2(vec2(0.0, 3.0)), c.round(7), if self.width == width { c.soft } else { c.hover_strong });
            }
            ui.painter().circle_filled(rect.center(), width / 2.0 + 1.0, c.text);
            if response.on_hover_text(tip).clicked() {
                self.width = width;
                outcome.is_changed |= self.restyle();
            }
        }
        let has_shapes = matches!(&self.thing, Thing::Drawing(art) if !art.shapes.is_empty());
        if has_shapes && icon_button(ui, icon::TRASH, "Remove everything drawn", false).clicked() {
            self.remember();
            if let Thing::Drawing(art) = &mut self.thing {
                art.shapes.clear();
            }
            self.picked = None;
            outcome.is_changed = true;
        }
    }

    /// The picked shape takes the chosen color and width.
    fn restyle(&mut self) -> bool {
        let (Some(index), Thing::Drawing(art)) = (self.picked, &self.thing) else { return false };
        if art.shapes.get(index).is_none_or(|shape| shape.color == self.color && shape.width == self.width) {
            return false;
        }
        self.remember();
        if let Thing::Drawing(art) = &mut self.thing {
            art.shapes[index].color = self.color.clone();
            art.shapes[index].width = self.width;
        }
        true
    }

    fn drawing(&mut self, ui: &mut Ui, response: &egui::Response, camera: Camera, data: &Data) -> bool {
        let c = colors(ui);
        let mut is_changed = false;
        let (pressed, released, is_down, pointer, space) = ui.input(|input| {
            let pointer = &input.pointer;
            (pointer.primary_pressed(), pointer.primary_released(), pointer.primary_down(), pointer.interact_pos(), input.key_down(Key::Space))
        });
        // Everything the mouse passed since the last frame, or fast lines would have corners.
        let path: Vec<Pos2> = ui.input(|input| input.events.iter().filter_map(|event| match event {
            Event::PointerMoved(pos) => Some(*pos),
            _ => None,
        }).collect());
        let begins = pressed && !space && response.contains_pointer();
        if let Some(pos) = pointer {
            let at = camera.paper(pos);
            if begins && self.typing.is_some() {
                is_changed |= self.finish();
            } else if begins {
                match self.mode {
                    Mode::Draw(Tool::Text) => self.typing = Some((Typing::At(at), String::new(), true)),
                    Mode::Draw(tool) => {
                        let points = if matches!(tool, Tool::Pen | Tool::Marker) { vec![at] } else { vec![at, at] };
                        self.shape = Some(Shape { tool, color: self.color.clone(), width: self.width, points, text: String::new() });
                    }
                    Mode::Rubber => self.remember(),
                    Mode::Hand => {
                        let Thing::Drawing(art) = &self.thing else { return false };
                        self.picked = art.shapes.iter().rposition(|shape| shape.is_near(at, 6.0 / camera.zoom));
                        if let Some(shape) = self.picked.map(|index| &art.shapes[index]) {
                            (self.color, self.width) = (shape.color.clone(), shape.width);
                            self.held = Some((Held::Shape, pos));
                            self.remember();
                        } else {
                            self.held = Some((Held::Paper, pos));
                        }
                    }
                }
            }
            if is_down {
                if let Some(shape) = &mut self.shape {
                    if matches!(shape.tool, Tool::Pen | Tool::Marker) {
                        let points = path.iter().map(|pos| camera.paper(*pos));
                        for point in points {
                            if shape.points.last() != Some(&point) {
                                shape.points.push(point);
                            }
                        }
                    } else {
                        shape.points[1] = at;
                    }
                }
                if self.mode == Mode::Rubber && !space {
                    if let Thing::Drawing(art) = &mut self.thing {
                        let radius = 8.0 / camera.zoom;
                        let places: Vec<_> = path.iter().chain([&pos]).map(|pos| camera.paper(*pos)).collect();
                        let before = art.shapes.len();
                        art.shapes.retain(|shape| !places.iter().any(|at| shape.is_near(*at, radius)));
                        is_changed |= art.shapes.len() != before;
                    }
                }
                match self.held.clone() {
                    Some((Held::Shape, from)) if from != pos => {
                        let by = (pos - from) / camera.zoom;
                        if let (Some(index), Thing::Drawing(art)) = (self.picked, &mut self.thing) {
                            art.shapes[index].points.iter_mut().for_each(|point| *point = rounded([point[0] + by.x, point[1] + by.y]));
                        }
                        self.held = Some((Held::Shape, pos));
                        is_changed = true;
                    }
                    Some((Held::Paper, from)) => {
                        self.camera.iter_mut().for_each(|camera| camera.offset += pos - from);
                        self.held = Some((Held::Paper, pos));
                    }
                    _ => {}
                }
            }
        }
        if released || !is_down {
            self.held = None;
            if let Some(shape) = self.shape.take() {
                let is_click = shape.points.len() == 2 && shape.points[0] == shape.points[1];
                if !is_click || matches!(shape.tool, Tool::Pen | Tool::Marker) {
                    self.remember();
                    if let Thing::Drawing(art) = &mut self.thing {
                        art.shapes.push(shape);
                    }
                    is_changed = true;
                }
            }
            // The rubber and the hand remember before they know whether they do anything.
            if released && self.undo.last() == Some(&self.thing) {
                self.undo.pop();
            }
        }

        if let Thing::Drawing(art) = &self.thing {
            paint_drawing(ui.painter(), art, &camera, &data.pictures, &c);
            if art.shapes.is_empty() && art.picture.is_none() && self.shape.is_none() && self.typing.is_none() {
                let hint = "Draw here. The wheel zooms, the right mouse button moves the paper.";
                ui.painter().text(response.rect.center(), Align2::CENTER_CENTER, hint, text(14.0), c.muted);
            }
            if let Some((min, max)) = self.picked.and_then(|index| art.shapes.get(index)).and_then(Shape::bounds) {
                let rect = Rect::from_min_max(camera.screen(min), camera.screen(max)).expand(5.0);
                let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom(), rect.left_top()];
                ui.painter().extend(egui::Shape::dashed_line(&corners, Stroke::new(1.0, c.primary), 4.0, 3.0));
            }
        }
        if let Some(shape) = &self.shape {
            paint_shape(ui.painter(), shape, &camera, &c);
        }
        if let (Mode::Rubber, Some(pos)) = (self.mode, pointer.filter(|_| response.contains_pointer())) {
            ui.painter().circle_stroke(pos, 8.0, Stroke::new(1.0, c.muted));
        }
        if let Some((Typing::At(at), content, is_new)) = &mut self.typing {
            let font = font(self.width * 6.0, camera.zoom);
            let place = Rect::from_min_size(camera.screen(*at), vec2(600.0, font.size * 1.5));
            let edit = TextEdit::singleline(content).id(Id::new("canvas text")).font(font).text_color(ink(&self.color, &c)).frame(Frame::NONE).hint_text("Text").desired_width(600.0);
            let edit = ui.put(place, edit);
            if std::mem::take(is_new) {
                edit.request_focus();
            } else if edit.lost_focus() {
                is_changed |= self.finish();
            }
        }
        if response.contains_pointer() && self.held.is_none() {
            ui.ctx().set_cursor_icon(match self.mode {
                Mode::Hand => CursorIcon::Default,
                Mode::Draw(Tool::Text) => CursorIcon::Text,
                _ => CursorIcon::Crosshair,
            });
        }
        is_changed
    }
}
