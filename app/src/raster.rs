//! Draws egui's output with the CPU, straight into the window's own bitmap.
//!
//! The screen is divided into tiles. Every frame gets a hash per tile of everything that touches
//! it, and only tiles whose hash changed are drawn again. A blinking caret costs one tile, an
//! unchanged frame costs nothing, and no graphics driver has to be loaded.

use std::collections::HashMap;

use egui::epaint::{ImageDelta, Mesh, Primitive, Vertex};
use egui::{ClippedPrimitive, Color32, ImageData, TextureId, TexturesDelta};

const TILE: i32 = 64;

/// Pixels, with the right and bottom edge excluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Area {
    fn and(self, other: Self) -> Self {
        Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    fn is_empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }
}

struct Texture {
    width: usize,
    height: usize,
    /// Glyphs are white, so their opacity is all there is to keep.
    alpha: Vec<u8>,
    /// Only for pictures, which have no `alpha`.
    colors: Vec<u32>,
}

/// What is behind everything.
#[derive(Clone, Copy)]
pub struct Backdrop<'a> {
    pub color: Color32,
    /// As large as the window, instead of the color.
    pub picture: Option<&'a [u32]>,
    /// Another number for every other picture.
    pub id: u64,
}

impl From<Color32> for Backdrop<'_> {
    fn from(color: Color32) -> Self {
        Self { color, picture: None, id: 0 }
    }
}

#[derive(Default)]
pub struct Raster {
    textures: HashMap<TextureId, Texture>,
    tiles: Vec<u64>,
    size: (i32, i32),
}

impl Raster {
    /// The next frame is drawn completely, for example because the bitmap is new.
    pub fn invalidate(&mut self) {
        self.tiles.clear();
    }

    /// Updates `pixels` (0xAARRGGBB, premultiplied) and returns the parts that changed.
    pub fn draw(
        &mut self,
        pixels: &mut [u32],
        (width, height): (u32, u32),
        frame: &[ClippedPrimitive],
        textures: &TexturesDelta,
        scale: f32,
        backdrop: Backdrop,
    ) -> Vec<Area> {
        for (id, delta) in &textures.set {
            self.set_texture(*id, delta);
        }

        let (width, height) = (width as i32, height as i32);
        let screen = Area { x0: 0, y0: 0, x1: width, y1: height };
        let columns = (width + TILE - 1) / TILE;
        let rows = (height + TILE - 1) / TILE;
        if self.size != (width, height) {
            self.size = (width, height);
            self.tiles.clear();
        }

        let mut tiles = vec![mix(backdrop.id, u64::from(pack(backdrop.color)) | 1 << 40); (columns * rows) as usize];
        for (mesh, clip) in meshes(frame, scale, screen) {
            // Letters are found by their place in the texture, but every picture is one of its own.
            let texture = if let TextureId::Managed(id) = mesh.texture_id { id } else { 0 };
            let seed = [clip.x0, clip.y0, clip.x1, clip.y1].iter().fold(texture, |hash, v| mix(hash, *v as u64));
            for corners in mesh.indices.chunks_exact(3) {
                let corners = [0, 1, 2].map(|i| &mesh.vertices[corners[i] as usize]);
                let bounds = bounds(corners, scale).and(clip);
                if bounds.is_empty() {
                    continue;
                }
                let hash = corners.iter().fold(seed, |hash, v| {
                    let position = u64::from(v.pos.x.to_bits()) << 32 | u64::from(v.pos.y.to_bits());
                    let uv = u64::from(v.uv.x.to_bits()) << 32 | u64::from(v.uv.y.to_bits());
                    mix(mix(mix(hash, position), uv), u64::from(pack(v.color)))
                });
                for row in bounds.y0 / TILE..=(bounds.y1 - 1) / TILE {
                    for column in bounds.x0 / TILE..=(bounds.x1 - 1) / TILE {
                        let tile = &mut tiles[(row * columns + column) as usize];
                        *tile = mix(*tile, hash);
                    }
                }
            }
        }

        let is_dirty = |index: usize| self.tiles.get(index) != Some(&tiles[index]);
        let damage = merge(columns, rows, is_dirty, screen);
        for area in &damage {
            let mut canvas = Canvas { pixels: &mut *pixels, width, area: *area };
            canvas.start(backdrop);
            for (mesh, clip) in meshes(frame, scale, screen) {
                canvas.area = clip.and(*area);
                if !canvas.area.is_empty() {
                    canvas.mesh(mesh, self.textures.get(&mesh.texture_id), scale);
                }
            }
        }
        self.tiles = tiles;

        for id in &textures.free {
            self.textures.remove(id);
        }
        damage
    }

