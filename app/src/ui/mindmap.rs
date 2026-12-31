//! Editing a mind map with the mouse and the keyboard.
//!
//! Nodes have four arrows around them while the mouse is near. A click on one adds a node there, and pulling
//! it onto any other node connects the two.

use egui::epaint::CubicBezierShape;

use super::*;

/// How near the mouse has to be, in pixels of the screen.
const NEAR_LINE: f32 = 7.0;
const HANDLE: f32 = 8.5;
const HANDLE_GAP: f32 = 13.0;
const SNAP: f32 = 6.0;
/// Less than this is a click and not a drag.
const STILL: f32 = 4.0;
const SIDES: [(Vec2, &str); 4] = [(vec2(1.0, 0.0), icon::RIGHT), (vec2(0.0, 1.0), icon::DOWN), (vec2(-1.0, 0.0), icon::LEFT), (vec2(0.0, -1.0), icon::UP)];

/// A line between two nodes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wire {
    /// From the parent of this node to it.
    Branch(u32),
    Arrow(u32, u32),
}

/// What the menu of the right mouse button is about.
#[derive(Clone, Copy, PartialEq)]
pub enum Spot {
    Node(u32),
    Wire(Wire),
    Paper([f32; 2]),
}

/// What is selected and what the mouse is near to.
#[derive(Default)]
pub struct Picked {
    /// The last one is the one the keyboard works on.
    pub nodes: Vec<u32>,
    pub wire: Option<Wire>,
    /// The node with the arrows around it.
    hover: Option<u32>,
    menu: Option<Spot>,
}

impl Picked {
    pub fn one(node: Option<u32>) -> Self {
        Self { nodes: node.into_iter().collect(), ..Default::default() }
    }

    pub fn node(&self) -> Option<u32> {
        self.nodes.last().copied()
    }
}

/// The bend of a line from one node to another. It leaves and arrives in the middle of a side.
pub fn bend(from: Rect, to: Rect, zoom: f32) -> [Pos2; 4] {
    let gap = (to.left() - from.right()).max(from.left() - to.right());
    let way = to.center() - from.center();
    let (a, b, by) = if gap >= 8.0 * zoom {
        let side = if way.x >= 0.0 { 1.0 } else { -1.0 };
        (from.center() + vec2(from.width() / 2.0 * side, 0.0), to.center() - vec2(to.width() / 2.0 * side, 0.0), vec2(side, 0.0))
    } else {
        let side = if way.y >= 0.0 { 1.0 } else { -1.0 };
        (from.center() + vec2(0.0, from.height() / 2.0 * side), to.center() - vec2(0.0, to.height() / 2.0 * side), vec2(0.0, side))
    };
    let reach = (((b - a) * by).length() / 2.0).max(12.0 * zoom);
    [a, a + by * reach, b - by * reach, b]
}

pub fn paint_line(painter: &Painter, points: [Pos2; 4], stroke: Stroke, has_head: bool, zoom: f32) {
    painter.add(CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, stroke));
    if has_head {
        let back = (points[2] - points[3]).normalized() * (10.0 * zoom).max(4.0);
        let side = back.rot90() * 0.45;
        painter.add(egui::Shape::convex_polygon(vec![points[3], points[3] + back + side, points[3] + back - side], stroke.color, Stroke::NONE));
    }
}

/// How far a point is from a bent line.
fn away(pos: Pos2, points: [Pos2; 4]) -> f32 {
    let curve = CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, Stroke::NONE);
    let steps: Vec<Pos2> = (0..=20).map(|step| curve.sample(step as f32 / 20.0)).collect();
    steps.windows(2).map(|part| {
        let way = part[1] - part[0];
        let along = if way.length_sq() == 0.0 { 0.0 } else { ((pos - part[0]).dot(way) / way.length_sq()).clamp(0.0, 1.0) };
        pos.distance(part[0] + way * along)
    }).fold(f32::MAX, f32::min)
}

fn wires(map: &MindMap) -> impl Iterator<Item = (Wire, u32, u32)> + '_ {
    let branches = map.nodes.iter().filter_map(|node| node.parent.map(|parent| (Wire::Branch(node.id), parent, node.id)));
    branches.chain(map.links.iter().map(|(a, b)| (Wire::Arrow(*a, *b), *a, *b)))
}

