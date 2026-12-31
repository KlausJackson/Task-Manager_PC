//! What is inside of a drawing or a mind map. Both are kept as the shapes and nodes they are made
//! of, never as a picture, so they stay sharp at any size and can always be edited again.

use serde::{Deserialize, Serialize};

pub type Point = [f32; 2];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    #[default]
    Pen,
    Marker,
    Line,
    Arrow,
    Box,
    Oval,
    Text,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shape {
    pub tool: Tool,
    /// "#rrggbb", or empty for the color of the text, which works in light and in dark.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
    pub width: f32,
    /// Every point of a pen, or only the two ends of anything else.
    pub points: Vec<Point>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
}

/// An attached file behind the shapes, like a screenshot. Its corner is at 0, 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Picture {
    pub file: String,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Drawing {
    pub shapes: Vec<Shape>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<Picture>,
}

/// Tenths are finer than anybody can draw, and take a third of the space.
pub fn rounded(point: Point) -> Point {
    point.map(|v| (v * 10.0).round() / 10.0)
}

impl Shape {
    /// The two corners around all of it.
    pub fn bounds(&self) -> Option<(Point, Point)> {
        let mut all = around(self.points.iter().copied())?;
        if self.tool == Tool::Text {
            // Roughly: the real size depends on the font.
            let size = self.width * 6.0;
            all.1 = [all.0[0] + size * 0.55 * self.text.chars().count() as f32, all.0[1] + size * 1.3];
        }
        let half = self.width / 2.0;
        Some(([all.0[0] - half, all.0[1] - half], [all.1[0] + half, all.1[1] + half]))
    }

    /// Whether a rubber of this radius touches it.
    pub fn is_near(&self, at: Point, radius: f32) -> bool {
        let reach = radius + self.width / 2.0;
        let Some((min, max)) = self.bounds() else { return false };
        if at[0] < min[0] - reach || at[0] > max[0] + reach || at[1] < min[1] - reach || at[1] > max[1] + reach {
            return false;
        }
        match self.tool {
            Tool::Text => true,
            Tool::Box | Tool::Oval => {
                let ([ax, ay], [bx, by]) = (self.points[0], self.points[self.points.len() - 1]);
                let corners = [[ax, ay], [bx, ay], [bx, by], [ax, by], [ax, ay]];
                corners.windows(2).any(|line| distance(at, line[0], line[1]) <= reach)
            }
            _ if self.points.len() == 1 => distance(at, self.points[0], self.points[0]) <= reach,
            _ => self.points.windows(2).any(|line| distance(at, line[0], line[1]) <= reach),
        }
    }
}

fn around(points: impl Iterator<Item = Point>) -> Option<(Point, Point)> {
    points.fold(None, |all, [x, y]| {
        let ([ax, ay], [bx, by]) = all.unwrap_or(([x, y], [x, y]));
        Some(([ax.min(x), ay.min(y)], [bx.max(x), by.max(y)]))
    })
}

/// From a point to the part of a line between `a` and `b`.
fn distance(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx * dx + dy * dy;
    let t = if length == 0.0 { 0.0 } else { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length).clamp(0.0, 1.0) };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

impl Drawing {
    pub fn bounds(&self) -> Option<(Point, Point)> {
        let picture = self.picture.iter().map(|p| ([0.0, 0.0], [p.width, p.height]));
        around(self.shapes.iter().filter_map(Shape::bounds).chain(picture).flat_map(|(min, max)| [min, max]))
    }

    pub fn text(&self) -> String {
        self.shapes.iter().map(|shape| shape.text.as_str()).filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n")
    }
}

// --------------------------------------------------------------- mind maps

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Node {
    pub id: u32,
    /// Nothing for a node that stands on its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<u32>,
    pub text: String,
    /// The middle of it.
    pub at: Point,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
    /// The id of a note this node stands for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Blocks that have parents and children, and extra lines between any two of them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MindMap {
    pub nodes: Vec<Node>,
    pub links: Vec<(u32, u32)>,
}

const COLUMN: f32 = 210.0;
const ROW: f32 = 54.0;

impl MindMap {
    pub fn new() -> Self {
        Self { nodes: vec![Node { id: 1, text: "Main idea".into(), ..Default::default() }], links: Vec::new() }
    }