    fn set_texture(&mut self, id: TextureId, delta: &ImageDelta) {
        let ImageData::Color(image) = &delta.image;
        let [width, height] = image.size;
        if id != TextureId::default() {
            // Pictures are only ever set as a whole, under a number that is not used again.
            let colors = image.pixels.iter().map(|pixel| pack(*pixel)).collect();
            self.textures.insert(id, Texture { width, height, alpha: Vec::new(), colors });
            return;
        }
        let alpha = image.pixels.iter().map(|pixel| pixel.a());
        match (delta.pos, self.textures.get_mut(&id)) {
            (Some([left, top]), Some(texture)) => {
                let alpha: Vec<u8> = alpha.collect();
                for (row, line) in alpha.chunks_exact(width.max(1)).enumerate() {
                    let start = (top + row) * texture.width + left;
                    texture.alpha[start..start + width].copy_from_slice(line);
                }
            }
            _ => {
                self.textures.insert(id, Texture { width, height, alpha: alpha.collect(), colors: Vec::new() });
                self.invalidate(); // glyphs may have moved to other places
            }
        }
    }
}

fn meshes(frame: &[ClippedPrimitive], scale: f32, screen: Area) -> impl Iterator<Item = (&Mesh, Area)> {
    frame.iter().filter_map(move |item| {
        let Primitive::Mesh(mesh) = &item.primitive else { return None };
        let pixel = |v: f32| (v * scale).round() as i32;
        let clip = item.clip_rect;
        let clip = Area { x0: pixel(clip.min.x), y0: pixel(clip.min.y), x1: pixel(clip.max.x), y1: pixel(clip.max.y) };
        let clip = clip.and(screen);
        (!clip.is_empty()).then_some((mesh, clip))
    })
}

fn mix(hash: u64, value: u64) -> u64 {
    let mixed = (hash.rotate_left(5) ^ value).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    mixed ^ mixed >> 29
}

fn bounds(corners: [&Vertex; 3], scale: f32) -> Area {
    let [a, b, c] = corners.map(|v| v.pos * scale);
    Area {
        x0: a.x.min(b.x).min(c.x).floor() as i32,
        y0: a.y.min(b.y).min(c.y).floor() as i32,
        x1: a.x.max(b.x).max(c.x).ceil() as i32,
        y1: a.y.max(b.y).max(c.y).ceil() as i32,
    }
}

/// Joins dirty tiles into a few rectangles: runs within a row, then equal runs below each other.
fn merge(columns: i32, rows: i32, is_dirty: impl Fn(usize) -> bool, screen: Area) -> Vec<Area> {
    let mut areas: Vec<Area> = Vec::new();
    for row in 0..rows {
        let mut column = 0;
        while column < columns {
            if !is_dirty((row * columns + column) as usize) {
                column += 1;
                continue;
            }
            let start = column;
            while column < columns && is_dirty((row * columns + column) as usize) {
                column += 1;
            }
            let (x0, x1, y0) = (start * TILE, column * TILE, row * TILE);
            match areas.iter_mut().find(|a| a.x0 == x0 && a.x1 == x1 && a.y1 == y0) {
                Some(above) => above.y1 += TILE,
                None => areas.push(Area { x0, y0, x1, y1: y0 + TILE }),
            }
        }
    }
    areas.into_iter().map(|area| area.and(screen)).collect()
}

// ------------------------------------------------------------------ pixels

pub fn pack(color: Color32) -> u32 {
    let [r, g, b, a] = color.to_array();
    u32::from_be_bytes([a, r, g, b])
}

/// Multiplies all four channels by `factor / 255`, two at a time.
pub fn dim(color: u32, factor: u32) -> u32 {
    let half = |pair: u32| {
        let product = pair * factor + 0x0080_0080;
        (product + (product >> 8 & 0x00ff_00ff)) >> 8 & 0x00ff_00ff
    };
    half(color & 0x00ff_00ff) | half(color >> 8 & 0x00ff_00ff) << 8
}

/// `source` is premultiplied, like all colors in egui.
pub fn blend(target: &mut u32, source: u32) {
    match source >> 24 {
        255 => *target = source,
        0 if source == 0 => {}
        alpha => *target = source.wrapping_add(dim(*target, 255 - alpha)),
    }
}

/// The first pixel whose center is not before `v`.
fn edge(v: f32) -> i32 {
    (v - 0.5).ceil() as i32
}

struct Canvas<'a> {
    pixels: &'a mut [u32],
    width: i32,
    /// Nothing outside is touched.
    area: Area,
}