fn handles(rect: Rect) -> [Pos2; 4] {
    SIDES.map(|(way, _)| rect.center() + way * (rect.size() / 2.0 + Vec2::splat(HANDLE_GAP)))
}

fn is_plain_drag(from: Pos2, to: Pos2) -> bool {
    from.distance(to) >= STILL
}

impl Canvas {
    fn mind(&self) -> &MindMap {
        static NONE: MindMap = MindMap { nodes: Vec::new(), links: Vec::new() };
        if let Thing::Mindmap(map) = &self.thing { map } else { &NONE }
    }

    /// Changes the map in one step of undo.
    fn change<R>(&mut self, change: impl FnOnce(&mut MindMap) -> R) -> Option<R> {
        self.remember();
        if let Thing::Mindmap(map) = &mut self.thing { Some(change(map)) } else { None }
    }

    pub(super) fn select_only(&mut self, nodes: Vec<u32>) {
        self.map.nodes = nodes;
        self.map.wire = None;
    }

    // ------------------------------------------------------------ toolbar

    pub(super) fn map_tools(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>, outcome: &mut Outcome) {
        let c = colors(ui);
        ui.separator();
        if button(ui, Kind::Plain, Some(icon::ADD), "Branch").on_hover_text("A new node below the selected one (Tab)").clicked() {
            outcome.is_changed |= self.add_node(self.map.node());
        }
        if icon_button(ui, icon::BOX, "A node on its own (or double-click the paper)", false).clicked() {
            outcome.is_changed |= self.add_node(None);
        }
        if icon_button(ui, icon::LINK, "Connect the selected node with one that is there: click it next", self.connecting.is_some()).clicked() {
            self.connecting = if self.connecting.is_some() { None } else { self.map.node() };
        }
        if let Some(id) = self.map.node() {
            let is_linked = self.mind().node(id).is_some_and(|node| node.note.is_some());
            let choose = icon_button(ui, icon::NOTE, "The note this node stands for", is_linked);
            menu(&choose, |ui| self.note_menu(ui, data, actions, outcome));
        }
        ui.separator();
        for color in std::iter::once("").chain(TAG_COLORS) {
            let (rect, response) = ui.allocate_exact_size(vec2(24.0, 36.0), Sense::click());
            describe(&response, egui::WidgetType::Button, &if color.is_empty() { "Usual color".into() } else { format!("Color {color}") });
            ui.painter().circle_filled(rect.center(), 8.0, if color.is_empty() { c.primary } else { tag_color(color) });
            if response.hovered() {
                ui.painter().circle_stroke(rect.center(), 10.5, Stroke::new(2.0, c.line));
            }
            if response.clicked() {
                outcome.is_changed |= self.paint_nodes(color);
            }
        }
        ui.separator();
        if icon_button(ui, icon::TIDY, "Put everything in order", false).clicked() {
            outcome.is_changed |= self.tidy();
        }
        if icon_button(ui, icon::TRASH, "Delete only what is selected (Del)", false).clicked() {
            outcome.is_changed |= self.delete();
        }
    }

    fn tidy(&mut self) -> bool {
        self.change(MindMap::tidy);
        self.camera = None;
        true
    }

    /// One node with its whole branch, because that is what colors are for. Several only themselves.
    fn paint_nodes(&mut self, color: &str) -> bool {
        let nodes = match self.map.nodes[..] {
            [] => return false,
            [one] => self.mind().branch(one),
            _ => self.map.nodes.clone(),
        };
        self.change(|map| map.nodes.iter_mut().filter(|node| nodes.contains(&node.id)).for_each(|node| node.color = color.into()));
        true
    }

    fn note_menu(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>, outcome: &mut Outcome) {
        let note = self.map.node().and_then(|id| self.mind().node(id)).and_then(|node| node.note.clone());
        if let Some(id) = &note {
            if menu_item(ui, icon::EDIT, "Open the note") {
                actions.push(Action::Edit(id.clone()));
            }
            if menu_danger(ui, icon::CLOSE, "Remove the link") {
                outcome.is_changed |= self.link_note(None);
            }
            ui.separator();
        }
        ui.add(field(&mut self.note_words, "Find a note…", 100).desired_width(f32::INFINITY));
        let words = self.note_words.to_lowercase();
        for entry in data.names.iter().filter(|entry| entry.title.to_lowercase().contains(&words)).take(12) {
            if menu_choice(ui, None, title_or_untitled(&entry.title), note.as_ref() == Some(&entry.id), true) {
                outcome.is_changed |= self.link_note(Some((entry.id.clone(), entry.title.clone())));
            }
        }
    }