    pub fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.iter().find(|node| node.id == id)
    }

    pub fn node_mut(&mut self, id: u32) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|node| node.id == id)
    }

    pub fn children(&self, id: u32) -> Vec<u32> {
        self.nodes.iter().filter(|node| node.parent == Some(id)).map(|node| node.id).collect()
    }

    /// The node itself and everything below it.
    pub fn branch(&self, id: u32) -> Vec<u32> {
        let mut all = vec![id];
        let mut next = 0;
        while next < all.len() {
            for child in self.children(all[next]) {
                if !all.contains(&child) {
                    all.push(child);
                }
            }
            next += 1;
        }
        all
    }

    /// Adds a node at a free place next to its parent. Returns its id.
    pub fn add(&mut self, parent: Option<u32>, text: &str) -> u32 {
        let id = self.next_id();
        let at = match parent.and_then(|parent| self.node(parent)) {
            Some(above) => {
                // Away from the middle, on the side where the parent already is.
                let siblings = self.children(above.id);
                let is_left = match above.parent.and_then(|id| self.node(id)) {
                    Some(root) => above.at[0] < root.at[0],
                    None => siblings.iter().filter_map(|id| self.node(*id)).filter(|node| node.at[0] > above.at[0]).count() > siblings.len() / 2,
                };
                let x = above.at[0] + if is_left { -COLUMN } else { COLUMN };
                let lowest = siblings.iter().filter_map(|id| self.node(*id)).filter(|node| (node.at[0] < above.at[0]) == is_left).map(|node| node.at[1]);
                [x, lowest.reduce(f32::max).map_or(above.at[1], |y| y + ROW)]
            }
            None => [0.0, self.nodes.iter().map(|node| node.at[1]).reduce(f32::max).map_or(0.0, |y| y + 2.0 * ROW)],
        };
        let at = self.free_place(at);
        self.nodes.push(Node { id, parent, text: text.into(), at, ..Default::default() });
        id
    }

    /// Adds a node near a place, below `parent` if there is one. Returns its id.
    pub fn add_at(&mut self, parent: Option<u32>, text: &str, at: Point) -> u32 {
        let id = self.next_id();
        let at = rounded(self.free_place(at));
        self.nodes.push(Node { id, parent, text: text.into(), at, ..Default::default() });
        id
    }

    /// The one next to another node: 0 is right, 1 below, 2 left and 3 above.
    pub fn add_beside(&mut self, id: u32, side: usize, text: &str) -> u32 {
        let at = self.node(id).map_or([0.0; 2], |node| node.at);
        let by = [[COLUMN, 0.0], [0.0, ROW * 1.7], [-COLUMN, 0.0], [0.0, -ROW * 1.7]][side % 4];
        self.add_at(Some(id), text, [at[0] + by[0], at[1] + by[1]])
    }

    fn next_id(&self) -> u32 {
        self.nodes.iter().map(|node| node.id).max().unwrap_or(0) + 1
    }

    fn free_place(&self, mut at: Point) -> Point {
        while self.nodes.iter().any(|node| (node.at[0] - at[0]).abs() < COLUMN * 0.6 && (node.at[1] - at[1]).abs() < ROW * 0.8) {
            at[1] += ROW;
        }
        at
    }

    pub fn remove(&mut self, id: u32) {
        let gone = self.branch(id);
        self.nodes.retain(|node| !gone.contains(&node.id));
        self.links.retain(|(a, b)| !gone.contains(a) && !gone.contains(b));
    }

    /// Hangs a node below another one. Not below itself, that would be a circle.
    pub fn attach(&mut self, id: u32, parent: Option<u32>) -> bool {
        if parent.is_some_and(|parent| self.branch(id).contains(&parent)) {
            return false;
        }
        match self.node_mut(id) {
            Some(node) if node.parent != parent => node.parent = parent,
            _ => return false,
        }
        true
    }

    /// Removes a node, but not what hangs below it. That stays where it is, on its own.
    pub fn remove_only(&mut self, id: u32) {
        self.nodes.retain(|node| node.id != id);
        self.nodes.iter_mut().filter(|node| node.parent == Some(id)).for_each(|node| node.parent = None);
        self.links.retain(|(a, b)| *a != id && *b != id);
    }

    /// Connects two nodes that are there already: one that hangs nowhere yet becomes a branch, any other gets an arrow.
    /// Returns false if they are connected or the same.
    pub fn join(&mut self, from: u32, to: u32) -> bool {
        let parent = |id: u32| self.node(id).and_then(|node| node.parent);
        if from == to || self.node(from).is_none() || self.node(to).is_none() || parent(to) == Some(from) || parent(from) == Some(to) {
            return false;
        }
        if self.links.contains(&(from, to)) || self.links.contains(&(to, from)) {
            return false;
        }
        if parent(to).is_some() || !self.attach(to, Some(from)) {
            self.links.push((from, to));
        }
        true
    }

    /// Only these nodes and the lines between them.
    pub fn part(&self, ids: &[u32]) -> Self {
        let mut nodes: Vec<Node> = self.nodes.iter().filter(|node| ids.contains(&node.id)).cloned().collect();
        nodes.iter_mut().for_each(|node| node.parent = node.parent.filter(|parent| ids.contains(parent)));
        Self { nodes, links: self.links.iter().filter(|(a, b)| ids.contains(a) && ids.contains(b)).copied().collect() }
    }

    /// Adds the nodes of another map, moved by `by`. Returns their new ids.
    pub fn insert(&mut self, other: &Self, by: Point) -> Vec<u32> {
        let first = self.next_id();
        let new = |id: u32| other.nodes.iter().position(|node| node.id == id).map(|index| first + index as u32);
        self.nodes.extend(other.nodes.iter().map(|node| Node {
            id: new(node.id).unwrap_or(first),
            parent: node.parent.and_then(new),
            at: rounded([node.at[0] + by[0], node.at[1] + by[1]]),
            ..node.clone()
        }));
        self.links.extend(other.links.iter().filter_map(|(a, b)| new(*a).zip(new(*b))));
        (first..first + other.nodes.len() as u32).collect()
    }

    /// A map that somebody else wrote, like an AI, may contradict itself or not say where its nodes are.
    pub fn repair(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.nodes.retain(|node| seen.insert(node.id));
        for index in 0..self.nodes.len() {
            let id = self.nodes[index].id;
            // Up to the top. Whoever meets itself or nobody has a wrong parent.
            let (mut above, mut steps) = (self.nodes[index].parent, 0);
            while let Some(parent) = above.and_then(|above| self.node(above)) {
                steps += 1;
                if parent.id == id || steps > self.nodes.len() {
                    break;
                }
                above = parent.parent;
            }
            if above.is_some() {
                self.nodes[index].parent = None;
            }
        }
        self.links.retain(|(a, b)| a != b && seen.contains(a) && seen.contains(b));
        if self.nodes.len() > 1 && self.nodes.iter().all(|node| node.at == self.nodes[0].at) {
            self.tidy();
        }
    }

    /// Puts every tree in order: the first half of the branches on the right, the others on the left.
    pub fn tidy(&mut self) {
        let roots: Vec<u32> = self.nodes.iter().filter(|node| node.parent.is_none_or(|id| self.node(id).is_none())).map(|node| node.id).collect();
        let mut top = 0.0;
        for root in roots {
            let children = self.children(root);
            let (right, left) = children.split_at(children.len().div_ceil(2));
            let height = |map: &Self, side: &[u32]| side.iter().map(|id| map.rows(*id)).sum::<f32>() * ROW;
            let tallest = height(self, right).max(height(self, left)).max(ROW);
            let middle = top + tallest / 2.0;
            if let Some(node) = self.node_mut(root) {
                node.at = [0.0, middle];
            }
            for (side, direction) in [(right.to_vec(), 1.0), (left.to_vec(), -1.0)] {
                let mut y = middle - height(self, &side) / 2.0;
                for id in side {
                    y = self.place(id, direction * COLUMN, y, direction);
                }
            }
            top += tallest + ROW;
        }
    }

    fn rows(&self, id: u32) -> f32 {
        self.children(id).into_iter().map(|child| self.rows(child)).sum::<f32>().max(1.0)
    }

    fn place(&mut self, id: u32, x: f32, top: f32, direction: f32) -> f32 {
        let height = self.rows(id) * ROW;
        if let Some(node) = self.node_mut(id) {
            node.at = [x, top + height / 2.0];
        }
        let mut y = top;
        for child in self.children(id) {
            y = self.place(child, x + direction * COLUMN, y, direction);
        }
        top + height
    }

    pub fn text(&self) -> String {
        self.nodes.iter().map(|node| node.text.as_str()).collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> MindMap {
        let mut map = MindMap::new();
        let a = map.add(Some(1), "A");
        map.add(Some(a), "B");
        map.add_at(None, "Free", [0.0, 400.0]);
        map
    }

    #[test]
    fn nodes_are_joined() {
        let mut map = map();
        assert!(map.join(3, 4), "a free node becomes a branch");
        assert_eq!(map.node(4).unwrap().parent, Some(3));
        assert!(!map.join(4, 3) && !map.join(3, 3), "they are connected already");
        assert!(map.join(4, 1), "a circle of branches is not possible, so this is an arrow");
        assert_eq!((map.links.as_slice(), map.node(1).unwrap().parent), ([(4, 1)].as_slice(), None));
        assert!(!map.join(1, 4));
        map.remove_only(2);
        assert_eq!(map.node(3).unwrap().parent, None, "it stays, on its own");
        map.remove(3);
        assert_eq!((map.nodes.len(), map.links.len()), (1, 0));
    }

    #[test]
    fn parts_are_copied() {
        let mut map = map();
        map.join(3, 1);
        map.join(4, 3);
        let part = map.part(&[2, 3]);
        assert_eq!((part.nodes[0].parent, part.nodes[1].parent, part.links.len()), (None, Some(2), 0));
        let new = map.insert(&part, [10.0, 0.0]);
        assert_eq!((new.as_slice(), map.node(6).unwrap().parent), ([5, 6].as_slice(), Some(5)));
    }

    #[test]
    fn broken_maps_are_repaired() {
        let json = r#"{"nodes": [{"id": 1, "text": "a", "parent": 2}, {"id": 2, "text": "b", "parent": 1}, {"id": 2, "text": "again"}, {"id": 3, "text": "c", "parent": 9}, {"id": 4, "parent": 4}], "links": [[1, 7], [3, 1]]}"#;
        let mut map: MindMap = serde_json::from_str(json).unwrap();
        map.repair();
        assert_eq!((map.nodes.len(), map.links.as_slice()), (4, [(3, 1)].as_slice()));
        assert!(map.nodes.iter().any(|node| node.parent.is_some()), "only one of the two has to let go");
        assert!(map.nodes[1].at != map.nodes[2].at);
        map.nodes.iter().for_each(|node| assert!(node.parent.is_none_or(|id| map.node(id).is_some_and(|above| above.parent.is_none()))));
    }
}