impl Canvas<'_> {
    fn row(&mut self, y: i32, x0: i32, x1: i32) -> &mut [u32] {
        let start = y * self.width;
        &mut self.pixels[(start + x0) as usize..(start + x1) as usize]
    }

    /// Replaces what was there, because the backdrop may be see-through.
    fn start(&mut self, backdrop: Backdrop) {
        let area = self.area;
        for y in area.y0..area.y1 {
            let start = (y * self.width + area.x0) as usize;
            let row = self.row(y, area.x0, area.x1);
            match backdrop.picture {
                Some(picture) => row.copy_from_slice(&picture[start..start + row.len()]),
                None => row.fill(pack(backdrop.color)),
            }
        }
    }

    fn fill(&mut self, area: Area, color: u32) {
        let area = area.and(self.area);
        if area.is_empty() || color == 0 {
            return;
        }
        for y in area.y0..area.y1 {
            let row = self.row(y, area.x0, area.x1);
            if color >> 24 == 255 {
                row.fill(color);
            } else {
                row.iter_mut().for_each(|pixel| blend(pixel, color));
            }
        }
    }

    fn mesh(&mut self, mesh: &Mesh, texture: Option<&Texture>, scale: f32) {
        let mut rest = mesh.indices.as_slice();
        while rest.len() >= 3 {
            if let Some(([min, max], slant)) = quad(mesh, rest) {
                self.quad(min, max, slant * scale, texture, scale);
                rest = &rest[6..];
            } else {
                self.triangle([0, 1, 2].map(|i| &mesh.vertices[rest[i] as usize]), scale);
                rest = &rest[3..];
            }
        }
    }

    /// A glyph or a plain rectangle. In a slanted one the lower edge is `slant` farther to the right.
    fn quad(&mut self, min: &Vertex, max: &Vertex, slant: f32, texture: Option<&Texture>, scale: f32) {
        let (from, to) = (min.pos * scale, max.pos * scale - egui::vec2(slant, 0.0));
        let full = Area { x0: edge(from.x), y0: edge(from.y), x1: edge(to.x), y1: edge(to.y) };
        let color = pack(min.color);
        if min.uv == max.uv {
            return self.fill(full, color);
        }
        let left = Area { x0: edge(from.x + slant.min(0.0)), x1: edge(to.x + slant.max(0.0)), ..full };
        let area = left.and(self.area);
        let Some(texture) = texture.filter(|_| !area.is_empty()) else { return };

        if !texture.colors.is_empty() {
            return self.picture(texture, from, to, area);
        }

        let step_u = (max.uv.x - min.uv.x) * texture.width as f32 / (to.x - from.x);
        let step_v = (max.uv.y - min.uv.y) * texture.height as f32 / (to.y - from.y);
        let start_u = min.uv.x * texture.width as f32 + (area.x0 as f32 + 0.5 - from.x) * step_u;
        for y in area.y0..area.y1 {
            let v = min.uv.y * texture.height as f32 + (y as f32 + 0.5 - from.y) * step_v;
            let line = (v as usize).min(texture.height - 1) * texture.width;
            let line = &texture.alpha[line..line + texture.width];
            let shift = if slant == 0.0 { 0.0 } else { slant * (y as f32 + 0.5 - from.y) / (to.y - from.y) };
            let start_u = start_u - shift * step_u;
            let (x0, x1) = (area.x0.max(edge(from.x + shift)), area.x1.min(edge(to.x + shift)));
            if x0 >= x1 {
                continue;
            }
            let start_u = start_u + (x0 - area.x0) as f32 * step_u;
            for (i, pixel) in self.row(y, x0, x1).iter_mut().enumerate() {
                match line[((start_u + i as f32 * step_u) as usize).min(line.len() - 1)] {
                    0 => {}
                    255 => blend(pixel, color),
                    alpha => blend(pixel, dim(color, u32::from(alpha))),
                }
            }
        }
    }

    /// All of a picture. Made smaller, a pixel is the average of all it covers, or thin lines would vanish.
    fn picture(&mut self, texture: &Texture, from: egui::Pos2, to: egui::Pos2, area: Area) {
        let part = |start: f32, size: f32, count: usize, pixel: i32| {
            let step = count as f32 / size;
            let first = ((pixel as f32 - start) * step).max(0.0) as usize;
            let first = first.min(count - 1);
            // More than this for one pixel is not visible, but slow.
            let end = (((pixel + 1) as f32 - start) * step).ceil() as usize;
            (first, end.clamp(first + 1, count.max(first + 1)), ((end.saturating_sub(first)) / 6).max(1))
        };
        let columns: Vec<_> = (area.x0..area.x1).map(|x| part(from.x, to.x - from.x, texture.width, x)).collect();
        for y in area.y0..area.y1 {
            let (top, bottom, step_y) = part(from.y, to.y - from.y, texture.height, y);
            for (pixel, (left, right, step_x)) in self.row(y, area.x0, area.x1).iter_mut().zip(&columns) {
                let (mut sum, mut count) = ([0_u32; 4], 0);
                for line in (top..bottom).step_by(step_y) {
                    for color in texture.colors[line * texture.width + left..line * texture.width + right].iter().step_by(*step_x) {
                        color.to_be_bytes().iter().zip(&mut sum).for_each(|(channel, sum)| *sum += u32::from(*channel));
                        count += 1;
                    }
                }
                blend(pixel, u32::from_be_bytes(sum.map(|sum| (sum / count) as u8)));
            }
        }
    }

    /// Everything with round corners or soft edges. Colors are interpolated between the corners.
    fn triangle(&mut self, corners: [&Vertex; 3], scale: f32) {
        let mut corners = corners.map(|v| (v.pos * scale, v.color));
        corners.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
        let [(a, _), (b, _), (c, _)] = corners;
        let doubled_area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
        if doubled_area == 0.0 {
            return;
        }

        // Neighbors compute the same crossing for the edge they share, so there is no gap and no overlap.
        let cross = |from: egui::Pos2, to: egui::Pos2, y: f32| from.x + (y - from.y) * (to.x - from.x) / (to.y - from.y);
        let is_flat = corners[0].1 == corners[1].1 && corners[0].1 == corners[2].1;
        let flat = pack(corners[0].1);
        if is_flat && flat == 0 {
            return;
        }

        let color = corners.map(|(_, color)| color.to_array().map(f32::from));
        let gradient = |i: usize| {
            let (to_b, to_c) = (color[1][i] - color[0][i], color[2][i] - color[0][i]);
            let x = (to_b * (c.y - a.y) - to_c * (b.y - a.y)) / doubled_area;
            let y = (to_c * (b.x - a.x) - to_b * (c.x - a.x)) / doubled_area;
            (x, y)
        };
        let gradients = [gradient(0), gradient(1), gradient(2), gradient(3)];

        for y in edge(a.y).max(self.area.y0)..edge(c.y).min(self.area.y1) {
            let center = y as f32 + 0.5;
            let long = cross(a, c, center);
            let short = if center < b.y { cross(a, b, center) } else { cross(b, c, center) };
            let x0 = edge(long.min(short)).max(self.area.x0);
            let x1 = edge(long.max(short)).min(self.area.x1);
            if x0 >= x1 {
                continue;
            }
            let row = self.row(y, x0, x1);
            if is_flat {
                if flat >> 24 == 255 {
                    row.fill(flat);
                } else {
                    row.iter_mut().for_each(|pixel| blend(pixel, flat));
                }
                continue;
            }
            for (i, pixel) in row.iter_mut().enumerate() {
                let (dx, dy) = (x0 as f32 + i as f32 + 0.5 - a.x, center - a.y);
                let [r, g, b, alpha] =
                    [0, 1, 2, 3].map(|i| (color[0][i] + gradients[i].0 * dx + gradients[i].1 * dy + 0.5) as u8);
                // Rounding must not make a channel brighter than its opacity allows.
                blend(pixel, u32::from_be_bytes([alpha, r.min(alpha), g.min(alpha), b.min(alpha)]));
            }
        }
    }
}