    fn link_note(&mut self, note: Option<(String, String)>) -> bool {
        let Some(id) = self.map.node() else { return false };
        self.change(|map| {
            let Some(node) = map.node_mut(id) else { return };
            if let Some((_, title)) = note.as_ref().filter(|_| node.text.is_empty() || node.text == "New idea") {
                node.text = title.clone();
            }
            node.note = note.map(|(id, _)| id);
        });
        true
    }

    // ------------------------------------------------------------ changes

    pub(super) fn add_node(&mut self, parent: Option<u32>) -> bool {
        self.finish();
        let id = self.change(|map| map.add(parent, "New idea"));
        self.write_into(id)
    }

    /// The text of a new node can be typed right away.
    fn write_into(&mut self, id: Option<u32>) -> bool {
        let Some(id) = id else { return false };
        self.select_only(vec![id]);
        self.is_following = true;
        self.typing = Some((Typing::Node(id), String::new(), true));
        true
    }

    fn rename(&mut self, id: u32) {
        self.typing = self.mind().node(id).map(|node| (Typing::Node(id), node.text.clone(), true));
        self.select_only(vec![id]);
    }

    /// The selected line, or the selected nodes. What hangs below them stays.
    pub(super) fn delete_picked(&mut self) -> bool {
        if let Some(wire) = self.map.wire.take() {
            self.cut(wire);
            return true;
        }
        let nodes = std::mem::take(&mut self.map.nodes);
        if nodes.is_empty() {
            return false;
        }
        self.change(|map| nodes.iter().for_each(|id| map.remove_only(*id)));
        true
    }

    fn cut(&mut self, wire: Wire) {
        self.map.wire = None;
        self.change(|map| match wire {
            Wire::Branch(id) => drop(map.attach(id, None)),
            Wire::Arrow(a, b) => map.links.retain(|link| *link != (a, b)),
        });
    }

    fn join(&mut self, from: u32, to: u32) -> bool {
        if self.change(|map| map.join(from, to)) == Some(true) {
            self.select_only(vec![to]);
            return true;
        }
        self.undo.pop();
        false
    }

    /// What is selected, as text that also programs and AIs understand.
    fn copy(&self, ctx: &Context) {
        if !self.map.nodes.is_empty() {
            ctx.copy_text(Thing::Mindmap(self.mind().part(&self.map.nodes)).to_text());
        }
    }

    /// Nodes from here, another note or another program. Other text becomes a node for each line.
    fn paste(&mut self, content: &str, at: Option<[f32; 2]>) -> bool {
        let other = match Thing::from_text(content) {
            Some(Thing::Mindmap(map)) => map,
            Some(_) => return false,
            None => {
                let mut map = MindMap::default();
                for line in content.lines().map(|line| line.trim().trim_start_matches(['-', '*', '•']).trim()).filter(|line| !line.is_empty()).take(100) {
                    map.add_at(None, &line.chars().take(300).collect::<String>(), [0.0; 2]);
                }
                map
            }
        };
        let Some(first) = other.nodes.first() else { return false };
        let by = at.map_or([30.0, 30.0], |at| [at[0] - first.at[0], at[1] - first.at[1]]);
        let new = self.change(|map| map.insert(&other, by)).unwrap_or_default();
        self.select_only(new);
        true
    }

    // ----------------------------------------------------------- keyboard