/// Recognizes the two triangles of a rectangle in one color, the way egui builds them. Slanted letters
/// come with how far their lower edge is to the right.
fn quad<'a>(mesh: &'a Mesh, indices: &[u32]) -> Option<([&'a Vertex; 2], f32)> {
    let first = *indices.first()?;
    if indices.len() < 6 || indices[1..6] != [first + 1, first + 2, first + 2, first + 1, first + 3] {
        return None;
    }
    let [a, b, c, d] = mesh.vertices.get(first as usize..first as usize + 4)? else { return None };
    let slant = c.pos.x - a.pos.x;
    let is_slanted = slant != 0.0 && a.uv != d.uv && (d.pos.x - b.pos.x - slant).abs() < 0.01;
    let is_upright = a.pos.y == b.pos.y && c.pos.y == d.pos.y && (is_slanted || slant == 0.0 && b.pos.x == d.pos.x);
    let is_ordered = a.pos.x < b.pos.x && a.pos.y < d.pos.y;
    let is_plain = a.color == b.color && a.color == c.color && a.color == d.color;
    (is_upright && is_ordered && is_plain).then_some(([a, d], slant))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Rect, Shape};

    fn frame(shapes: Vec<Shape>) -> Vec<ClippedPrimitive> {
        let clip = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(256.0, 256.0));
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(Default::default(), |_| {});
        ctx.tessellate(shapes.into_iter().map(|shape| egui::epaint::ClippedShape { clip_rect: clip, shape }).collect(), 1.0)
    }

    fn rect(x: f32, y: f32, w: f32, h: f32, radius: u8, color: Color32) -> Shape {
        Shape::rect_filled(Rect::from_min_size(pos2(x, y), egui::vec2(w, h)), radius, color)
    }

    #[test]
    fn only_changed_tiles_are_drawn() {
        let mut raster = Raster::default();
        let mut pixels = vec![0; 256 * 256];
        let mut draw = |shapes| raster.draw(&mut pixels, (256, 256), &frame(shapes), &Default::default(), 1.0, Color32::BLACK.into());
        let still = rect(130.0, 130.0, 40.0, 40.0, 0, Color32::RED);
        assert_eq!(draw(vec![still.clone()]), [Area { x0: 0, y0: 0, x1: 256, y1: 256 }]);
        assert!(draw(vec![still.clone()]).is_empty());
        let changed = draw(vec![still, rect(10.0, 10.0, 5.0, 5.0, 0, Color32::RED)]);
        assert_eq!(changed, [Area { x0: 0, y0: 0, x1: 64, y1: 64 }]);
    }

    #[test]
    fn pictures_are_averaged_when_they_shrink() {
        let ctx = egui::Context::default();
        // Black and white columns, half as large as they are.
        let image = egui::ColorImage::new([64, 64], (0..64 * 64).map(|i| if i % 2 == 0 { Color32::BLACK } else { Color32::WHITE }).collect());
        let mut delta = TexturesDelta::default();
        let id = TextureId::Managed(7);
        delta.set.push((id, ImageDelta::full(image, Default::default())));
        let _ = ctx.run_ui(Default::default(), |_| {});
        let place = Rect::from_min_size(pos2(10.0, 10.0), egui::vec2(32.0, 32.0));
        let shape = Shape::image(id, place, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        let shapes = ctx.tessellate(vec![egui::epaint::ClippedShape { clip_rect: Rect::EVERYTHING, shape }], 1.0);
        let (mut raster, mut pixels) = (Raster::default(), vec![0; 256 * 256]);
        raster.draw(&mut pixels, (256, 256), &shapes, &delta, 1.0, Color32::RED.into());
        assert_eq!((pixels[20 * 256 + 20], pixels[20 * 256 + 41], pixels[20 * 256 + 42]), (0xff7f_7f7f, 0xff7f_7f7f, 0xffff_0000));
    }

    #[test]
    fn a_picture_is_drawn_behind_everything() {
        let mut raster = Raster::default();
        let mut pixels = vec![0xffff_ffff; 256 * 256];
        let picture: Vec<u32> = (0..256 * 256).map(|i| 0x8000_0000 | i % 128).collect();
        let shapes = frame(vec![rect(10.0, 10.0, 5.0, 5.0, 0, Color32::RED)]);
        let mut draw = |id| {
            let backdrop = Backdrop { color: Color32::BLACK, picture: Some(&picture), id };
            raster.draw(&mut pixels, (256, 256), &shapes, &Default::default(), 1.0, backdrop).len()
        };
        assert_eq!((draw(1), draw(1), draw(2)), (1, 0, 1));
        assert_eq!((pixels[12 * 256 + 12], pixels[300 * 200]), (0xffff_0000, picture[300 * 200]));
    }

    #[test]
    fn translucent_shapes_have_no_seams() {
        let mut raster = Raster::default();
        let mut pixels = vec![0; 256 * 256];
        let half = Color32::from_white_alpha(128);
        raster.draw(&mut pixels, (256, 256), &frame(vec![rect(20.0, 20.0, 200.0, 200.0, 40, half)]), &Default::default(), 1.0, Color32::BLACK.into());
        let at = |x: usize, y: usize| pixels[y * 256 + x] & 0xffffff;
        for i in 40..200 {
            assert_eq!(at(i, i), 0x808080, "inside, at {i}");
            assert_eq!(at(i, 110), 0x808080);
        }
        assert_eq!(at(10, 10), 0);
        assert_eq!(at(22, 22), 0, "the corner is round");
    }
}