    pub(super) fn map_keys(&mut self, ui: &Ui, outcome: &mut Outcome) {
        let pressed = |modifiers, key| ui.input_mut(|input| input.consume_key(modifiers, key));
        let (is_copy, is_cut, pasted, pointer) = ui.input(|input| {
            let pasted = input.events.iter().find_map(|event| if let Event::Paste(text) = event { Some(text.clone()) } else { None });
            (input.events.contains(&Event::Copy), input.events.contains(&Event::Cut), pasted, input.pointer.hover_pos())
        });
        if is_copy || is_cut {
            self.copy(ui.ctx());
        }
        if is_cut {
            outcome.is_changed |= self.delete_picked();
        }
        if let Some(content) = pasted {
            let at = self.paste_at.take().or_else(|| Some(self.camera?.paper(pointer?)));
            outcome.is_changed |= self.paste(&content, at);
        }
        if pressed(Modifiers::CTRL, Key::A) {
            self.select_only(self.mind().nodes.iter().map(|node| node.id).collect());
        }
        if pressed(Modifiers::CTRL, Key::D) {
            outcome.is_changed |= self.duplicate();
        }
        let Some(node) = self.map.node() else { return };
        if pressed(Modifiers::NONE, Key::Tab) {
            outcome.is_changed |= self.add_node(Some(node));
        }
        if pressed(Modifiers::NONE, Key::Enter) {
            let parent = self.mind().node(node).and_then(|node| node.parent);
            outcome.is_changed |= self.add_node(Some(parent.unwrap_or(node)));
        }
        if pressed(Modifiers::NONE, Key::F2) {
            self.rename(node);
        }
        let mut step = Vec2::ZERO;
        for (key, by) in [(Key::ArrowLeft, vec2(-1.0, 0.0)), (Key::ArrowRight, vec2(1.0, 0.0)), (Key::ArrowUp, vec2(0.0, -1.0)), (Key::ArrowDown, vec2(0.0, 1.0))] {
            if pressed(Modifiers::NONE, key) {
                step = by;
            }
        }
        if step != Vec2::ZERO {
            // The next one in this direction, where sideways counts more than ahead.
            let map = self.mind();
            let Some(from) = map.node(node).map(|node| Vec2::from(node.at)) else { return };
            let next = map.nodes.iter().filter(|other| other.id != node).filter_map(|other| {
                let way = Vec2::from(other.at) - from;
                let ahead = way.dot(step);
                let aside = (way - step * ahead).length();
                (ahead > 5.0).then_some((other.id, ahead + aside * 2.5))
            });
            let next = next.min_by(|a, b| a.1.total_cmp(&b.1)).map_or(node, |(id, _)| id);
            self.select_only(vec![next]);
            self.is_following = true;
        }
    }

    fn duplicate(&mut self) -> bool {
        if self.map.nodes.is_empty() {
            return false;
        }
        let part = self.mind().part(&self.map.nodes);
        let new = self.change(|map| map.insert(&part, [30.0, 40.0])).unwrap_or_default();
        self.select_only(new);
        true
    }

    // -------------------------------------------------------------- mouse

    pub(super) fn map(&mut self, ui: &mut Ui, response: &egui::Response, camera: Camera, data: &Data, actions: &mut Vec<Action>) -> bool {
        let c = colors(ui);
        let mut outcome = Outcome::default();
        let has_menu = egui::Popup::is_any_open(ui.ctx());
        let pointer = ui.input(|input| input.pointer.interact_pos());
        let near = pointer.filter(|_| response.contains_pointer() && !has_menu);
        let rects = paint_map(ui.painter(), self.mind(), &camera, &self.map.nodes, self.map.wire, &c);
        let rect_of = |id: u32| rects.iter().find(|(other, _)| *other == id).map(|(_, rect)| *rect);
        self.follow(ui, response.rect, self.map.node().and_then(rect_of));
        for (id, rect) in &rects {
            let label = self.mind().node(*id).map_or("", |node| &node.text);
            ui.interact(*rect, Id::new(("node", id)), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, label));
        }
        if rects.is_empty() {
            ui.painter().text(response.rect.center(), Align2::CENTER_CENTER, "Double-click to add the first idea", text(14.0), c.muted);
        }
        let node_at = |pos: Pos2| rects.iter().rev().find(|(_, rect)| rect.contains(pos)).map(|(id, _)| *id);
        let wire_at = |map: &MindMap, pos: Pos2| {
            let near = wires(map).filter_map(|(wire, a, b)| Some((wire, away(pos, bend(rect_of(a)?, rect_of(b)?, camera.zoom)))));
            near.filter(|(_, away)| *away <= NEAR_LINE).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(wire, _)| wire)
        };

        // The arrows belong to the node below the mouse, and stay while the mouse goes to them.
        if self.held.is_none() {
            let is_free = near.is_some() && self.typing.is_none() && self.connecting.is_none();
            self.map.hover = near.filter(|_| is_free).and_then(|pos| {
                let stays = self.map.hover.filter(|id| rect_of(*id).is_some_and(|rect| rect.expand(HANDLE_GAP + HANDLE + 4.0).contains(pos)));
                node_at(pos).or(stays)
            });
        }
        let handles = self.map.hover.and_then(|id| Some((id, handles(rect_of(id)?))));
        let handle_at = |pos: Pos2| handles.and_then(|(id, places)| Some((id, places.iter().position(|place| place.distance(pos) <= HANDLE + 3.0)?)));

        if let Some(pos) = pointer {
            let (pressed, is_down, space, adds) = ui.input(|input| {
                (input.pointer.primary_pressed(), input.pointer.primary_down(), input.key_down(Key::Space), input.modifiers.command || input.modifiers.shift)
            });
            if response.secondary_clicked() {
                outcome.is_changed |= self.finish();
                let spot = node_at(pos).map(Spot::Node).or_else(|| wire_at(self.mind(), pos).map(Spot::Wire)).unwrap_or(Spot::Paper(camera.paper(pos)));
                match spot {
                    Spot::Node(id) if !self.map.nodes.contains(&id) => self.select_only(vec![id]),
                    Spot::Wire(wire) => (self.map.nodes, self.map.wire) = (Vec::new(), Some(wire)),
                    _ => {}
                }
                self.map.menu = Some(spot);
            }
            if pressed && !space && near.is_some() {
                let below = node_at(pos);
                let is_same = matches!((self.typing.as_ref(), below), (Some((Typing::Node(a), ..)), Some(b)) if *a == b);
                if !is_same {
                    outcome.is_changed |= self.finish();
                }
                if let (Some(from), Some(to)) = (self.connecting.take(), below) {
                    outcome.is_changed |= self.join(from, to);
                } else if let Some((id, side)) = handle_at(pos) {
                    self.held = Some((Held::Arrow(id, side), pos));
                } else if let Some(id) = below {
                    if adds {
                        self.map.wire = None;
                        if self.map.nodes.contains(&id) { self.map.nodes.retain(|other| *other != id) } else { self.map.nodes.push(id) }
                    } else if !is_same {
                        if !self.map.nodes.contains(&id) {
                            self.select_only(vec![id]);
                        }
                        // Several move as they are, one takes its branch along.
                        let moved = if self.map.nodes.len() > 1 { self.map.nodes.clone() } else { self.mind().branch(id) };
                        let places = moved.iter().filter_map(|id| Some((*id, self.mind().node(*id)?.at))).collect();
                        self.held = Some((Held::Nodes(id, places), pos));
                        self.remember();
                    }
                } else if let Some(wire) = wire_at(self.mind(), pos) {
                    (self.map.nodes, self.map.wire) = (Vec::new(), Some(wire));
                } else {
                    let before = if adds { self.map.nodes.clone() } else { Vec::new() };
                    self.held = Some((Held::Frame(before), pos));
                }
            }
            if response.double_clicked() {
                self.held = None;
                match node_at(pos) {
                    Some(id) => self.rename(id),
                    None if wire_at(self.mind(), pos).is_none() && handle_at(pos).is_none() => {
                        let id = self.change(|map| map.add_at(None, "New idea", camera.paper(pos)));
                        outcome.is_changed |= self.write_into(id);
                    }
                    None => {}
                }
            }
            outcome.is_changed |= self.held_moves(ui, pos, is_down, camera, &rects);
            if let Some(from) = self.connecting.and_then(rect_of) {
                paint_line(ui.painter(), bend(from, Rect::from_center_size(pos, Vec2::splat(1.0)), camera.zoom), Stroke::new(2.0, c.primary), true, camera.zoom);
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            }
            if self.held.is_none() && near.is_some() && node_at(pos).is_none() && handle_at(pos).is_none() && wire_at(self.mind(), pos).is_some() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
        }
        if let Some((_, places)) = handles.filter(|_| self.held.is_none()) {
            let over = pointer.and_then(handle_at).map(|(_, side)| side);
            for (side, (place, (_, symbol))) in places.iter().zip(SIDES).enumerate() {
                let (fill, front) = if over == Some(side) { (c.primary, c.on_primary) } else { (c.raised, c.primary) };
                ui.painter().circle(*place, HANDLE, fill, Stroke::new(1.5, c.primary));
                ui.painter().text(*place, Align2::CENTER_CENTER, symbol, super::super::theme::symbols(8.5), front);
            }
            if over.is_some() {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                response.clone().on_hover_text_at_pointer("Click to add a node here, or drag to any other node to connect them");
            }
        }
        context_menu(response, |ui| self.map_menu(ui, data, actions, &mut outcome));
        outcome.is_changed | self.node_text(ui, &rects, &camera)
    }

    /// Brings the selected node back onto the screen after the keyboard moved to it.
    fn follow(&mut self, ui: &Ui, view: Rect, place: Option<Rect>) {
        let Some(place) = place.filter(|_| std::mem::take(&mut self.is_following)) else { return };
        let view = view.shrink(30.0);
        let by = vec2((view.right() - place.right()).min(0.0) + (view.left() - place.left()).max(0.0), (view.bottom() - place.bottom()).min(0.0) + (view.top() - place.top()).max(0.0));
        if by != Vec2::ZERO {
            self.camera.iter_mut().for_each(|camera| camera.offset += by);
            ui.ctx().request_repaint();
        }
    }

    /// What the mouse holds follows it, or is let go.
    fn held_moves(&mut self, ui: &Ui, pos: Pos2, is_down: bool, camera: Camera, rects: &[(u32, Rect)]) -> bool {
        let c = colors(ui);
        let Some((held, from)) = self.held.clone() else { return false };
        if !is_down {
            self.held = None;
        }
        let node_at = |without: &[u32]| rects.iter().rev().find(|(id, rect)| rect.contains(pos) && !without.contains(id)).copied();
        let ring = |rect: Rect| {
            ui.painter().rect_stroke(rect, c.round(9), Stroke::new(3.0, c.primary), StrokeKind::Outside);
        };
        match held {
            Held::Nodes(id, places) if is_down => {
                if !is_plain_drag(from, pos) && !self.has_moved {
                    return false;
                }
                self.has_moved = true;
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                let mut by = (pos - from) / camera.zoom;
                let moved: Vec<u32> = places.iter().map(|(id, _)| *id).collect();
                if let Some((_, start)) = places.iter().find(|(other, _)| *other == id).filter(|_| !ui.input(|input| input.modifiers.alt)) {
                    // In line with another node, if that is close.
                    for axis in [0, 1] {
                        let at = start[axis] + by[axis];
                        let others = self.mind().nodes.iter().filter(|node| !moved.contains(&node.id)).map(|node| node.at);
                        let Some(other) = others.min_by(|a, b| (a[axis] - at).abs().total_cmp(&(b[axis] - at).abs())).filter(|other| (other[axis] - at).abs() * camera.zoom <= SNAP) else { continue };
                        by[axis] = other[axis] - start[axis];
                        let line = camera.screen(other);
                        let ends = if axis == 0 { [pos2(line.x, ui.clip_rect().top()), pos2(line.x, ui.clip_rect().bottom())] } else { [pos2(ui.clip_rect().left(), line.y), pos2(ui.clip_rect().right(), line.y)] };
                        ui.painter().extend(egui::Shape::dashed_line(&ends, Stroke::new(1.0, c.primary), 4.0, 4.0));
                    }
                }
                if let Thing::Mindmap(map) = &mut self.thing {
                    for (id, start) in &places {
                        map.node_mut(*id).into_iter().for_each(|node| node.at = rounded([start[0] + by.x, start[1] + by.y]));
                    }
                }
                if let Some((_, rect)) = node_at(&moved).filter(|_| self.map.nodes.len() <= 1) {
                    ring(rect);
                }
                ui.ctx().request_repaint();
                true
            }
            Held::Nodes(id, places) => {
                let moved: Vec<u32> = places.iter().map(|(id, _)| *id).collect();
                let mut is_changed = false;
                if !std::mem::take(&mut self.has_moved) {
                    self.select_only(vec![id]);
                } else if let (Some((parent, _)), Thing::Mindmap(map), true) = (node_at(&moved), &mut self.thing, self.map.nodes.len() <= 1) {
                    // Dropped onto another node, it becomes a branch of it and gets a place next to it.
                    map.attach(id, Some(parent));
                    let mut probe = map.clone();
                    probe.nodes.retain(|node| node.id != id);
                    let free = probe.add(Some(parent), "");
                    if let (Some(old), Some(new)) = (map.node(id).map(|node| node.at), probe.node(free).map(|node| node.at)) {
                        for id in map.branch(id) {
                            map.node_mut(id).into_iter().for_each(|node| node.at = [node.at[0] + new[0] - old[0], node.at[1] + new[1] - old[1]]);
                        }
                    }
                    is_changed = true;
                }
                if self.undo.last() == Some(&self.thing) {
                    self.undo.pop();
                }
                is_changed
            }
            Held::Frame(before) => {
                let frame = Rect::from_two_pos(from, pos);
                let is_frame = is_plain_drag(from, pos);
                let mut nodes = before;
                if is_frame {
                    nodes.extend(rects.iter().filter(|(_, rect)| rect.intersects(frame)).map(|(id, _)| *id));
                    nodes.sort_unstable();
                    nodes.dedup();
                }
                self.select_only(nodes);
                if is_down && is_frame {
                    ui.painter().rect(frame, 2, c.primary.gamma_multiply(0.12), Stroke::new(1.0, c.primary), StrokeKind::Inside);
                    ui.ctx().request_repaint();
                }
                false
            }
            Held::Arrow(id, side) => {
                let target = node_at(&[id]);
                if is_down {
                    let Some((_, own)) = rects.iter().find(|(other, _)| *other == id) else { return false };
                    if is_plain_drag(from, pos) {
                        let to = target.map_or(Rect::from_center_size(pos, Vec2::splat(1.0)), |(_, rect)| rect);
                        paint_line(ui.painter(), bend(*own, to, camera.zoom), Stroke::new(2.0, c.primary), true, camera.zoom);
                        target.into_iter().for_each(|(_, rect)| ring(rect));
                    }
                    ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                    return false;
                }
                if let Some((to, _)) = target {
                    return self.join(id, to);
                }
                let at = camera.paper(pos);
                let is_click = !is_plain_drag(from, pos);
                if !is_click && rects.iter().any(|(other, rect)| *other == id && rect.contains(pos)) {
                    return false; // pulled back
                }
                let new = self.change(|map| if is_click { map.add_beside(id, side, "New idea") } else { map.add_at(Some(id), "New idea", at) });
                self.write_into(new)
            }
            Held::Paper | Held::Shape => false,
        }
    }

    // --------------------------------------------------------------- menu

    fn map_menu(&mut self, ui: &mut Ui, data: &Data, actions: &mut Vec<Action>, outcome: &mut Outcome) {
        let ctx = ui.ctx().clone();
        match self.map.menu {
            Some(Spot::Node(id)) if self.mind().node(id).is_some() => {
                let is_one = self.map.nodes.len() < 2;
                if is_one {
                    if menu_hint(ui, "Edit text", "F2") {
                        self.rename(id);
                    }
                    if menu_hint(ui, "Add a branch", "Tab") {
                        outcome.is_changed |= self.add_node(Some(id));
                    }
                    if menu_hint(ui, "Connect with…", "then click") {
                        self.connecting = Some(id);
                    }
                    submenu(ui, icon::NOTE, "Note", |ui| self.note_menu(ui, data, actions, outcome));
                }
                submenu(ui, icon::DRAW, "Color", |ui| {
                    for color in std::iter::once("").chain(TAG_COLORS) {
                        let mark = Mark::Dot(if color.is_empty() { colors(ui).primary } else { tag_color(color) });
                        if menu_choice(ui, Some(mark), if color.is_empty() { "Usual" } else { color }, false, true) {
                            outcome.is_changed |= self.paint_nodes(color);
                        }
                    }
                });
                ui.separator();
                if menu_hint(ui, "Copy", "Ctrl+C") {
                    self.copy(&ctx);
                }
                if menu_hint(ui, "Cut", "Ctrl+X") {
                    self.copy(&ctx);
                    outcome.is_changed |= self.delete_picked();
                }
                if menu_hint(ui, "Duplicate", "Ctrl+D") {
                    outcome.is_changed |= self.duplicate();
                }
                if is_one && menu_hint(ui, "Select the whole branch", "") {
                    self.select_only(self.mind().branch(id));
                }
                ui.separator();
                let has_parent = self.mind().node(id).is_some_and(|node| node.parent.is_some());
                if is_one && has_parent && menu_hint(ui, "Detach from its parent", "") {
                    self.cut(Wire::Branch(id));
                    outcome.is_changed = true;
                }
                let has_children = !self.mind().children(id).is_empty();
                if menu_danger(ui, icon::TRASH, "Delete") {
                    outcome.is_changed |= self.delete_picked();
                }
                if is_one && has_children && menu_danger(ui, icon::TRASH, "Delete with its branch") {
                    self.change(|map| map.remove(id));
                    self.select_only(Vec::new());
                    outcome.is_changed = true;
                }
            }
            Some(Spot::Wire(wire)) => {
                if let Wire::Arrow(a, b) = wire {
                    if menu_hint(ui, "Turn it around", "") {
                        self.change(|map| map.links.iter_mut().filter(|link| **link == (a, b)).for_each(|link| *link = (b, a)));
                        self.map.wire = Some(Wire::Arrow(b, a));
                        outcome.is_changed = true;
                    }
                    if !self.mind().branch(b).contains(&a) && menu_hint(ui, "Make it a branch", "") {
                        self.change(|map| {
                            map.links.retain(|link| *link != (a, b));
                            map.attach(b, Some(a))
                        });
                        self.map.wire = Some(Wire::Branch(b));
                        outcome.is_changed = true;
                    }
                }
                let parent = if let Wire::Branch(id) = wire { self.mind().node(id).and_then(|node| node.parent.map(|parent| (parent, id))) } else { None };
                if let Some((parent, id)) = parent {
                    if menu_hint(ui, "Make it an arrow", "") {
                        self.change(|map| {
                            map.attach(id, None);
                            map.links.push((parent, id));
                        });
                        self.map.wire = Some(Wire::Arrow(parent, id));
                        outcome.is_changed = true;
                    }
                }
                if menu_danger(ui, icon::TRASH, "Delete the connection") {
                    self.cut(wire);
                    outcome.is_changed = true;
                }
            }
            spot => {
                let at = if let Some(Spot::Paper(at)) = spot { at } else { [0.0; 2] };
                if menu_hint(ui, "New node here", "") {
                    let id = self.change(|map| map.add_at(None, "New idea", at));
                    outcome.is_changed |= self.write_into(id);
                }
                if menu_hint(ui, "Paste", "Ctrl+V") {
                    self.paste_at = Some(at);
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                }
                if menu_hint(ui, "Select all", "Ctrl+A") {
                    self.select_only(self.mind().nodes.iter().map(|node| node.id).collect());
                }
                ui.separator();
                if menu_hint(ui, "Copy the whole mind map", "") {
                    ctx.copy_text(self.thing.to_text());
                }
                if menu_hint(ui, "Put everything in order", "") {
                    outcome.is_changed |= self.tidy();
                }
                if menu_hint(ui, "Show everything", "F") {
                    self.camera = None;
                }
                ui.separator();
                if menu_danger(ui, icon::TRASH, "Delete this mind map") {
                    outcome.is_deleted = true;
                    self.wants_delete = true;
                }
            }
        }
    }

    /// The field on top of a node while its text is typed.
    fn node_text(&mut self, ui: &mut Ui, rects: &[(u32, Rect)], camera: &Camera) -> bool {
        let Some((Typing::Node(id), content, is_new)) = &mut self.typing else { return false };
        let Some((_, rect)) = rects.iter().find(|(other, _)| other == id) else {
            ui.ctx().request_repaint(); // it was added in this frame
            return false;
        };
        let c = colors(ui);
        let place = Rect::from_center_size(rect.center(), rect.size().max(vec2(150.0, 30.0) * camera.zoom.max(0.8)));
        ui.painter().rect(place, c.round(9), c.raised, Stroke::new(2.0, c.primary), StrokeKind::Outside);
        let mut inside = ui.new_child(UiBuilder::new().max_rect(place.shrink2(vec2(8.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
        let edit = TextEdit::singleline(content).id(Id::new("node text")).font(font(NODE_TEXT, camera.zoom.max(0.8))).frame(Frame::NONE).hint_text("New idea").char_limit(300);
        // Tab goes on with a branch and not to the next button.
        let edit = inside.add(edit.desired_width(f32::INFINITY).lock_focus(true));
        if std::mem::take(is_new) {
            edit.request_focus();
            return false;
        }
        let id = *id;
        if ui.input(|input| input.key_pressed(Key::Tab)) {
            content.retain(|c| c != '\t');
            self.finish();
            return self.add_node(Some(id));
        }
        edit.lost_focus() && self.finish()
    }
}
